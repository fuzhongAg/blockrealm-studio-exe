//! 版本清单（2.2 / 1.3.1 launcher/list_available_versions）。
//!
//! - 官方清单：version_manifest_v2.json（launchermeta.mojang.com），只经本模块出口；
//! - 缓存 24 小时：期内直接读缓存（source=local_cache，cachedAt 给写盘时间）；
//!   超期强制重拉；重拉失败且有缓存则降级用缓存（不论缓存多旧）；
//!   重拉失败且无缓存返回 NETWORK_TIMEOUT，不返回空数组假装成功；
//! - M1 口径（用户指示）：全量返回、不分页、不在后端过滤，type 四值
//!   release | snapshot | old_beta | old_alpha 原样透传。

use crate::error::{ApiError, ErrorCode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

/// 官方版本清单地址（镜像替换与候选列表属下载引擎，M2 起接 4.7.2）。
pub const DEFAULT_MANIFEST_URL: &str =
    "https://launchermeta.mojang.com/mc/game/version_manifest_v2.json";
/// 缓存文件名（<cache>/version_manifest.json）。
pub const MANIFEST_CACHE_FILE: &str = "version_manifest.json";
/// 缓存 TTL：24 小时。
pub const MANIFEST_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// 连接超时（官方源候选预算 30 秒，4.7.2 第 2 条；连接阶段先行 10 秒）。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionEntry {
    pub version_id: String,
    /// release | snapshot | old_beta | old_alpha。
    #[serde(rename = "type")]
    pub kind: String,
    /// 版本发布时间（毫秒时间戳；解析失败为 0）。
    pub release_time: i64,
    /// release 且非预发布为 true（清单侧 type=release 即 true）。
    pub stable: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionListOut {
    pub versions: Vec<VersionEntry>,
    /// mojang（本次实时拉取）| local_cache（读缓存/降级）。
    pub source: String,
    /// 缓存写盘时间（毫秒）；本次为实时拉取时为 0。
    pub cached_at: i64,
}

#[derive(Debug, Deserialize)]
struct ManifestJson {
    versions: Vec<ManifestVersionJson>,
}

#[derive(Debug, Deserialize)]
struct ManifestVersionJson {
    id: String,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    #[serde(rename = "releaseTime")]
    release_time: String,
}

/// 版本清单条目引用（install_version 据此拉版本 JSON）。
#[derive(Debug, Clone)]
pub struct VersionRef {
    pub version_id: String,
    pub kind: String,
    pub url: String,
    pub sha1: String,
}

/// 版本清单服务：拉取 + 缓存 + 降级。
#[derive(Clone)]
pub struct VersionListService {
    cache_path: PathBuf,
    base_url: String,
    agent: ureq::Agent,
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheFile {
    #[serde(rename = "cachedAt")]
    cached_at: i64,
    body: serde_json::Value,
}

impl VersionListService {
    /// 按 versionId 查清单条目（版本 JSON 的下载地址与 sha1）。
    ///
    /// 缓存未超期直接查缓存；超期/无缓存时重拉清单，重拉失败且有缓存则降级查缓存。
    /// 返回 Ok(None) 表示清单里没有该版本（调用方按 INVALID_ARGUMENT 处理）。
    pub fn lookup(&self, version_id: &str) -> Result<Option<VersionRef>, ApiError> {
        if let Some((cached_at, body)) = self.read_cache() {
            if now_ms() - cached_at < MANIFEST_TTL.as_millis() as i64 {
                return Ok(find_version(&body, version_id));
            }
        }
        match self.fetch() {
            Ok(body) => {
                let found = find_version(&body, version_id);
                let _ = self.write_cache(now_ms(), &body);
                Ok(found)
            }
            Err(e) => {
                if let Some((_, body)) = self.read_cache() {
                    return Ok(find_version(&body, version_id));
                }
                Err(e)
            }
        }
    }

    pub fn new(cache_dir: PathBuf, base_url: String) -> Self {
        let mut b = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .user_agent("Mozilla/5.0 LauncherDev/1.0");
        if let Some(p) = crate::downloader::proxy_for_url(&base_url) {
            b = b.proxy(p);
        }
        let agent = b.build();
        Self {
            cache_path: cache_dir.join(MANIFEST_CACHE_FILE),
            base_url,
            agent,
        }
    }

    /// launcher/list_available_versions：见模块头注释的降级顺序。
    pub fn list(&self) -> Result<VersionListOut, ApiError> {
        let cached = self.read_cache();
        // 缓存未超期：直接读缓存，不联网。
        if let Some((cached_at, body)) = cached.as_ref() {
            if now_ms() - cached_at < MANIFEST_TTL.as_millis() as i64 {
                return Ok(build_out(body, "local_cache", *cached_at)?);
            }
        }
        // 超期/无缓存：强制重拉。
        match self.fetch() {
            Ok(body) => {
                let cached_at = now_ms();
                self.write_cache(cached_at, &body)?;
                Ok(build_out(&body, "mojang", 0)?)
            }
            Err(e) => {
                // 重拉失败：有缓存（不论多旧）则降级用缓存；无缓存原样报错。
                if let Some((cached_at, body)) = cached {
                    return Ok(build_out(&body, "local_cache", cached_at)?);
                }
                Err(e)
            }
        }
    }

    fn fetch(&self) -> Result<serde_json::Value, ApiError> {
        let resp = self
            .agent
            .get(&self.base_url)
            .call()
            .map_err(|e| match e {
                ureq::Error::Status(429, _) => ApiError::new(
                    ErrorCode::RateLimited,
                    "版本清单源限流（429），请稍后重试",
                ),
                ureq::Error::Status(code, _) => ApiError::new(
                    ErrorCode::NetworkTimeout,
                    format!("版本清单源返回异常状态：{code}"),
                ),
                _ => ApiError::new(
                    ErrorCode::NetworkTimeout,
                    "版本清单拉取失败：连接失败或超时",
                ),
            })?;
        resp.into_json::<serde_json::Value>().map_err(|e| {
            ApiError::new(ErrorCode::NetworkTimeout, format!("版本清单响应解析失败：{e}"))
        })
    }

    fn read_cache(&self) -> Option<(i64, serde_json::Value)> {
        let text = fs::read_to_string(&self.cache_path).ok()?;
        let parsed: CacheFile = serde_json::from_str(&text).ok()?;
        Some((parsed.cached_at, parsed.body))
    }

    fn write_cache(&self, cached_at: i64, body: &serde_json::Value) -> Result<(), ApiError> {
        let file = CacheFile {
            cached_at,
            body: body.clone(),
        };
        let text = serde_json::to_string(&file)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("清单缓存序列化失败：{e}")))?;
        fs::write(&self.cache_path, text)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("清单缓存写盘失败：{e}")))
    }
}

fn find_version(body: &serde_json::Value, version_id: &str) -> Option<VersionRef> {
    let versions = body.get("versions")?.as_array()?;
    for v in versions {
        let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("");
        if id == version_id {
            return Some(VersionRef {
                version_id: id.to_string(),
                kind: v.get("type").and_then(|x| x.as_str()).unwrap_or("release").to_string(),
                url: v.get("url").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                sha1: v.get("sha1").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            });
        }
    }
    None
}

fn build_out(body: &serde_json::Value, source: &str, cached_at: i64) -> Result<VersionListOut, ApiError> {
    let manifest: ManifestJson = serde_json::from_value(body.clone())
        .map_err(|e| ApiError::new(ErrorCode::NetworkTimeout, format!("版本清单结构异常：{e}")))?;
    let versions = manifest
        .versions
        .into_iter()
        .map(|v| {
            let release_time = parse_release_time(&v.release_time);
            VersionEntry {
                version_id: v.id,
                stable: v.kind == "release",
                kind: v.kind,
                release_time,
            }
        })
        .collect();
    Ok(VersionListOut {
        versions,
        source: source.to_string(),
        cached_at,
    })
}

/// ISO 时间（"2025-12-01T12:00:00+00:00"）→ 毫秒时间戳；解析失败为 0。
fn parse_release_time(text: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    const MANIFEST_BODY: &str = r#"{
        "latest": {"release": "1.21.4", "snapshot": "25w01a"},
        "versions": [
            {"id": "25w01a", "type": "snapshot", "releaseTime": "2024-12-11T12:00:00+00:00"},
            {"id": "1.21.4", "type": "release", "releaseTime": "2024-12-03T12:00:00+00:00"},
            {"id": "b1.7.3", "type": "old_beta", "releaseTime": "2011-07-08T12:00:00+00:00"},
            {"id": "a1.0.4", "type": "old_alpha", "releaseTime": "2010-07-09T12:00:00+00:00"}
        ]
    }"#;

    /// 起一个本地 HTTP 服务返回给定状态与内容，返回 URL；listener 存活期间服务在线。
    fn spawn_server(status: &str, body: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let status = status.to_string();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });
        format!("http://{addr}/mc/game/version_manifest_v2.json")
    }

    /// 一个确定无服务的端口（bind 后立刻释放）→ 连接被拒，模拟断网。
    fn dead_url() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}/mc/game/version_manifest_v2.json")
    }

    fn service(cache: &TestDir, url: &str) -> VersionListService {
        VersionListService::new(cache.path(), url.to_string())
    }

    #[test]
    fn fresh_fetch_returns_mojang_source_and_all_types() {
        let cache = TestDir::new("ver-fresh");
        let url = spawn_server("200 OK", MANIFEST_BODY.to_string());
        let out = service(&cache, &url).list().unwrap();
        assert_eq!(out.source, "mojang");
        assert_eq!(out.cached_at, 0);
        assert_eq!(out.versions.len(), 4, "应全量返回，不过滤");
        assert!(out.versions.iter().any(|v| v.kind == "release" && v.stable));
        assert!(out.versions.iter().any(|v| v.kind == "snapshot" && !v.stable));
        assert!(out.versions.iter().any(|v| v.kind == "old_beta"));
        assert!(out.versions.iter().any(|v| v.kind == "old_alpha"));
        let release = out.versions.iter().find(|v| v.version_id == "1.21.4").unwrap();
        assert!(release.release_time > 0);
        assert!(cache.path().join(MANIFEST_CACHE_FILE).is_file(), "成功后应写盘缓存");
    }

    #[test]
    fn second_call_within_24h_reads_cache_and_marks_source() {
        let cache = TestDir::new("ver-cache-hit");
        let url = spawn_server("200 OK", MANIFEST_BODY.to_string());
        let svc = service(&cache, &url);
        let first = svc.list().unwrap();
        let second = svc.list().unwrap();
        assert_eq!(first.source, "mojang");
        assert_eq!(second.source, "local_cache");
        assert!(second.cached_at > 0);
        assert_eq!(second.versions.len(), first.versions.len());
        let ids: Vec<&str> = second.versions.iter().map(|v| v.version_id.as_str()).collect();
        assert!(ids.contains(&"a1.0.4"), "缓存清单应含全部版本");
    }

    #[test]
    fn offline_falls_back_to_cache_with_marker() {
        let cache = TestDir::new("ver-offline");
        let url = spawn_server("200 OK", MANIFEST_BODY.to_string());
        let svc = service(&cache, &url);
        let online = svc.list().unwrap();
        assert_eq!(online.source, "mojang");
        // 断网（换一个没有服务的地址）+ 同一缓存目录：应降级读缓存并标记 local_cache。
        let offline = service(&cache, &dead_url());
        let out = offline.list().unwrap();
        assert_eq!(out.source, "local_cache");
        assert!(out.cached_at > 0);
        assert_eq!(out.versions.len(), 4);
    }

    #[test]
    fn offline_without_cache_is_network_timeout() {
        let cache = TestDir::new("ver-offline-nocache");
        let svc = service(&cache, &dead_url());
        let err = svc.list().unwrap_err();
        assert_eq!(err.code, ErrorCode::NetworkTimeout);
    }

    #[test]
    fn expired_cache_still_falls_back_when_refetch_fails() {
        let cache = TestDir::new("ver-stale");
        // 手工写入一份 25 小时前的缓存（超期），再用断网地址重拉 → 仍降级用缓存。
        let body: serde_json::Value = serde_json::from_str(MANIFEST_BODY).unwrap();
        let stale = CacheFile {
            cached_at: now_ms() - 25 * 60 * 60 * 1000,
            body,
        };
        fs::write(
            cache.path().join(MANIFEST_CACHE_FILE),
            serde_json::to_string(&stale).unwrap(),
        )
        .unwrap();
        let svc = service(&cache, &dead_url());
        let out = svc.list().unwrap();
        assert_eq!(out.source, "local_cache");
        assert_eq!(out.versions.len(), 4);
    }

    #[test]
    fn rate_limited_is_reported_as_rate_limited() {
        let cache = TestDir::new("ver-429");
        let url = spawn_server("429 Too Many Requests", "{}".to_string());
        let svc = service(&cache, &url);
        let err = svc.list().unwrap_err();
        assert_eq!(err.code, ErrorCode::RateLimited);
    }

    #[test]
    fn cache_file_uses_uuid_free_stable_shape() {
        // 缓存文件不应依赖实例/句柄类 UUID；这里只验证结构字段齐全。
        let cache = TestDir::new("ver-shape");
        let url = spawn_server("200 OK", MANIFEST_BODY.to_string());
        service(&cache, &url).list().unwrap();
        let text = fs::read_to_string(cache.path().join(MANIFEST_CACHE_FILE)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(v.get("cachedAt").is_some());
        assert!(v.get("body").is_some());
    }
}
