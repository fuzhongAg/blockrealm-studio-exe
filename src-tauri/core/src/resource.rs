//! 模组商店与内容下载（1.3.4 resource/*，4.1/4.3/4.5/4.6）。
//!
//! - 社区搜索/版本：Modrinth（主）、Hangar（插件，当前走公开 /api/v1 接口）；
//! - 下载：Modrinth 提供 sha1 + sha512，双哈希强制校验；缺哈希拒绝（HASH_MISMATCH）；
//! - 依赖：required 自动补齐（同加载器、同游戏版本、最多两层）；optional 只列出；
//!   incompatible 直接拒绝并点名冲突项目；
//! - CurseForge：按 v11 4.3 不内置 Key、不调搜索接口，只做链接解析（失败给出明确提示，
//!   由界面引导浏览器下载后本地导入）；
//! - 所有落盘文件必须通过哈希/魔数/结构校验，存档 zip 做路径穿越、符号链接、zip bomb 防护。

use crate::archive;
use crate::authorize::{FileAuthorizer, FilePurpose};
use crate::downloader::{
    hash_file, host_of, proxy_for_url, DownloadEngine, ExpectedHash, HashAlg,
};
use crate::error::{ApiError, ErrorCode};
use crate::instance::{InstanceManager, InstanceRecord};
use crate::install::VersionInstaller;
use crate::launch::Launcher;
use crate::logs::{LogType, Logs};
use crate::task::{Phase, TaskCtl, TaskManager};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const MODRINTH_API_DEFAULT: &str = "https://api.modrinth.com/v2";
/// Hangar 公开接口（文档 4.4.2 称 Hangar v3；实测公开可用路径为 /api/v1）。
pub const HANGAR_API_DEFAULT: &str = "https://hangar.papermc.io/api/v1";
pub const MODRINTH_UA: &str = concat!(
    "blockrealm-studio/",
    env!("CARGO_PKG_VERSION"),
    " (contact: dev@blockrealm.local)"
);
/// 社区 API 结果缓存 5 分钟（4.1）。
const CACHE_TTL: Duration = Duration::from_secs(300);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RESOURCE_TYPES: [&str; 5] = ["mod", "modpack", "resourcepack", "shader", "plugin"];
const DOWNLOAD_TYPES: [&str; 4] = ["mod", "resourcepack", "shader", "plugin"];
const LOADER_TYPES: [&str; 7] = ["vanilla", "fabric", "forge", "neoforge", "quilt", "paper", "spigot"];
const RESOURCE_REGISTRY_FILE: &str = "resources.json";

// ============================== 出参 / 入参结构 ==============================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchItem {
    pub project_id: String,
    pub provider: String,
    pub title: String,
    pub icon_url: String,
    pub downloads: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchOut {
    pub items: Vec<SearchItem>,
    pub next_cursor: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionHashesOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceVersionOut {
    pub version_id: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub file_name: String,
    pub file_size: i64,
    pub hashes: VersionHashesOut,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetVersionsOut {
    pub versions: Vec<ResourceVersionOut>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadOut {
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceItemOut {
    pub resource_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub file_name: String,
    pub source_provider: String,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    pub license: String,
    pub installed_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListResourcesOut {
    pub items: Vec<ResourceItemOut>,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictOut {
    pub file_name: String,
    pub resolved: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renamed_to: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportLocalOut {
    pub imported_resource_ids: Vec<String>,
    pub conflicts: Vec<ConflictOut>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedOut {
    pub resource_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub file_name: String,
    pub source_provider: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedOut {
    pub file_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanOut {
    pub registered: Vec<ScannedOut>,
    pub skipped: Vec<SkippedOut>,
    pub partial: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SearchParams {
    #[serde(default)]
    pub keyword: String,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub loader: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub page_size: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetVersionsParams {
    pub project_id: String,
    #[serde(default)]
    pub provider: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadParams {
    pub project_id: String,
    pub version_id: String,
    #[serde(default)]
    pub provider: Option<String>,
    pub instance_id: String,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListResourcesParams {
    pub instance_id: String,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportLocalParams {
    pub file_id: String,
    pub instance_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub conflict_strategy: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveResourceParams {
    pub instance_id: String,
    pub resource_id: String,
    #[serde(default)]
    pub delete_file: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanParams {
    pub instance_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeLinkParams {
    pub url: String,
    pub instance_id: String,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeLinkOut {
    pub task_id: String,
}

// ============================== 内部登记表 ==============================

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RecordHashes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha512: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResourceRecord {
    resource_id: String,
    #[serde(rename = "type")]
    kind: String,
    file_name: String,
    source_provider: String,
    project_id: Option<String>,
    version_id: Option<String>,
    license: String,
    installed_at: i64,
    physical_path: String,
    dedup_key: String,
    instances: Vec<String>,
    hashes: RecordHashes,
    size_bytes: u64,
    mtime_ms: i64,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct RegistryFile {
    #[serde(default)]
    resources: Vec<ResourceRecord>,
}

// ============================== 服务 ==============================

#[derive(Clone)]
pub struct ResourceService {
    engine: DownloadEngine,
    instances: Arc<InstanceManager>,
    installer: VersionInstaller,
    launcher: Launcher,
    logs: Arc<Logs>,
    tasks: TaskManager,
    file_auth: Arc<FileAuthorizer>,
    config_dir: PathBuf,
    modrinth_api: String,
    hangar_api: String,
    registry: Arc<Mutex<RegistryFile>>,
    busy: Arc<Mutex<HashSet<String>>>,
    cache: Arc<Mutex<HashMap<String, (Instant, Value)>>>,
}

impl ResourceService {
    pub fn new(
        engine: DownloadEngine,
        instances: Arc<InstanceManager>,
        installer: VersionInstaller,
        launcher: Launcher,
        logs: Arc<Logs>,
        tasks: TaskManager,
        file_auth: Arc<FileAuthorizer>,
        config_dir: PathBuf,
    ) -> Self {
        let registry_path = config_dir.join(RESOURCE_REGISTRY_FILE);
        let data = fs::read_to_string(&registry_path)
            .ok()
            .and_then(|t| serde_json::from_str::<RegistryFile>(&t).ok())
            .unwrap_or_default();
        Self {
            engine,
            instances,
            installer,
            launcher,
            logs,
            tasks,
            file_auth,
            config_dir,
            modrinth_api: MODRINTH_API_DEFAULT.to_string(),
            hangar_api: HANGAR_API_DEFAULT.to_string(),
            registry: Arc::new(Mutex::new(data)),
            busy: Arc::new(Mutex::new(HashSet::new())),
            cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// 测试辅助：替换 Modrinth / Hangar 基础地址。
    pub fn with_apis(mut self, modrinth: &str, hangar: &str) -> Self {
        self.modrinth_api = modrinth.trim_end_matches('/').to_string();
        self.hangar_api = hangar.trim_end_matches('/').to_string();
        self
    }

    fn registry_path(&self) -> PathBuf {
        self.config_dir.join(RESOURCE_REGISTRY_FILE)
    }

    fn save_registry(&self, data: &RegistryFile) -> Result<(), ApiError> {
        fs::create_dir_all(&self.config_dir).map_err(|e| {
            ApiError::new(ErrorCode::PermissionDenied, format!("配置目录不可写：{e}"))
        })?;
        let text = serde_json::to_string_pretty(data).map_err(|e| {
            ApiError::new(ErrorCode::InvalidArgument, format!("资源登记序列化失败：{e}"))
        })?;
        let tmp = self.registry_path().with_extension("json.tmp");
        fs::write(&tmp, text).map_err(|e| {
            ApiError::new(ErrorCode::PermissionDenied, format!("资源登记写入失败：{e}"))
        })?;
        fs::rename(&tmp, self.registry_path()).map_err(|e| {
            ApiError::new(ErrorCode::PermissionDenied, format!("资源登记落盘失败：{e}"))
        })?;
        Ok(())
    }

    fn is_busy(&self, instance_id: &str) -> bool {
        self.launcher.is_running(instance_id)
            || self.installer.is_busy(instance_id)
            || self
                .busy
                .lock()
                .map(|g| g.contains(instance_id))
                .unwrap_or(false)
    }

    fn mark_busy(&self, instance_id: &str) -> bool {
        self.busy
            .lock()
            .map(|mut g| g.insert(instance_id.to_string()))
            .unwrap_or(false)
    }

    fn unmark_busy(&self, instance_id: &str) {
        if let Ok(mut g) = self.busy.lock() {
            g.remove(instance_id);
        }
    }

    // ============================== HTTP / 缓存 ==============================

    fn api_get_json(&self, url: &str, source_id: &str) -> Result<Value, ApiError> {
        if let Ok(g) = self.cache.lock() {
            if let Some((at, v)) = g.get(url) {
                if at.elapsed() < CACHE_TTL {
                    return Ok(v.clone());
                }
            }
        }
        let value = self.api_get_json_uncached(url, source_id)?;
        if let Ok(mut g) = self.cache.lock() {
            g.insert(url.to_string(), (Instant::now(), value.clone()));
        }
        Ok(value)
    }

    fn api_get_json_uncached(&self, url: &str, source_id: &str) -> Result<Value, ApiError> {
        let host = host_of(url);
        let mut attempt = 0;
        loop {
            attempt += 1;
            let t0 = Instant::now();
            let mut b = ureq::AgentBuilder::new()
                .timeout_connect(CONNECT_TIMEOUT)
                .timeout(Duration::from_secs(20))
                .user_agent(MODRINTH_UA);
            if let Some(p) = proxy_for_url(url) {
                b = b.proxy(p);
            }
            let agent = b.build();
            match agent.get(url).call() {
                Ok(resp) => {
                    let text = resp.into_string().map_err(|e| {
                        ApiError::new(ErrorCode::ProviderUnavailable, "社区 API 响应读取失败")
                            .with_detail(format!(
                                "社区 API {source_id}（{host}）：读取失败 {e}，耗时 {:.1}s",
                                t0.elapsed().as_secs_f64()
                            ))
                    })?;
                    return serde_json::from_str(&text).map_err(|e| {
                        ApiError::new(ErrorCode::ProviderUnavailable, "社区 API 返回结构异常")
                            .with_detail(format!(
                                "社区 API {source_id}（{host}）：JSON 解析失败 {e}，耗时 {:.1}s",
                                t0.elapsed().as_secs_f64()
                            ))
                    });
                }
                Err(ureq::Error::Status(code, resp)) => {
                    let retry_after = resp.header("Retry-After").map(|s| s.to_string());
                    if code == 429 && attempt == 1 {
                        let wait = retry_after
                            .as_deref()
                            .and_then(|s| s.trim().parse::<u64>().ok())
                            .unwrap_or(0);
                        if wait <= 2 {
                            std::thread::sleep(Duration::from_secs(wait));
                            continue;
                        }
                    }
                    let err = match code {
                        429 => ApiError::new(
                            ErrorCode::RateLimited,
                            format!("{source_id} 请求过于频繁（HTTP 429），请稍后再试"),
                        ),
                        404 => ApiError::new(
                            ErrorCode::InvalidArgument,
                            format!("{source_id} 未找到对应项目或版本（HTTP 404）"),
                        ),
                        403 => ApiError::new(
                            ErrorCode::ProviderUnavailable,
                            format!("{source_id} 拒绝访问（HTTP 403）"),
                        ),
                        500..=599 => ApiError::new(
                            ErrorCode::ProviderUnavailable,
                            format!("{source_id} 服务异常（HTTP {code}）"),
                        ),
                        _ => ApiError::new(
                            ErrorCode::InvalidArgument,
                            format!("{source_id} 返回异常（HTTP {code}）"),
                        ),
                    };
                    return Err(err.with_detail(format!(
                        "社区 API {source_id}（{host}）：HTTP {code}，Retry-After={}，耗时 {:.1}s",
                        retry_after.as_deref().unwrap_or("无"),
                        t0.elapsed().as_secs_f64()
                    )));
                }
                Err(ureq::Error::Transport(t)) => {
                    return Err(ApiError::new(
                        ErrorCode::NetworkTimeout,
                        format!("连接 {source_id} 超时或失败"),
                    )
                    .with_detail(format!(
                        "社区 API {source_id}（{host}）：{}，耗时 {:.1}s",
                        t.kind(),
                        t0.elapsed().as_secs_f64()
                    )));
                }
            }
        }
    }

    // ============================== M8 搜索 ==============================

    pub fn search(&self, params: &SearchParams) -> Result<SearchOut, ApiError> {
        let keyword = params.keyword.trim();
        if keyword.is_empty() {
            return Ok(SearchOut {
                items: Vec::new(),
                next_cursor: String::new(),
            });
        }
        if keyword.chars().count() > 64 {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "keyword 超过 64 字符",
            ));
        }
        let collapsed = keyword.split_whitespace().collect::<Vec<_>>().join(" ");
        let kind = params.kind.as_deref().unwrap_or("mod").trim();
        if !RESOURCE_TYPES.contains(&kind) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("type 取值非法：{kind}"),
            ));
        }
        let provider = params.provider.as_deref().unwrap_or("modrinth").trim();
        if provider != "modrinth" && provider != "hangar" {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("provider 取值非法：{provider}（应为 modrinth | hangar）"),
            ));
        }
        let version = params
            .version
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        let loader = params
            .loader
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        if let Some(l) = loader {
            if kind == "shader" {
                if LOADER_TYPES.contains(&l) {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!("type=shader 时 loader 是渲染器标签，不能传加载器枚举：{l}"),
                    ));
                }
            } else if !LOADER_TYPES.contains(&l) {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("loader 取值非法：{l}"),
                ));
            }
        }
        if provider == "hangar" && kind != "plugin" {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "provider=hangar 时 type 只能是 plugin",
            ));
        }
        let page_size = match params.page_size {
            None => 20usize,
            Some(n) if n <= 0 => {
                return Err(ApiError::new(ErrorCode::InvalidArgument, "pageSize 越界"));
            }
            Some(n) => (n as usize).min(100),
        };
        let offset: usize = match params.cursor.as_deref() {
            None | Some("") => 0,
            Some(c) => c
                .parse()
                .map_err(|_| ApiError::new(ErrorCode::InvalidArgument, "cursor 非法"))?,
        };
        if provider == "modrinth" {
            self.search_modrinth(&collapsed, kind, version, loader, offset, page_size)
        } else {
            self.search_hangar(&collapsed, loader, offset, page_size)
        }
    }

    fn search_modrinth(
        &self,
        keyword: &str,
        kind: &str,
        version: Option<&str>,
        loader: Option<&str>,
        offset: usize,
        page_size: usize,
    ) -> Result<SearchOut, ApiError> {
        let mut facets: Vec<Vec<String>> = vec![vec![format!("project_type:{kind}")]];
        if let Some(v) = version {
            facets.push(vec![format!("versions:{v}")]);
        }
        if let Some(l) = loader {
            facets.push(vec![format!("categories:{l}")]);
        }
        let facets_json = serde_json::to_string(&facets).unwrap_or_else(|_| "[]".to_string());
        let url = format!("{}/search", self.modrinth_api);
        let mut b = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(Duration::from_secs(20))
            .user_agent(MODRINTH_UA);
        if let Some(p) = proxy_for_url(&url) {
            b = b.proxy(p);
        }
        let agent = b.build();
        let resp = agent
            .get(&url)
            .query("query", keyword)
            .query("limit", &page_size.to_string())
            .query("offset", &offset.to_string())
            .query("facets", &facets_json)
            .call();
        let text = match resp {
            Ok(r) => r.into_string().map_err(|e| {
                ApiError::new(ErrorCode::ProviderUnavailable, "Modrinth 搜索响应读取失败")
                    .with_detail(format!("社区 API modrinth（api.modrinth.com）：{e}"))
            })?,
            Err(ureq::Error::Status(code, r)) => {
                let retry_after = r.header("Retry-After").map(|s| s.to_string());
                return Err(http_status_error("modrinth", &url, code, retry_after.as_deref()));
            }
            Err(ureq::Error::Transport(t)) => {
                return Err(ApiError::new(
                    ErrorCode::NetworkTimeout,
                    "连接 Modrinth 超时或失败",
                )
                .with_detail(format!(
                    "社区 API modrinth（api.modrinth.com）：{}",
                    t.kind()
                )));
            }
        };
        let v: Value = serde_json::from_str(&text).map_err(|e| {
            ApiError::new(ErrorCode::ProviderUnavailable, "Modrinth 搜索返回结构异常")
                .with_detail(format!("社区 API modrinth（api.modrinth.com）：{e}"))
        })?;
        let hits = v
            .get("hits")
            .and_then(|h| h.as_array())
            .ok_or_else(|| {
                ApiError::new(ErrorCode::ProviderUnavailable, "Modrinth 搜索返回缺少 hits")
            })?;
        let total_hits = v
            .get("total_hits")
            .and_then(|x| x.as_i64())
            .unwrap_or(hits.len() as i64)
            .max(0) as usize;
        let mut items = Vec::new();
        for h in hits {
            let project_id = h
                .get("project_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if project_id.is_empty() {
                continue;
            }
            items.push(SearchItem {
                project_id,
                provider: "modrinth".to_string(),
                title: h
                    .get("title")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                icon_url: h
                    .get("icon_url")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                downloads: h.get("downloads").and_then(|x| x.as_i64()).unwrap_or(0),
            });
        }
        let next = offset + page_size;
        let next_cursor = if next < total_hits {
            next.to_string()
        } else {
            String::new()
        };
        Ok(SearchOut {
            items,
            next_cursor,
        })
    }

    fn search_hangar(
        &self,
        keyword: &str,
        loader: Option<&str>,
        offset: usize,
        page_size: usize,
    ) -> Result<SearchOut, ApiError> {
        let url = format!("{}/projects", self.hangar_api);
        let mut b = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(Duration::from_secs(20))
            .user_agent(MODRINTH_UA);
        if let Some(p) = proxy_for_url(&url) {
            b = b.proxy(p);
        }
        let agent = b.build();
        let mut req = agent
            .get(&url)
            .query("limit", &page_size.to_string())
            .query("offset", &offset.to_string())
            .query("query", keyword);
        if let Some(l) = loader {
            let platform = match l {
                "paper" => "PAPER",
                "spigot" => "SPIGOT",
                "velocity" => "VELOCITY",
                "waterfall" => "WATERFALL",
                other => other,
            };
            req = req.query("platform", platform);
        }
        let text = match req.call() {
            Ok(r) => r.into_string().map_err(|e| {
                ApiError::new(ErrorCode::ProviderUnavailable, "Hangar 搜索响应读取失败")
                    .with_detail(format!("社区 API hangar（hangar.papermc.io）：{e}"))
            })?,
            Err(ureq::Error::Status(code, r)) => {
                let retry_after = r.header("Retry-After").map(|s| s.to_string());
                return Err(http_status_error("hangar", &url, code, retry_after.as_deref()));
            }
            Err(ureq::Error::Transport(t)) => {
                return Err(ApiError::new(
                    ErrorCode::NetworkTimeout,
                    "连接 Hangar 超时或失败",
                )
                .with_detail(format!(
                    "社区 API hangar（hangar.papermc.io）：{}",
                    t.kind()
                )));
            }
        };
        let v: Value = serde_json::from_str(&text).map_err(|e| {
            ApiError::new(ErrorCode::ProviderUnavailable, "Hangar 搜索返回结构异常")
                .with_detail(format!("社区 API hangar（hangar.papermc.io）：{e}"))
        })?;
        let result = v
            .get("result")
            .and_then(|x| x.as_array())
            .ok_or_else(|| {
                ApiError::new(ErrorCode::ProviderUnavailable, "Hangar 搜索返回缺少 result")
            })?;
        let count = v
            .pointer("/pagination/count")
            .and_then(|x| x.as_i64())
            .unwrap_or(result.len() as i64)
            .max(0) as usize;
        let mut items = Vec::new();
        for h in result {
            let owner = h
                .pointer("/namespace/owner")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let slug = h
                .pointer("/namespace/slug")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            if owner.is_empty() || slug.is_empty() {
                continue;
            }
            items.push(SearchItem {
                project_id: format!("{owner}/{slug}"),
                provider: "hangar".to_string(),
                title: h
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or(slug)
                    .to_string(),
                icon_url: h
                    .get("avatarUrl")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                downloads: h
                    .pointer("/stats/downloads")
                    .and_then(|x| x.as_i64())
                    .unwrap_or(0),
            });
        }
        let next = offset + page_size;
        let next_cursor = if next < count {
            next.to_string()
        } else {
            String::new()
        };
        Ok(SearchOut {
            items,
            next_cursor,
        })
    }

    // ============================== M8 版本列表 ==============================

    pub fn get_versions(&self, params: &GetVersionsParams) -> Result<GetVersionsOut, ApiError> {
        let project_id = params.project_id.trim();
        if project_id.is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "projectId 不能为空",
            ));
        }
        let provider = params.provider.as_deref().unwrap_or("modrinth").trim();
        match provider {
            "modrinth" => {
                let versions = self.modrinth_versions(project_id)?;
                let mut out = Vec::new();
                for v in versions {
                    let Ok(file) = primary_file(&v) else { continue };
                    out.push(ResourceVersionOut {
                        version_id: v.id.clone(),
                        game_versions: v.game_versions.clone(),
                        loaders: v.loaders.clone(),
                        file_name: file.filename.clone(),
                        file_size: file.size,
                        hashes: VersionHashesOut {
                            sha1: non_empty(file.hashes.sha1.as_deref()),
                            sha512: non_empty(file.hashes.sha512.as_deref()),
                        },
                    });
                }
                Ok(GetVersionsOut { versions: out })
            }
            "hangar" => self.hangar_versions(project_id),
            other => Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("provider 取值非法：{other}（应为 modrinth | hangar）"),
            )),
        }
    }

    fn modrinth_versions(&self, project_id: &str) -> Result<Vec<MrVersion>, ApiError> {
        let url = format!("{}/project/{project_id}/version", self.modrinth_api);
        let v = self.api_get_json(&url, "modrinth")?;
        let mut versions: Vec<MrVersion> = serde_json::from_value(v).map_err(|e| {
            ApiError::new(ErrorCode::ProviderUnavailable, "Modrinth 版本列表结构异常")
                .with_detail(format!("社区 API modrinth（api.modrinth.com）：{e}"))
        })?;
        versions.sort_by(|a, b| b.date_published.cmp(&a.date_published));
        Ok(versions)
    }

    fn modrinth_version(&self, version_id: &str) -> Result<MrVersion, ApiError> {
        let url = format!("{}/version/{version_id}", self.modrinth_api);
        let v = self.api_get_json(&url, "modrinth")?;
        serde_json::from_value(v).map_err(|e| {
            ApiError::new(ErrorCode::ProviderUnavailable, "Modrinth 版本结构异常")
                .with_detail(format!("社区 API modrinth（api.modrinth.com）：{e}"))
        })
    }

    fn modrinth_project(&self, project_id: &str) -> Result<MrProject, ApiError> {
        let url = format!("{}/project/{project_id}", self.modrinth_api);
        let v = self.api_get_json(&url, "modrinth")?;
        serde_json::from_value(v).map_err(|e| {
            ApiError::new(ErrorCode::ProviderUnavailable, "Modrinth 项目结构异常")
                .with_detail(format!("社区 API modrinth（api.modrinth.com）：{e}"))
        })
    }

    fn hangar_versions(&self, project_id: &str) -> Result<GetVersionsOut, ApiError> {
        let (owner, slug) = parse_hangar_project(project_id)?;
        let url = format!("{}/projects/{owner}/{slug}/versions", self.hangar_api);
        let v = self.api_get_json(&url, "hangar")?;
        let result = v
            .get("result")
            .and_then(|x| x.as_array())
            .ok_or_else(|| {
                ApiError::new(ErrorCode::ProviderUnavailable, "Hangar 版本列表缺少 result")
            })?;
        let mut versions = Vec::new();
        for item in result {
            let name = item
                .get("name")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            let mut game_versions: Vec<String> = Vec::new();
            let mut loaders: Vec<String> = Vec::new();
            if let Some(pd) = item.get("platformDependencies").and_then(|x| x.as_object()) {
                for (platform, vers) in pd {
                    loaders.push(platform.to_ascii_lowercase());
                    if let Some(arr) = vers.as_array() {
                        for gv in arr {
                            if let Some(s) = gv.as_str() {
                                if !game_versions.iter().any(|x| x == s) {
                                    game_versions.push(s.to_string());
                                }
                            }
                        }
                    }
                }
            }
            let file_name = format!("{slug}-{name}.jar");
            let file_size = item
                .get("downloads")
                .and_then(|d| d.as_object())
                .and_then(|o| o.values().next())
                .and_then(|p| p.pointer("/fileInfo/sizeBytes"))
                .and_then(|x| x.as_i64())
                .unwrap_or(0);
            versions.push(ResourceVersionOut {
                version_id: name,
                game_versions,
                loaders,
                file_name,
                file_size,
                hashes: VersionHashesOut {
                    sha1: None,
                    sha512: None,
                },
            });
        }
        Ok(GetVersionsOut { versions })
    }
}

fn non_empty(s: Option<&str>) -> Option<String> {
    s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty())
}

fn parse_hangar_project(project_id: &str) -> Result<(String, String), ApiError> {
    let mut parts = project_id.split('/');
    let owner = parts.next().unwrap_or("");
    let slug = parts.next().unwrap_or("");
    if owner.is_empty() || slug.is_empty() || parts.next().is_some() {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "Hangar 的 projectId 应为 owner/slug 形态",
        ));
    }
    if !owner
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "Hangar 的 projectId 含非法字符",
        ));
    }
    Ok((owner.to_string(), slug.to_string()))
}

fn http_status_error(
    source_id: &str,
    url: &str,
    code: u16,
    retry_after: Option<&str>,
) -> ApiError {
    let host = host_of(url);
    let err = match code {
        429 => ApiError::new(
            ErrorCode::RateLimited,
            format!("{source_id} 请求过于频繁（HTTP 429），请稍后再试"),
        ),
        404 => ApiError::new(
            ErrorCode::InvalidArgument,
            format!("{source_id} 未找到对应项目或版本（HTTP 404）"),
        ),
        403 => ApiError::new(
            ErrorCode::ProviderUnavailable,
            format!("{source_id} 拒绝访问（HTTP 403）"),
        ),
        500..=599 => ApiError::new(
            ErrorCode::ProviderUnavailable,
            format!("{source_id} 服务异常（HTTP {code}）"),
        ),
        _ => ApiError::new(
            ErrorCode::InvalidArgument,
            format!("{source_id} 返回异常（HTTP {code}）"),
        ),
    };
    err.with_detail(format!(
        "社区 API {source_id}（{host}）：HTTP {code}，Retry-After={}",
        retry_after.unwrap_or("无")
    ))
}

// ============================== Modrinth / Hangar 数据结构 ==============================

#[derive(Debug, Clone, Deserialize, Default)]
struct MrHashes {
    #[serde(default)]
    sha1: Option<String>,
    #[serde(default)]
    sha512: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct MrFile {
    #[serde(default)]
    filename: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    hashes: MrHashes,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    size: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct MrDependency {
    #[serde(default)]
    version_id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    dependency_type: String,
}

#[derive(Debug, Clone, Deserialize)]
struct MrVersion {
    #[serde(default)]
    id: String,
    #[serde(default)]
    project_id: String,
    #[serde(default)]
    version_type: String,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    #[serde(default)]
    dependencies: Vec<MrDependency>,
    #[serde(default)]
    files: Vec<MrFile>,
    #[serde(default)]
    date_published: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct MrLicense {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Clone, Deserialize)]
struct MrProject {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    license: Option<MrLicense>,
}

impl MrProject {
    fn license_name(&self) -> String {
        match &self.license {
            Some(l) if !l.name.trim().is_empty() => l.name.clone(),
            Some(l) if !l.id.trim().is_empty() => l.id.clone(),
            _ => String::new(),
        }
    }
    fn display_name(&self) -> String {
        if !self.title.trim().is_empty() {
            self.title.clone()
        } else if !self.slug.trim().is_empty() {
            self.slug.clone()
        } else {
            self.id.clone()
        }
    }
}

fn primary_file(v: &MrVersion) -> Result<&MrFile, ApiError> {
    if let Some(f) = v.files.iter().find(|f| f.primary && !f.url.is_empty()) {
        return Ok(f);
    }
    v.files
        .iter()
        .find(|f| !f.url.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::ProviderUnavailable,
                format!("版本 {} 没有可用文件", v.id),
            )
        })
}

// ============================== M9 下载与依赖解析 ==============================

#[derive(Debug, Clone)]
struct PlanItem {
    project_id: String,
    version_id: String,
    title: String,
    file_name: String,
    url: String,
    size: i64,
    hashes: VersionHashesOut,
    license: String,
    is_root: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DepRef {
    project_id: String,
    title: String,
}

struct DownloadPlan {
    items: Vec<PlanItem>,
    optional: Vec<DepRef>,
    not_auto: Vec<DepRef>,
    satisfied: Vec<DepRef>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn file_mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn canonical_string(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string()
}

fn make_dedup_key(path: &str, size: u64, mtime_ms: i64) -> String {
    format!("{path}|{size}|{mtime_ms}")
}

fn compute_record_hashes(path: &Path) -> RecordHashes {
    RecordHashes {
        sha1: hash_file(path, HashAlg::Sha1).ok(),
        sha512: hash_file(path, HashAlg::Sha512).ok(),
        sha256: hash_file(path, HashAlg::Sha256).ok(),
    }
}

/// 远端文件名清洗：去掉路径分隔符、控制字符、超长截断；空名兜底。
fn sanitize_file_name(raw: &str) -> String {
    let base = raw
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or("")
        .trim();
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '\0' && *c != '/' && *c != '\\' && *c != ':')
        .collect();
    let mut name = cleaned.trim_matches('.').to_string();
    if name.is_empty() {
        name = "resource.bin".to_string();
    }
    // 按字节截断到 180 以内，保留扩展名。
    if name.len() > 180 {
        let ext = Path::new(&name)
            .extension()
            .map(|e| e.to_string_lossy().to_string())
            .unwrap_or_default();
        let keep = 180usize.saturating_sub(ext.len() + 1);
        let mut cut = String::new();
        for ch in name.chars() {
            if cut.len() + ch.len_utf8() > keep {
                break;
            }
            cut.push(ch);
        }
        name = if ext.is_empty() {
            cut
        } else {
            format!("{cut}.{ext}")
        };
    }
    name
}

fn unique_dest(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(file_name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| file_name.to_string());
    let ext = p
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    for i in 1..10_000 {
        let name = if ext.is_empty() {
            format!("{stem}_{i}")
        } else {
            format!("{stem}_{i}.{ext}")
        };
        let c = dir.join(&name);
        if !c.exists() {
            return c;
        }
    }
    dir.join(format!("{stem}_{}", Uuid::new_v4()))
}

impl ResourceService {
    fn check_type_for_instance(
        &self,
        instance: &InstanceRecord,
        kind: &str,
    ) -> Result<(), ApiError> {
        let allowed: &[&str] = if instance.instance_type == "server" {
            &["plugin"]
        } else {
            &["mod", "resourcepack", "shader", "save"]
        };
        if !allowed.contains(&kind) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "{} 实例不支持资源类型 {kind}（允许：{}）",
                    instance.instance_type,
                    allowed.join(" / ")
                ),
            ));
        }
        Ok(())
    }

    fn kind_dir(root: &Path, kind: &str) -> PathBuf {
        match kind {
            "mod" => root.join("mods"),
            "resourcepack" => root.join("resourcepacks"),
            "shader" => root.join("shaderpacks"),
            "plugin" => root.join("plugins"),
            "save" => root.join("saves"),
            _ => root.join("mods"),
        }
    }

    fn scope_instances(&self, instance: &InstanceRecord) -> Vec<String> {
        if instance.storage_mode == "shared" {
            let mut v = self.instances.instances_sharing_root(&instance.dir_path);
            if !v.contains(&instance.instance_id) {
                v.push(instance.instance_id.clone());
            }
            v
        } else {
            vec![instance.instance_id.clone()]
        }
    }

    fn installed_project_ids(&self, instance_id: &str) -> HashSet<String> {
        let mut out = HashSet::new();
        if let Ok(data) = self.registry.lock() {
            for r in &data.resources {
                if r.instances.iter().any(|x| x == instance_id) {
                    if let Some(pid) = &r.project_id {
                        out.insert(pid.clone());
                    }
                }
            }
        }
        out
    }

    fn installed_project_version(
        &self,
        instance_id: &str,
        project_id: &str,
        version_id: &str,
    ) -> Option<String> {
        if let Ok(data) = self.registry.lock() {
            for r in &data.resources {
                if r.instances.iter().any(|x| x == instance_id)
                    && r.project_id.as_deref() == Some(project_id)
                    && r.version_id.as_deref() == Some(version_id)
                {
                    return Some(r.resource_id.clone());
                }
            }
        }
        None
    }

    fn register_physical(&self, mut rec: ResourceRecord) -> Result<ResourceRecord, ApiError> {
        let mut data = self
            .registry
            .lock()
            .map_err(|_| ApiError::new(ErrorCode::InvalidArgument, "资源登记状态不可用"))?;
        if let Some(existing) = data
            .resources
            .iter_mut()
            .find(|r| r.physical_path == rec.physical_path)
        {
            for iid in rec.instances.drain(..) {
                if !existing.instances.contains(&iid) {
                    existing.instances.push(iid);
                }
            }
            if existing.source_provider == "local" && rec.source_provider != "local" {
                existing.source_provider = rec.source_provider;
                existing.project_id = rec.project_id;
                existing.version_id = rec.version_id;
                existing.license = rec.license;
            }
            existing.hashes = rec.hashes;
            existing.size_bytes = rec.size_bytes;
            existing.mtime_ms = rec.mtime_ms;
            existing.dedup_key = rec.dedup_key;
            let out = existing.clone();
            self.save_registry(&data)?;
            return Ok(out);
        }
        data.resources.push(rec.clone());
        self.save_registry(&data)?;
        Ok(rec)
    }

    fn build_record(
        &self,
        instance: &InstanceRecord,
        kind: &str,
        file_name: &str,
        source_provider: &str,
        project_id: Option<String>,
        version_id: Option<String>,
        license: String,
        path: &Path,
    ) -> Result<ResourceRecord, ApiError> {
        let meta = fs::metadata(path).map_err(|e| {
            ApiError::new(ErrorCode::InvalidArgument, format!("文件元数据不可读：{e}"))
        })?;
        let physical = canonical_string(path);
        let size = meta.len();
        let mtime = file_mtime_ms(&meta);
        Ok(ResourceRecord {
            resource_id: Uuid::new_v4().to_string(),
            kind: kind.to_string(),
            file_name: file_name.to_string(),
            source_provider: source_provider.to_string(),
            project_id,
            version_id,
            license,
            installed_at: now_ms(),
            physical_path: physical.clone(),
            dedup_key: make_dedup_key(&physical, size, mtime),
            instances: self.scope_instances(instance),
            hashes: compute_record_hashes(path),
            size_bytes: size,
            mtime_ms: mtime,
        })
    }

    /// 校验模组/插件与实例的游戏版本、加载器是否兼容；不兼容返回可读原因。
    fn incompatible_reason(
        &self,
        instance: &InstanceRecord,
        kind: &str,
        v: &MrVersion,
    ) -> Option<String> {
        if kind != "mod" && kind != "plugin" {
            return None;
        }
        let loader = instance.loader_type.as_str();
        if loader == "vanilla" || loader.is_empty() {
            return Some("实例尚未安装加载器/服务端核心".to_string());
        }
        let mc = crate::loaders::base_mc_version(Path::new(&instance.dir_path), &instance.version_id);
        if mc.is_empty() {
            return Some("实例尚未设置游戏版本".to_string());
        }
        if !v.game_versions.iter().any(|g| g == &mc) {
            return Some(format!(
                "不支持游戏版本 {mc}（该版本支持：{}）",
                if v.game_versions.is_empty() {
                    "无".to_string()
                } else {
                    v.game_versions.join(" / ")
                }
            ));
        }
        if !v.loaders.iter().any(|l| l == loader) {
            return Some(format!(
                "不支持加载器 {loader}（该版本支持：{}）",
                if v.loaders.is_empty() {
                    "无".to_string()
                } else {
                    v.loaders.join(" / ")
                }
            ));
        }
        None
    }

    fn pick_best_version(
        &self,
        versions: &[MrVersion],
        mc: &str,
        loader: &str,
    ) -> Option<MrVersion> {
        let mut best: Option<&MrVersion> = None;
        let mut best_key: (u8, u8, u8, &str) = (0, 0, 0, "");
        for v in versions {
            if !v.game_versions.iter().any(|g| g == mc) {
                continue;
            }
            if !v.loaders.iter().any(|l| l == loader) {
                continue;
            }
            let exact_mc = v.game_versions.len() == 1 && v.game_versions[0] == mc;
            let exact_loader = v.loaders.len() == 1 && v.loaders[0] == loader;
            let channel = match v.version_type.as_str() {
                "release" => 2u8,
                "beta" => 1u8,
                _ => 0u8,
            };
            let key = (
                exact_mc as u8,
                exact_loader as u8,
                channel,
                v.date_published.as_str(),
            );
            if best.is_none() || key > best_key {
                best = Some(v);
                best_key = key;
            }
        }
        best.cloned()
    }

    fn resolve_plan(
        &self,
        root_version: &MrVersion,
        root_project: &MrProject,
        kind: &str,
        instance: &InstanceRecord,
        ctl: &TaskCtl,
    ) -> Result<DownloadPlan, ApiError> {
        let root_file = primary_file(root_version)?;
        let root_item = PlanItem {
            project_id: root_version.project_id.clone(),
            version_id: root_version.id.clone(),
            title: root_project.display_name(),
            file_name: root_file.filename.clone(),
            url: root_file.url.clone(),
            size: root_file.size,
            hashes: VersionHashesOut {
                sha1: non_empty(root_file.hashes.sha1.as_deref()),
                sha512: non_empty(root_file.hashes.sha512.as_deref()),
            },
            license: root_project.license_name(),
            is_root: true,
        };
        let mut plan = DownloadPlan {
            items: vec![root_item],
            optional: Vec::new(),
            not_auto: Vec::new(),
            satisfied: Vec::new(),
        };
        // 依赖解析只对 mod/plugin 做；资源包/光影不自动装依赖（4.1 依赖补齐针对模组）。
        if kind != "mod" && kind != "plugin" {
            return Ok(plan);
        }
        let mc = crate::loaders::base_mc_version(Path::new(&instance.dir_path), &instance.version_id);
        let loader = instance.loader_type.clone();
        let installed = self.installed_project_ids(&instance.instance_id);
        let mut planned: HashSet<String> = HashSet::new();
        planned.insert(root_version.project_id.clone());
        let mut queue: VecDeque<(MrVersion, String, String, usize)> = VecDeque::new();
        queue.push_back((
            root_version.clone(),
            root_project.display_name(),
            root_project.license_name(),
            0usize,
        ));
        let mut project_cache: HashMap<String, MrProject> = HashMap::new();
        project_cache.insert(root_version.project_id.clone(), root_project.clone());
        let fetch_project = |this: &Self,
                                 pid: &str,
                                 cache: &mut HashMap<String, MrProject>|
         -> MrProject {
            if let Some(p) = cache.get(pid) {
                return p.clone();
            }
            let p = this.modrinth_project(pid).unwrap_or(MrProject {
                id: pid.to_string(),
                title: pid.to_string(),
                slug: pid.to_string(),
                license: None,
            });
            cache.insert(pid.to_string(), p.clone());
            p
        };

        while let Some((ver, _title, _license, depth)) = queue.pop_front() {
            ctl.checkpoint()?;
            for dep in &ver.dependencies {
                let dep_type = dep.dependency_type.as_str();
                if dep_type == "embedded" {
                    continue;
                }
                let mut dep_pid = dep.project_id.clone().unwrap_or_default();
                let mut dep_ver_fixed: Option<MrVersion> = None;
                if dep_pid.is_empty() {
                    if let Some(vid) = &dep.version_id {
                        let v = self.modrinth_version(vid)?;
                        dep_pid = v.project_id.clone();
                        dep_ver_fixed = Some(v);
                    }
                }
                if dep_pid.is_empty() {
                    continue;
                }
                let proj = fetch_project(self, &dep_pid, &mut project_cache);
                let dep_title = proj.display_name();
                match dep_type {
                    "incompatible" => {
                        return Err(ApiError::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "依赖不兼容：{}（{}）与当前安装项冲突，已拒绝安装",
                                dep_title, dep_pid
                            ),
                        ));
                    }
                    "optional" => {
                        if !plan.optional.iter().any(|x| x.project_id == dep_pid) {
                            plan.optional.push(DepRef {
                                project_id: dep_pid,
                                title: dep_title,
                            });
                        }
                        continue;
                    }
                    "required" => {}
                    _ => continue,
                }
                if planned.contains(&dep_pid) {
                    continue;
                }
                if installed.contains(&dep_pid) {
                    planned.insert(dep_pid.clone());
                    plan.satisfied.push(DepRef {
                        project_id: dep_pid,
                        title: dep_title,
                    });
                    continue;
                }
                // A→B→C 自动装齐；C 再依赖 D（depth>=2 时发现）只列出不自动装。
                if depth >= 2 {
                    if !plan.not_auto.iter().any(|x| x.project_id == dep_pid) {
                        plan.not_auto.push(DepRef {
                            project_id: dep_pid.clone(),
                            title: dep_title,
                        });
                    }
                    planned.insert(dep_pid);
                    continue;
                }
                let dep_version = if let Some(v) = dep_ver_fixed {
                    v
                } else if let Some(vid) = &dep.version_id {
                    let v = self.modrinth_version(vid)?;
                    if v.project_id != dep_pid {
                        return Err(ApiError::new(
                            ErrorCode::InvalidArgument,
                            format!("依赖 {dep_title} 的 versionId 与 projectId 不匹配"),
                        ));
                    }
                    v
                } else {
                    let versions = self.modrinth_versions(&dep_pid)?;
                    self.pick_best_version(&versions, &mc, &loader)
                        .ok_or_else(|| {
                            ApiError::new(
                                ErrorCode::InvalidArgument,
                                format!(
                                    "依赖不兼容：{dep_title}（{dep_pid}）没有支持 {mc} / {loader} 的版本"
                                ),
                            )
                        })?
                };
                if let Some(reason) = self.incompatible_reason(instance, kind, &dep_version) {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!("依赖不兼容：{dep_title}（{dep_pid}）{reason}"),
                    ));
                }
                let file = primary_file(&dep_version)?;
                planned.insert(dep_pid.clone());
                plan.items.push(PlanItem {
                    project_id: dep_pid,
                    version_id: dep_version.id.clone(),
                    title: dep_title.clone(),
                    file_name: file.filename.clone(),
                    url: file.url.clone(),
                    size: file.size,
                    hashes: VersionHashesOut {
                        sha1: non_empty(file.hashes.sha1.as_deref()),
                        sha512: non_empty(file.hashes.sha512.as_deref()),
                    },
                    license: proj.license_name(),
                    is_root: false,
                });
                queue.push_back((dep_version, dep_title, proj.license_name(), depth + 1));
            }
        }
        Ok(plan)
    }

    pub fn download(&self, params: &DownloadParams) -> Result<DownloadOut, ApiError> {
        let kind = params.kind.trim();
        if !DOWNLOAD_TYPES.contains(&kind) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("type 取值非法：{kind}"),
            ));
        }
        let provider = params.provider.as_deref().unwrap_or("modrinth").trim();
        if provider != "modrinth" && provider != "hangar" {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("provider 取值非法：{provider}（应为 modrinth | hangar）"),
            ));
        }
        if params.project_id.trim().is_empty() || params.version_id.trim().is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "projectId 与 versionId 不能为空",
            ));
        }
        let instance = self.instances.find(&params.instance_id)?;
        self.check_type_for_instance(&instance, kind)?;
        if self.is_busy(&instance.instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "实例正在运行或已有安装任务进行中",
            ));
        }
        if !self.mark_busy(&instance.instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "实例正在运行或已有安装任务进行中",
            ));
        }
        let service = self.clone();
        let p = params.clone();
        let iid = instance.instance_id.clone();
        let task_id = self.tasks.spawn(false, move |ctl| {
            let res = service.run_download(&p, &instance, &ctl);
            service.unmark_busy(&iid);
            res
        });
        Ok(DownloadOut { task_id })
    }

    fn run_download(
        &self,
        params: &DownloadParams,
        instance: &InstanceRecord,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        let kind = params.kind.trim();
        let provider = params.provider.as_deref().unwrap_or("modrinth").trim();
        if provider == "hangar" {
            return Err(ApiError::new(
                ErrorCode::HashMismatch,
                "Hangar 未提供可校验的哈希，按规则拒绝下载",
            ));
        }
        let root_version = self.modrinth_version(&params.version_id)?;
        if root_version.project_id != params.project_id {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "versionId 与 projectId 不匹配",
            ));
        }
        let root_project = self.modrinth_project(&params.project_id)?;
        if let Some(reason) = self.incompatible_reason(instance, kind, &root_version) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("{} 不兼容：{reason}", root_project.display_name()),
            ));
        }
        if let Some(rid) =
            self.installed_project_version(&instance.instance_id, &params.project_id, &params.version_id)
        {
            return Ok(json!({
                "installed": [],
                "alreadyInstalled": [{
                    "projectId": params.project_id,
                    "versionId": params.version_id,
                    "resourceId": rid,
                }],
                "missing": [],
                "optional": [],
                "notAutoInstalled": [],
                "satisfied": []
            }));
        }
        let plan = self.resolve_plan(&root_version, &root_project, kind, instance, ctl)?;
        let root = Path::new(&instance.dir_path);
        let mut installed_items = Vec::new();
        let mut missing_items = Vec::new();
        for (idx, item) in plan.items.iter().enumerate() {
            ctl.checkpoint()?;
            let item_kind = if item.is_root { kind } else { kind };
            let dir = Self::kind_dir(root, item_kind);
            if let Err(e) = fs::create_dir_all(&dir) {
                let err = ApiError::new(
                    ErrorCode::DiskFull,
                    format!("无法创建资源目录：{e}"),
                );
                if item.is_root {
                    return Err(err);
                }
                missing_items.push(json!({
                    "projectId": item.project_id,
                    "versionId": item.version_id,
                    "fileName": item.file_name,
                    "code": err.code.as_str(),
                    "message": err.message,
                }));
                continue;
            }
            let safe_name = sanitize_file_name(&item.file_name);
            let dest = unique_dest(&dir, &safe_name);
            let mut expected: Vec<ExpectedHash> = Vec::new();
            if let Some(h) = &item.hashes.sha1 {
                expected.push(ExpectedHash {
                    alg: HashAlg::Sha1,
                    hex: h.clone(),
                });
            }
            if let Some(h) = &item.hashes.sha512 {
                expected.push(ExpectedHash {
                    alg: HashAlg::Sha512,
                    hex: h.clone(),
                });
            }
            if expected.is_empty() {
                let err = ApiError::new(
                    ErrorCode::HashMismatch,
                    format!("{} 缺少可用哈希，拒绝下载", item.title),
                );
                if item.is_root {
                    return Err(err);
                }
                missing_items.push(json!({
                    "projectId": item.project_id,
                    "versionId": item.version_id,
                    "fileName": item.file_name,
                    "code": err.code.as_str(),
                    "message": err.message,
                }));
                continue;
            }
            let dl = self.engine.download_file(
                &item.url,
                &dest,
                &expected,
                if item.size > 0 { Some(item.size as u64) } else { None },
                ctl,
            );
            if let Err(e) = dl {
                let _ = fs::remove_file(&dest);
                if item.is_root {
                    return Err(e);
                }
                missing_items.push(json!({
                    "projectId": item.project_id,
                    "versionId": item.version_id,
                    "fileName": item.file_name,
                    "code": e.code.as_str(),
                    "message": e.message,
                }));
                continue;
            }
            // 结构校验：mod/plugin 验 jar 魔数；shader 验 shaders/；resourcepack 验 pack.mcmeta。
            let check = match item_kind {
                "mod" | "plugin" => archive::check_jar_file(&dest),
                "shader" => {
                    if archive::zip_has_shaders_dir(&dest).unwrap_or(false) {
                        Ok(())
                    } else {
                        Err(ApiError::new(
                            ErrorCode::InvalidArgument,
                            "下载的压缩包不含 shaders/ 目录，不是有效光影包",
                        ))
                    }
                }
                "resourcepack" => {
                    if archive::zip_has_root_file(&dest, "pack.mcmeta").unwrap_or(false) {
                        Ok(())
                    } else {
                        Err(ApiError::new(
                            ErrorCode::InvalidArgument,
                            "下载的压缩包缺少 pack.mcmeta，不是有效资源包",
                        ))
                    }
                }
                _ => Ok(()),
            };
            if let Err(e) = check {
                let _ = fs::remove_file(&dest);
                if item.is_root {
                    return Err(e);
                }
                missing_items.push(json!({
                    "projectId": item.project_id,
                    "versionId": item.version_id,
                    "fileName": item.file_name,
                    "code": e.code.as_str(),
                    "message": e.message,
                }));
                continue;
            }
            let dest_name = dest
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| safe_name.clone());
            let rec = self.build_record(
                instance,
                item_kind,
                &dest_name,
                "modrinth",
                Some(item.project_id.clone()),
                Some(item.version_id.clone()),
                item.license.clone(),
                &dest,
            )?;
            let rec = self.register_physical(rec)?;
            installed_items.push(json!({
                "projectId": item.project_id,
                "versionId": item.version_id,
                "fileName": dest_name,
                "resourceId": rec.resource_id,
                "isRoot": item.is_root,
                "index": idx,
            }));
        }
        ctl.progress(Phase::Install, 1, 1, 0);
        Ok(json!({
            "installed": installed_items,
            "alreadyInstalled": [],
            "missing": missing_items,
            "optional": plan.optional,
            "notAutoInstalled": plan.not_auto,
            "satisfied": plan.satisfied,
        }))
    }

    // ============================== 已装列表 / 扫描 / 导入 / 移除 ==============================

    pub fn list(&self, params: &ListResourcesParams) -> Result<ListResourcesOut, ApiError> {
        let instance = self.instances.find(&params.instance_id)?;
        let kind_filter = params
            .kind
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        if let Some(k) = kind_filter {
            if !RESOURCE_TYPES.contains(&k) {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("type 取值非法：{k}"),
                ));
            }
        }
        let allowed: &[&str] = if instance.instance_type == "server" {
            &["plugin"]
        } else {
            &["mod", "resourcepack", "shader", "save"]
        };
        let data = self
            .registry
            .lock()
            .map_err(|_| ApiError::new(ErrorCode::InvalidArgument, "资源登记状态不可用"))?;
        let mut items: Vec<ResourceItemOut> = data
            .resources
            .iter()
            .filter(|r| r.instances.iter().any(|x| x == &instance.instance_id))
            .filter(|r| allowed.contains(&r.kind.as_str()))
            .filter(|r| kind_filter.map(|k| r.kind == k).unwrap_or(true))
            .map(|r| ResourceItemOut {
                resource_id: r.resource_id.clone(),
                kind: r.kind.clone(),
                file_name: r.file_name.clone(),
                source_provider: r.source_provider.clone(),
                project_id: r.project_id.clone(),
                version_id: r.version_id.clone(),
                license: r.license.clone(),
                installed_at: r.installed_at,
            })
            .collect();
        items.sort_by(|a, b| {
            b.installed_at
                .cmp(&a.installed_at)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        let total = items.len();
        Ok(ListResourcesOut { items, total })
    }

    pub fn scan(&self, params: &ScanParams) -> Result<ScanOut, ApiError> {
        let instance = self.instances.find(&params.instance_id)?;
        if self.is_busy(&instance.instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "实例正在运行或已有安装任务进行中",
            ));
        }
        let root = PathBuf::from(&instance.dir_path);
        if !root.is_dir() {
            return Err(ApiError::new(
                ErrorCode::DirNotAuthorized,
                "实例目录不存在或不可读",
            ));
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut out = ScanOut {
            registered: Vec::new(),
            skipped: Vec::new(),
            partial: false,
        };
        let scan_dirs: Vec<(&str, &str)> = if instance.instance_type == "server" {
            vec![("plugins", "plugin")]
        } else {
            vec![
                ("mods", "mod"),
                ("resourcepacks", "resourcepack"),
                ("shaderpacks", "shader"),
                ("saves", "save"),
            ]
        };
        for (dir_name, kind) in scan_dirs {
            let dir = root.join(dir_name);
            if !dir.is_dir() {
                continue;
            }
            let entries = match fs::read_dir(&dir) {
                Ok(e) => e,
                Err(_) => continue,
            };
            for ent in entries.flatten() {
                if Instant::now() >= deadline {
                    out.partial = true;
                    break;
                }
                let name = ent.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let path = ent.path();
                let meta = match ent.metadata() {
                    Ok(m) => m,
                    Err(_) => {
                        out.skipped.push(SkippedOut {
                            file_name: name,
                            reason: "corrupted".to_string(),
                        });
                        continue;
                    }
                };
                if kind == "save" {
                    if !meta.is_dir() {
                        continue;
                    }
                    if !path.join("level.dat").is_file() {
                        out.skipped.push(SkippedOut {
                            file_name: name,
                            reason: "corrupted".to_string(),
                        });
                        continue;
                    }
                } else {
                    if !meta.is_file() {
                        continue;
                    }
                    let lower = name.to_ascii_lowercase();
                    let ext_ok = if kind == "mod" || kind == "plugin" {
                        lower.ends_with(".jar")
                    } else {
                        lower.ends_with(".zip")
                    };
                    if !ext_ok {
                        out.skipped.push(SkippedOut {
                            file_name: name,
                            reason: "unsupported".to_string(),
                        });
                        continue;
                    }
                    if meta.len() > 512 * 1024 * 1024 {
                        out.skipped.push(SkippedOut {
                            file_name: name,
                            reason: "too_large".to_string(),
                        });
                        continue;
                    }
                    let ok = match kind {
                        "mod" | "plugin" => archive::check_jar_file(&path).is_ok(),
                        "resourcepack" => {
                            archive::validate_zip_safe(&path).is_ok()
                                && archive::zip_has_root_file(&path, "pack.mcmeta")
                                    .unwrap_or(false)
                        }
                        "shader" => {
                            archive::validate_zip_safe(&path).is_ok()
                                && archive::zip_has_shaders_dir(&path).unwrap_or(false)
                        }
                        _ => false,
                    };
                    if !ok {
                        out.skipped.push(SkippedOut {
                            file_name: name,
                            reason: "corrupted".to_string(),
                        });
                        continue;
                    }
                }
                let physical = canonical_string(&path);
                let scope = self.scope_instances(&instance);
                let existing_id: Option<Option<String>> = {
                    let mut data = self.registry.lock().map_err(|_| {
                        ApiError::new(ErrorCode::InvalidArgument, "资源登记状态不可用")
                    })?;
                    if let Some(existing) = data
                        .resources
                        .iter_mut()
                        .find(|r| r.physical_path == physical)
                    {
                        let already = existing
                            .instances
                            .iter()
                            .any(|x| x == &instance.instance_id);
                        let mut added = false;
                        for iid in &scope {
                            if !existing.instances.contains(iid) {
                                existing.instances.push(iid.clone());
                                added = true;
                            }
                        }
                        let rid = existing.resource_id.clone();
                        if added {
                            self.save_registry(&data)?;
                        }
                        if already {
                            Some(None)
                        } else {
                            Some(Some(rid))
                        }
                    } else {
                        None
                    }
                };
                match existing_id {
                    Some(None) => {
                        out.skipped.push(SkippedOut {
                            file_name: name,
                            reason: "duplicate".to_string(),
                        });
                        continue;
                    }
                    Some(Some(rid)) => {
                        out.registered.push(ScannedOut {
                            resource_id: rid,
                            kind: kind.to_string(),
                            file_name: name,
                            source_provider: "local".to_string(),
                        });
                        continue;
                    }
                    None => {}
                }
                let rec = self.build_record(
                    &instance,
                    kind,
                    &name,
                    "local",
                    None,
                    None,
                    String::new(),
                    &path,
                )?;
                let rec = self.register_physical(rec)?;
                out.registered.push(ScannedOut {
                    resource_id: rec.resource_id,
                    kind: kind.to_string(),
                    file_name: name,
                    source_provider: "local".to_string(),
                });
                if Instant::now() >= deadline {
                    out.partial = true;
                    break;
                }
            }
            if out.partial {
                break;
            }
        }
        Ok(out)
    }

    pub fn import_local(&self, params: &ImportLocalParams) -> Result<ImportLocalOut, ApiError> {
        let instance = self.instances.find(&params.instance_id)?;
        let kind = params.kind.trim();
        self.check_type_for_instance(&instance, kind)?;
        if self.is_busy(&instance.instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "实例正在运行或已有安装任务进行中",
            ));
        }
        let strategy = params
            .conflict_strategy
            .as_deref()
            .unwrap_or("rename")
            .trim();
        if !["rename", "overwrite", "skip"].contains(&strategy) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("conflictStrategy 取值非法：{strategy}"),
            ));
        }
        let handle = self
            .file_auth
            .get(&params.file_id, FilePurpose::ImportResource)?;
        let meta = fs::metadata(&handle.path).map_err(|_| {
            ApiError::new(ErrorCode::FileNotAuthorized, "fileId 对应的文件已不存在")
        })?;
        if meta.len() > FilePurpose::ImportResource.max_bytes() {
            return Err(ApiError::new(
                ErrorCode::FileTooLarge,
                "文件超过导入大小上限（2GB）",
            ));
        }
        let source_name = handle.name.clone();
        let lower = source_name.to_ascii_lowercase();
        let root = PathBuf::from(&instance.dir_path);
        if !root.is_dir() {
            return Err(ApiError::new(
                ErrorCode::DirNotAuthorized,
                "实例目录不存在或不可读",
            ));
        }
        let mut imported = Vec::new();
        let mut conflicts = Vec::new();
        if kind == "save" {
            if !lower.ends_with(".zip") {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    "存档导入只接受 .zip 压缩包",
                ));
            }
            archive::validate_zip_safe(&handle.path)?;
            let level_entry = archive::find_save_level_dat(&handle.path)?;
            let (level_name, _world_ver) = archive::read_level_info(&handle.path, &level_entry)?;
            let saves_dir = root.join("saves");
            fs::create_dir_all(&saves_dir).map_err(|e| {
                ApiError::new(ErrorCode::DiskFull, format!("创建 saves 目录失败：{e}"))
            })?;
            let mut target_name = level_name.clone();
            let dest = saves_dir.join(&target_name);
            if dest.exists() {
                match strategy {
                    "skip" => {
                        conflicts.push(ConflictOut {
                            file_name: source_name,
                            resolved: "skip".to_string(),
                            renamed_to: None,
                        });
                        return Ok(ImportLocalOut {
                            imported_resource_ids: imported,
                            conflicts,
                        });
                    }
                    "overwrite" => {
                        conflicts.push(ConflictOut {
                            file_name: source_name,
                            resolved: "overwrite".to_string(),
                            renamed_to: None,
                        });
                    }
                    _ => {
                        let mut chosen: Option<String> = None;
                        for i in 1..10_000 {
                            let cand = format!("{level_name}_{i}");
                            if !saves_dir.join(&cand).exists() {
                                chosen = Some(cand);
                                break;
                            }
                        }
                        target_name = chosen.ok_or_else(|| {
                            ApiError::new(ErrorCode::ImportConflict, "无法为存档生成不冲突的目录名")
                        })?;
                        conflicts.push(ConflictOut {
                            file_name: source_name,
                            resolved: "rename".to_string(),
                            renamed_to: Some(target_name.clone()),
                        });
                    }
                }
            }
            let dest = saves_dir.join(&target_name);
            archive::extract_save_zip(&handle.path, &level_entry, &dest)?;
            let rec = self.build_record(
                &instance,
                "save",
                &target_name,
                "local",
                None,
                None,
                String::new(),
                &dest,
            )?;
            let rec = self.register_physical(rec)?;
            imported.push(rec.resource_id);
            return Ok(ImportLocalOut {
                imported_resource_ids: imported,
                conflicts,
            });
        }
        // 文件类资源：mod/plugin 只收 .jar；resourcepack/shader 只收 .zip
        match kind {
            "mod" | "plugin" => {
                if !lower.ends_with(".jar") {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        "模组/插件导入只接受 .jar 文件",
                    ));
                }
                archive::check_jar_file(&handle.path)?;
            }
            "resourcepack" => {
                if !lower.ends_with(".zip") {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        "资源包导入只接受 .zip 压缩包",
                    ));
                }
                archive::validate_zip_safe(&handle.path)?;
                if !archive::zip_has_root_file(&handle.path, "pack.mcmeta")? {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        "压缩包缺少 pack.mcmeta，不是有效资源包",
                    ));
                }
            }
            "shader" => {
                if !lower.ends_with(".zip") {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        "光影导入只接受 .zip 压缩包",
                    ));
                }
                archive::validate_zip_safe(&handle.path)?;
                if !archive::zip_has_shaders_dir(&handle.path)? {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        "压缩包不含 shaders/ 目录，不是有效光影包",
                    ));
                }
            }
            _ => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("不支持的导入类型：{kind}"),
                ));
            }
        }
        let dir = Self::kind_dir(&root, kind);
        fs::create_dir_all(&dir).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("创建资源目录失败：{e}"))
        })?;
        let safe_name = sanitize_file_name(&source_name);
        let mut dest = dir.join(&safe_name);
        if dest.exists() {
            match strategy {
                "skip" => {
                    conflicts.push(ConflictOut {
                        file_name: source_name,
                        resolved: "skip".to_string(),
                        renamed_to: None,
                    });
                    return Ok(ImportLocalOut {
                        imported_resource_ids: imported,
                        conflicts,
                    });
                }
                "overwrite" => {
                    conflicts.push(ConflictOut {
                        file_name: source_name,
                        resolved: "overwrite".to_string(),
                        renamed_to: None,
                    });
                }
                _ => {
                    dest = unique_dest(&dir, &safe_name);
                    let renamed = dest
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    conflicts.push(ConflictOut {
                        file_name: source_name,
                        resolved: "rename".to_string(),
                        renamed_to: Some(renamed),
                    });
                }
            }
        }
        fs::copy(&handle.path, &dest).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("复制资源文件失败：{e}"))
        })?;
        let dest_name = dest
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| safe_name.clone());
        let rec = self.build_record(
            &instance,
            kind,
            &dest_name,
            "local",
            None,
            None,
            String::new(),
            &dest,
        )?;
        let rec = self.register_physical(rec)?;
        imported.push(rec.resource_id);
        Ok(ImportLocalOut {
            imported_resource_ids: imported,
            conflicts,
        })
    }

    pub fn remove(&self, params: &RemoveResourceParams) -> Result<Value, ApiError> {
        let instance = self.instances.find(&params.instance_id)?;
        let (rec, other_refs) = {
            let data = self
                .registry
                .lock()
                .map_err(|_| ApiError::new(ErrorCode::InvalidArgument, "资源登记状态不可用"))?;
            let rec = data
                .resources
                .iter()
                .find(|r| {
                    r.resource_id == params.resource_id
                        && r.instances.iter().any(|x| x == &instance.instance_id)
                })
                .cloned()
                .ok_or_else(|| {
                    ApiError::new(ErrorCode::ResourceNotFound, "资源不存在或未登记到该实例")
                })?;
            let others = rec
                .instances
                .iter()
                .filter(|x| *x != &instance.instance_id)
                .count();
            (rec, others)
        };
        if !params.delete_file {
            let mut data = self
                .registry
                .lock()
                .map_err(|_| ApiError::new(ErrorCode::InvalidArgument, "资源登记状态不可用"))?;
            if let Some(r) = data
                .resources
                .iter_mut()
                .find(|r| r.resource_id == params.resource_id)
            {
                r.instances.retain(|x| x != &instance.instance_id);
                if r.instances.is_empty() {
                    data.resources.retain(|x| x.resource_id != params.resource_id);
                }
            }
            self.save_registry(&data)?;
            return Ok(json!({ "ok": true }));
        }
        if self.is_busy(&instance.instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "实例正在运行或已有安装任务进行中",
            ));
        }
        if instance.storage_mode == "shared" && other_refs > 0 {
            return Err(ApiError::new(
                ErrorCode::ResourceInUse,
                "该文件仍被其他实例引用，请先让其他实例解除登记",
            ));
        }
        let root = PathBuf::from(&instance.dir_path);
        if !root.is_dir() {
            return Err(ApiError::new(
                ErrorCode::DirNotAuthorized,
                "实例目录不存在或不可读",
            ));
        }
        let path = PathBuf::from(&rec.physical_path);
        if path.exists() {
            let del = if path.is_dir() {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            if let Err(e) = del {
                return Err(ApiError::new(
                    ErrorCode::PermissionDenied,
                    format!("删除资源文件失败：{e}"),
                ));
            }
        }
        let mut data = self
            .registry
            .lock()
            .map_err(|_| ApiError::new(ErrorCode::InvalidArgument, "资源登记状态不可用"))?;
        data.resources.retain(|r| r.resource_id != params.resource_id);
        self.save_registry(&data)?;
        Ok(json!({ "ok": true }))
    }

    // ============================== M10 CurseForge（v11 4.3 免 Key 路径） ==============================

    pub fn curseforge_install_link(
        &self,
        params: &CurseForgeLinkParams,
    ) -> Result<CurseForgeLinkOut, ApiError> {
        let kind = params.kind.trim();
        if !DOWNLOAD_TYPES.contains(&kind) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("type 取值非法：{kind}"),
            ));
        }
        let instance = self.instances.find(&params.instance_id)?;
        self.check_type_for_instance(&instance, kind)?;
        let link = parse_curseforge_url(&params.url)?;
        if !link.kind.is_empty() && link.kind != kind {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "链接分类对应的类型是 {}，与请求的 type={kind} 不一致",
                    link.kind
                ),
            ));
        }
        if self.is_busy(&instance.instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "实例正在运行或已有安装任务进行中",
            ));
        }
        if !self.mark_busy(&instance.instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "实例正在运行或已有安装任务进行中",
            ));
        }
        let service = self.clone();
        let p = params.clone();
        let iid = instance.instance_id.clone();
        let task_id = self.tasks.spawn(false, move |ctl| {
            let res = service.run_curseforge(&p, &instance, &link, &ctl);
            service.unmark_busy(&iid);
            res
        });
        Ok(CurseForgeLinkOut { task_id })
    }

    fn run_curseforge(
        &self,
        params: &CurseForgeLinkParams,
        instance: &InstanceRecord,
        link: &CfLink,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        let kind = params.kind.trim();
        let (download_url, file_name) = if let Some(u) = &link.direct_url {
            let name = link
                .file_name
                .clone()
                .unwrap_or_else(|| format!("curseforge-{}.bin", now_ms()));
            (u.clone(), name)
        } else {
            let file_id = link.file_id.clone().ok_or_else(|| {
                ApiError::new(
                    ErrorCode::InvalidArgument,
                    "CurseForge 链接缺少文件 id（.../files/<id>）",
                )
            })?;
            self.resolve_curseforge_direct(&link.slug, &file_id)?
        };
        let root = PathBuf::from(&instance.dir_path);
        let dir = Self::kind_dir(&root, kind);
        fs::create_dir_all(&dir).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("创建资源目录失败：{e}"))
        })?;
        let safe_name = sanitize_file_name(&file_name);
        let dest = unique_dest(&dir, &safe_name);
        self.logs.write(
            LogType::App,
            &format!("curseforge: 无哈希可校验，按 B 档处理（{}）", safe_name),
        );
        self.engine.download_unverified(&download_url, &dest, None, ctl)?;
        let check = match kind {
            "mod" | "plugin" => archive::check_jar_file(&dest),
            "shader" => {
                if archive::zip_has_shaders_dir(&dest).unwrap_or(false) {
                    Ok(())
                } else {
                    Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        "下载的压缩包不含 shaders/ 目录，不是有效光影包",
                    ))
                }
            }
            "resourcepack" => {
                if archive::zip_has_root_file(&dest, "pack.mcmeta").unwrap_or(false) {
                    Ok(())
                } else {
                    Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        "下载的压缩包缺少 pack.mcmeta，不是有效资源包",
                    ))
                }
            }
            _ => Ok(()),
        };
        if let Err(e) = check {
            let _ = fs::remove_file(&dest);
            return Err(e);
        }
        let dest_name = dest
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| safe_name.clone());
        let rec = self.build_record(
            instance,
            kind,
            &dest_name,
            "curseforge",
            if link.slug.is_empty() {
                None
            } else {
                Some(link.slug.clone())
            },
            link.file_id.clone(),
            String::new(),
            &dest,
        )?;
        let rec = self.register_physical(rec)?;
        Ok(json!({
            "installed": [{
                "projectId": link.slug,
                "versionId": link.file_id,
                "fileName": dest_name,
                "resourceId": rec.resource_id,
                "isRoot": true,
            }],
            "alreadyInstalled": [],
            "missing": [],
            "optional": [],
            "notAutoInstalled": [],
            "satisfied": []
        }))
    }

    fn resolve_curseforge_direct(
        &self,
        slug: &str,
        file_id: &str,
    ) -> Result<(String, String), ApiError> {
        let url = format!(
            "https://www.curseforge.com/api/v1/mods/{slug}/files/{file_id}/download"
        );
        let host = host_of(&url);
        let mut b = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(Duration::from_secs(20))
            .user_agent(MODRINTH_UA);
        if let Some(p) = proxy_for_url(&url) {
            b = b.proxy(p);
        }
        let agent = b.build();
        match agent.get(&url).call() {
            Ok(resp) => {
                let ct = resp.header("Content-Type").unwrap_or("").to_string();
                if ct.to_ascii_lowercase().contains("text/html") {
                    return Err(ApiError::new(
                        ErrorCode::ProviderUnavailable,
                        "CurseForge 返回了网页而不是文件（可能需要登录或浏览器验证）",
                    )
                    .with_detail(format!(
                        "社区 API curseforge（{host}）：返回 HTML，未取得直链"
                    )));
                }
                let final_url = resp.get_url().to_string();
                let cd = resp
                    .header("Content-Disposition")
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let name = parse_content_disposition_filename(&cd)
                    .unwrap_or_else(|| format!("{slug}-{file_id}.jar"));
                Ok((final_url, name))
            }
            Err(ureq::Error::Status(code, _)) => Err(ApiError::new(
                ErrorCode::ProviderUnavailable,
                format!(
                    "CurseForge 直链解析失败（HTTP {code}）。请用浏览器打开项目页下载后，再用『本地导入』；本客户端按 v11 4.3 不内置 API Key"
                ),
            )
            .with_detail(format!("社区 API curseforge（{host}）：HTTP {code}"))),
            Err(ureq::Error::Transport(t)) => Err(ApiError::new(
                ErrorCode::NetworkTimeout,
                "连接 CurseForge 超时或失败",
            )
            .with_detail(format!("社区 API curseforge（{host}）：{}", t.kind()))),
        }
    }
}

#[derive(Debug, Clone)]
struct CfLink {
    slug: String,
    file_id: Option<String>,
    kind: String,
    direct_url: Option<String>,
    file_name: Option<String>,
}

fn parse_content_disposition_filename(cd: &str) -> Option<String> {
    for part in cd.split(';') {
        let p = part.trim();
        if let Some(rest) = p.strip_prefix("filename=") {
            let name = rest.trim().trim_matches('"').trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
        if let Some(rest) = p.strip_prefix("filename*=") {
            // filename*=UTF-8''xxx
            if let Some(idx) = rest.rfind("''") {
                let raw = &rest[idx + 2..];
                let decoded = raw
                    .replace("%20", " ")
                    .replace("%2B", "+")
                    .replace("%28", "(")
                    .replace("%29", ")");
                if !decoded.is_empty() {
                    return Some(decoded);
                }
            }
        }
    }
    None
}

/// 解析 CurseForge 项目文件链接或 forgecdn 直链（不调用需要 Key 的搜索接口）。
fn parse_curseforge_url(raw: &str) -> Result<CfLink, ApiError> {
    let url = raw.trim();
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "CurseForge 链接必须以 http(s):// 开头",
        ));
    }
    let rest = url.splitn(2, "://").nth(1).unwrap_or("");
    let (host_port, path_and_query) = match rest.split_once('/') {
        Some((h, p)) => (h, p),
        None => (rest, ""),
    };
    let host = host_port.split(':').next().unwrap_or("").to_ascii_lowercase();
    let path = path_and_query.split(['?', '#']).next().unwrap_or("");
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if host.ends_with("forgecdn.net") {
        let file_name = segs.last().copied().unwrap_or("").to_string();
        if file_name.is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "forgecdn 直链缺少文件名",
            ));
        }
        return Ok(CfLink {
            slug: String::new(),
            file_id: None,
            kind: String::new(),
            direct_url: Some(url.to_string()),
            file_name: Some(file_name),
        });
    }
    if host == "www.curseforge.com" || host == "curseforge.com" || host == "legacy.curseforge.com" {
        let pos = segs
            .iter()
            .position(|s| *s == "minecraft")
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::InvalidArgument,
                    "无法识别的 CurseForge 链接（缺少 /minecraft/ 路径）",
                )
            })?;
        let category = segs.get(pos + 1).copied().unwrap_or("");
        let slug = segs.get(pos + 2).copied().unwrap_or("");
        let kind = match category {
            "mc-mods" => "mod",
            "texture-packs" => "resourcepack",
            "shaders" => "shader",
            "bukkit-plugins" => "plugin",
            "modpacks" => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    "CurseForge 整合包不在本阶段范围（MRPACK 尚未接入）",
                ));
            }
            _ => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("无法识别的 CurseForge 链接分类：{category}"),
                ));
            }
        };
        if slug.is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "CurseForge 链接缺少项目 slug",
            ));
        }
        let file_id = segs
            .iter()
            .position(|s| *s == "files")
            .and_then(|i| segs.get(i + 1))
            .and_then(|s| s.parse::<u64>().ok())
            .map(|n| n.to_string());
        if file_id.is_none() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "CurseForge 链接需要包含文件 id（.../files/<id>）",
            ));
        }
        return Ok(CfLink {
            slug: slug.to_string(),
            file_id,
            kind: kind.to_string(),
            direct_url: None,
            file_name: None,
        });
    }
    Err(ApiError::new(
        ErrorCode::InvalidArgument,
        "只支持 curseforge.com 的项目文件链接或 forgecdn.net 直链",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorize::{DirAuthorizer, DirMode, DirPurpose};
    use crate::downloader::{DownloadSource, Sha1Compat, SourceKind};
    use crate::instance::{CreateParams, InstanceManager};
    use crate::install::VersionInstaller;
    use crate::java::JavaService;
    use crate::launch::Launcher;
    use crate::logs::Logs;
    use crate::task::{TaskEvent, TaskManager};
    use crate::testutil::TestDir;
    use crate::versions::VersionListService;
    use serde_json::json;
    use sha2::{Digest, Sha512};
    use std::io::{Cursor, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    const CONCURRENCY: usize = 4;

    // ---------- 假 HTTP 服务 ----------

    #[derive(Clone)]
    struct Resp {
        status: u16,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
    }

    type RespMap = Arc<Mutex<HashMap<String, Resp>>>;
    type HitList = Arc<Mutex<Vec<String>>>;

    struct FakeServer {
        base: String,
        resps: RespMap,
        hits: HitList,
    }

    impl FakeServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let resps: RespMap = Arc::new(Mutex::new(HashMap::new()));
            let hits: HitList = Arc::new(Mutex::new(Vec::new()));
            let resps2 = resps.clone();
            let hits2 = hits.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { break };
                    let resps = resps2.clone();
                    let hits = hits2.clone();
                    std::thread::spawn(move || {
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 1024];
                        loop {
                            let Ok(n) = stream.read(&mut tmp) else { return };
                            if n == 0 {
                                return;
                            }
                            buf.extend_from_slice(&tmp[..n]);
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        let req = String::from_utf8_lossy(&buf);
                        let line = req.lines().next().unwrap_or("");
                        let raw_path = line.split_whitespace().nth(1).unwrap_or("/");
                        let path = raw_path.split('?').next().unwrap_or("/");
                        hits.lock().unwrap().push(path.to_string());
                        let resp = resps
                            .lock()
                            .unwrap()
                            .get(path.trim_start_matches('/'))
                            .cloned()
                            .unwrap_or(Resp {
                                status: 404,
                                body: b"not found".to_vec(),
                                headers: Vec::new(),
                            });
                        let mut head = format!(
                            "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                            resp.status,
                            resp.body.len()
                        );
                        for (k, v) in &resp.headers {
                            head.push_str(&format!("{k}: {v}\r\n"));
                        }
                        head.push_str("\r\n");
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(&resp.body);
                    });
                }
            });
            Self {
                base: format!("http://{addr}"),
                resps,
                hits,
            }
        }
        fn put(&self, path: &str, body: &[u8]) {
            self.resps.lock().unwrap().insert(
                path.trim_start_matches('/').to_string(),
                Resp {
                    status: 200,
                    body: body.to_vec(),
                    headers: Vec::new(),
                },
            );
        }
        fn put_json(&self, path: &str, v: &Value) {
            self.put(path, &serde_json::to_vec(v).unwrap());
        }
        fn put_status(&self, path: &str, status: u16, body: &[u8], headers: &[(&str, &str)]) {
            self.resps.lock().unwrap().insert(
                path.trim_start_matches('/').to_string(),
                Resp {
                    status,
                    body: body.to_vec(),
                    headers: headers
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                },
            );
        }
        fn hits(&self) -> Vec<String> {
            self.hits.lock().unwrap().clone()
        }
    }

    // ---------- 数据构造 ----------

    fn sha1_hex(data: &[u8]) -> String {
        let mut h = Sha1Compat::new();
        h.update(data);
        h.hex()
    }

    fn sha512_hex(data: &[u8]) -> String {
        let mut h = Sha512::new();
        h.update(data);
        h.finalize().iter().map(|b| format!("{:02x}", b)).collect()
    }

    fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cur = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut cur);
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in entries {
                w.start_file(*name, opts).unwrap();
                w.write_all(data).unwrap();
            }
            w.finish().unwrap();
        }
        cur.into_inner()
    }

    fn jar_bytes() -> Vec<u8> {
        zip_bytes(&[("fabric.mod.json", b"{}")])
    }

    fn level_dat_gz(level_name: &str) -> Vec<u8> {
        let mut b = Vec::new();
        b.push(10);
        b.extend_from_slice(&0u16.to_be_bytes());
        b.push(10);
        b.extend_from_slice(&4u16.to_be_bytes());
        b.extend_from_slice(b"Data");
        b.push(8);
        b.extend_from_slice(&9u16.to_be_bytes());
        b.extend_from_slice(b"LevelName");
        let ln = level_name.as_bytes();
        b.extend_from_slice(&(ln.len() as u16).to_be_bytes());
        b.extend_from_slice(ln);
        b.push(0);
        b.push(0);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&b).unwrap();
        gz.finish().unwrap()
    }

    fn mr_project(id: &str, title: &str, license: &str) -> Value {
        json!({
            "id": id,
            "title": title,
            "slug": id,
            "license": { "id": license, "name": license }
        })
    }

    fn mr_version(
        project_id: &str,
        id: &str,
        file_name: &str,
        url: &str,
        data: &[u8],
        deps: Vec<Value>,
        mc: &str,
        loader: &str,
        version_type: &str,
        date: &str,
    ) -> Value {
        json!({
            "id": id,
            "project_id": project_id,
            "name": id,
            "version_number": id,
            "version_type": version_type,
            "game_versions": [mc],
            "loaders": [loader],
            "dependencies": deps,
            "files": [{
                "filename": file_name,
                "url": url,
                "hashes": { "sha1": sha1_hex(data), "sha512": sha512_hex(data) },
                "primary": true,
                "size": data.len(),
            }],
            "date_published": date
        })
    }

    // ---------- 测试 harness ----------

    struct H {
        _cfg: TestDir,
        _cache: TestDir,
        _data: TestDir,
        _log: TestDir,
        root: TestDir,
        instances: Arc<InstanceManager>,
        resource: ResourceService,
        file_auth: Arc<FileAuthorizer>,
        rx: mpsc::Receiver<TaskEvent>,
        instance_id: String,
    }

    fn make_instance(h_instances: &Arc<InstanceManager>, root: &Path, name: &str) -> String {
        let authorizer = DirAuthorizer::new();
        let dir_id = authorizer
            .pick(DirPurpose::GameRoot, DirMode::ReadWrite, root.to_path_buf())
            .unwrap()
            .dir_id;
        h_instances
            .create(
                &authorizer,
                &CreateParams {
                    instance_type: "client".into(),
                    name: name.into(),
                    dir_id,
                    storage_mode: "shared".into(),
                    version_id: Some("1.21.4".into()),
                    loader_type: Some("fabric".into()),
                    loader_version: Some("0.16.0".into()),
                },
            )
            .unwrap()
    }

    fn harness(server: &FakeServer) -> H {
        let cfg = TestDir::new("res-cfg");
        let cache = TestDir::new("res-cache");
        let data = TestDir::new("res-data");
        let log = TestDir::new("res-log");
        let root = TestDir::new("res-root");
        let vdir = root.path().join("versions").join("1.21.4");
        fs::create_dir_all(&vdir).unwrap();
        fs::write(
            vdir.join("1.21.4.json"),
            br#"{"id":"1.21.4","type":"release","mainClass":"net.minecraft.client.Main"}"#,
        )
        .unwrap();
        let logs = Arc::new(Logs::init(log.path().to_path_buf()).unwrap());
        let versions = Arc::new(VersionListService::new(
            cache.path().to_path_buf(),
            format!("{}/manifest.json", server.base),
        ));
        let engine = DownloadEngine::new(
            vec![DownloadSource {
                id: "modrinth".into(),
                kind: SourceKind::Community,
                base_url: server.base.clone(),
                replaces: vec![server.base.clone()],
            }],
            CONCURRENCY,
            vec!["127.0.0.1".to_string()],
        );
        let installer = VersionInstaller::new(engine.clone(), versions.clone(), logs.clone());
        let java = Arc::new(
            JavaService::new(
                cfg.path().to_path_buf(),
                cache.path().to_path_buf(),
                data.path().to_path_buf(),
                "http://127.0.0.1:1".to_string(),
            )
            .unwrap(),
        );
        let launcher = Launcher::new(java, logs.clone(), installer.clone());
        let tasks = TaskManager::new();
        let (tx, rx) = mpsc::channel();
        tasks.set_emitter(move |e| {
            let _ = tx.send(e.clone());
        });
        let instances = Arc::new(InstanceManager::load(cfg.path().to_path_buf()).unwrap());
        let instance_id = make_instance(&instances, &root.path(), "t");
        let file_auth = Arc::new(FileAuthorizer::new());
        let resource = ResourceService::new(
            engine,
            instances.clone(),
            installer,
            launcher,
            logs,
            tasks,
            file_auth.clone(),
            cfg.path().to_path_buf(),
        )
        .with_apis(&server.base, &server.base);
        H {
            _cfg: cfg,
            _cache: cache,
            _data: data,
            _log: log,
            root,
            instances,
            resource,
            file_auth,
            rx,
            instance_id,
        }
    }

    fn wait_task(rx: &mpsc::Receiver<TaskEvent>, task_id: &str) -> Result<Value, (String, String)> {
        wait_task_for(rx, task_id, 15)
    }

    fn wait_task_for(
        rx: &mpsc::Receiver<TaskEvent>,
        task_id: &str,
        secs: u64,
    ) -> Result<Value, (String, String)> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(TaskEvent::Done(d)) if d.task_id == task_id => return Ok(d.result),
                Ok(TaskEvent::Error(e)) if e.task_id == task_id => {
                    return Err((e.code, e.message))
                }
                Ok(_) => {}
                Err(_) => {
                    if Instant::now() >= deadline {
                        panic!("等待任务 {task_id} 超时");
                    }
                }
            }
        }
    }

    fn pick_file(h: &H, path: &Path) -> String {
        h.file_auth
            .pick(FilePurpose::ImportResource, path.to_path_buf())
            .unwrap()
            .id
    }

    // ---------- A 组 fixture ----------

    #[test]
    fn search_fixture_and_validation() {
        let server = FakeServer::start();
        let fixture = include_bytes!("../tests/fixtures/modrinth_search_sodium.json");
        server.put("/search", fixture);
        let h = harness(&server);

        let out = h
            .resource
            .search(&SearchParams {
                keyword: "sodium".into(),
                kind: None,
                version: None,
                loader: None,
                provider: None,
                cursor: None,
                page_size: None,
            })
            .unwrap();
        assert_eq!(out.items.len(), 3);
        assert_eq!(out.items[0].project_id, "AANobbMI");
        assert_eq!(out.items[0].title, "Sodium");
        assert_eq!(out.items[0].provider, "modrinth");
        assert!(out.items[0].downloads > 0);
        assert_eq!(out.next_cursor, "20"); // total_hits=390，offset+limit=20
        assert_eq!(server.hits(), vec!["/search"]);

        // 全角空格：trim 后为空，不发请求
        let empty = h
            .resource
            .search(&SearchParams {
                keyword: "\u{3000} \t ".into(),
                kind: None,
                version: None,
                loader: None,
                provider: None,
                cursor: None,
                page_size: None,
            })
            .unwrap();
        assert!(empty.items.is_empty());
        assert_eq!(server.hits().len(), 1);

        // 超过 64 字符
        let long = "a".repeat(65);
        assert_eq!(
            h.resource
                .search(&SearchParams {
                    keyword: long,
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // 非法 type
        assert_eq!(
            h.resource
                .search(&SearchParams {
                    keyword: "x".into(),
                    kind: Some("bad".into()),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // type=shader 不能传加载器枚举
        assert_eq!(
            h.resource
                .search(&SearchParams {
                    keyword: "x".into(),
                    kind: Some("shader".into()),
                    loader: Some("fabric".into()),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // hangar 只支持 plugin
        assert_eq!(
            h.resource
                .search(&SearchParams {
                    keyword: "x".into(),
                    kind: Some("mod".into()),
                    provider: Some("hangar".into()),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // 429 → RATE_LIMITED
        server.put_status(
            "/search",
            429,
            b"slow down",
            &[("Retry-After", "5")],
        );
        assert_eq!(
            h.resource
                .search(&SearchParams {
                    keyword: "rate".into(),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            ErrorCode::RateLimited
        );
    }

    #[test]
    fn versions_fixture_sorted_desc() {
        let server = FakeServer::start();
        let fixture = include_bytes!("../tests/fixtures/modrinth_versions_krypton.json");
        server.put("/project/krypton/version", fixture);
        let h = harness(&server);
        let out = h
            .resource
            .get_versions(&GetVersionsParams {
                project_id: "krypton".into(),
                provider: None,
            })
            .unwrap();
        assert_eq!(out.versions.len(), 24);
        assert_eq!(out.versions[0].version_id, "2nI9XGAq");
        assert_eq!(out.versions[0].file_name, "krypton-0.3.3.jar");
        assert!(out.versions[0].hashes.sha1.is_some());
        assert!(out.versions[0].hashes.sha512.is_some());
        assert!(out.versions[0].game_versions.contains(&"26.4".to_string()));
        // Hangar projectId 必须是 owner/slug
        assert_eq!(
            h.resource
                .get_versions(&GetVersionsParams {
                    project_id: "bad".into(),
                    provider: Some("hangar".into()),
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }

    // ---------- M9 依赖解析 ----------

    #[test]
    fn download_dependency_chain_two_layers_and_optional() {
        let server = FakeServer::start();
        let h = harness(&server);
        let base = server.base.clone();
        let root_jar = jar_bytes();
        let a_jar = jar_bytes();
        let b_jar = jar_bytes();
        server.put("/files/root.jar", &root_jar);
        server.put("/files/depA.jar", &a_jar);
        server.put("/files/depB.jar", &b_jar);
        // 重复 required 依赖（depA 出现两次）应去重
        server.put_json(
            "/version/r1",
            &mr_version(
                "root",
                "r1",
                "root.jar",
                &format!("{base}/files/root.jar"),
                &root_jar,
                vec![
                    json!({"project_id":"depA","version_id":null,"dependency_type":"required"}),
                    json!({"project_id":"depA","version_id":null,"dependency_type":"required"}),
                    json!({"project_id":"optX","version_id":null,"dependency_type":"optional"}),
                ],
                "1.21.4",
                "fabric",
                "release",
                "2026-01-03T00:00:00Z",
            ),
        );
        server.put_json("/project/root", &mr_project("root", "Root Mod", "MIT"));
        server.put_json("/project/depA", &mr_project("depA", "Dep A", "MIT"));
        server.put_json("/project/depB", &mr_project("depB", "Dep B", "MIT"));
        server.put_json("/project/depC", &mr_project("depC", "Dep C", "MIT"));
        server.put_json("/project/optX", &mr_project("optX", "Optional X", "MIT"));
        // depA 有三个候选版本：不兼容 MC、beta、release；应选 release 最新
        server.put_json(
            "/project/depA/version",
            &json!([
                mr_version(
                    "depA",
                    "a_bad",
                    "depA-bad.jar",
                    &format!("{base}/files/depA.jar"),
                    &a_jar,
                    vec![],
                    "1.20.1",
                    "fabric",
                    "release",
                    "2026-01-01T00:00:00Z",
                ),
                mr_version(
                    "depA",
                    "a_old",
                    "depA-old.jar",
                    &format!("{base}/files/depA.jar"),
                    &a_jar,
                    vec![],
                    "1.21.4",
                    "fabric",
                    "beta",
                    "2026-01-02T00:00:00Z",
                ),
                mr_version(
                    "depA",
                    "a_new",
                    "depA.jar",
                    &format!("{base}/files/depA.jar"),
                    &a_jar,
                    vec![json!({"project_id":"depB","version_id":"b1","dependency_type":"required"})],
                    "1.21.4",
                    "fabric",
                    "release",
                    "2026-01-04T00:00:00Z",
                ),
            ]),
        );
        // depB 再依赖 depC（第三层 → 只列出不自动装）
        server.put_json(
            "/version/b1",
            &mr_version(
                "depB",
                "b1",
                "depB.jar",
                &format!("{base}/files/depB.jar"),
                &b_jar,
                vec![json!({"project_id":"depC","version_id":null,"dependency_type":"required"})],
                "1.21.4",
                "fabric",
                "release",
                "2026-01-02T00:00:00Z",
            ),
        );

        let out = h
            .resource
            .download(&DownloadParams {
                project_id: "root".into(),
                version_id: "r1".into(),
                provider: None,
                instance_id: h.instance_id.clone(),
                kind: "mod".into(),
            })
            .unwrap();
        let res = wait_task(&h.rx, &out.task_id).unwrap_or_else(|(c, m)| panic!("{c}: {m}"));
        let installed = res["installed"].as_array().unwrap();
        assert_eq!(installed.len(), 3, "root + depA + depB");
        let pids: Vec<&str> = installed
            .iter()
            .map(|x| x["projectId"].as_str().unwrap())
            .collect();
        assert!(pids.contains(&"root"));
        assert!(pids.contains(&"depA"));
        assert!(pids.contains(&"depB"));
        assert_eq!(res["optional"].as_array().unwrap().len(), 1);
        assert_eq!(res["optional"][0]["projectId"], "optX");
        assert_eq!(res["notAutoInstalled"].as_array().unwrap().len(), 1);
        assert_eq!(res["notAutoInstalled"][0]["projectId"], "depC");
        // depC 的文件与版本接口都不应被请求
        let hits = server.hits();
        assert!(!hits.iter().any(|p| p.contains("depC/version") || p.contains("/files/depC")));
        // 落盘到 mods/ 且 3 个 jar
        let mods: Vec<_> = fs::read_dir(h.root.path().join("mods"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(mods.len(), 3);
        // 列表 3 项
        let list = h
            .resource
            .list(&ListResourcesParams {
                instance_id: h.instance_id.clone(),
                kind: None,
            })
            .unwrap();
        assert_eq!(list.total, 3);
        assert!(list.items.iter().all(|i| i.source_provider == "modrinth"));
        // 重复安装同一版本 → alreadyInstalled，不再下载
        let out2 = h
            .resource
            .download(&DownloadParams {
                project_id: "root".into(),
                version_id: "r1".into(),
                provider: None,
                instance_id: h.instance_id.clone(),
                kind: "mod".into(),
            })
            .unwrap();
        let res2 = wait_task(&h.rx, &out2.task_id).unwrap_or_else(|(c, m)| panic!("{c}: {m}"));
        assert_eq!(res2["installed"].as_array().unwrap().len(), 0);
        assert_eq!(res2["alreadyInstalled"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn download_rejects_incompatible_dependency_with_names() {
        let server = FakeServer::start();
        let h = harness(&server);
        let base = server.base.clone();
        let root_jar = jar_bytes();
        server.put("/files/root2.jar", &root_jar);
        server.put_json(
            "/version/r2",
            &mr_version(
                "root2",
                "r2",
                "root2.jar",
                &format!("{base}/files/root2.jar"),
                &root_jar,
                vec![json!({"project_id":"depX","version_id":"x1","dependency_type":"required"})],
                "1.21.4",
                "fabric",
                "release",
                "2026-01-03T00:00:00Z",
            ),
        );
        server.put_json("/project/root2", &mr_project("root2", "Root2", "MIT"));
        server.put_json("/project/depX", &mr_project("depX", "DepX", "MIT"));
        server.put_json(
            "/version/x1",
            &mr_version(
                "depX",
                "x1",
                "depX.jar",
                &format!("{base}/files/depX.jar"),
                &jar_bytes(),
                vec![],
                "1.20.1",
                "fabric",
                "release",
                "2026-01-01T00:00:00Z",
            ),
        );
        let out = h
            .resource
            .download(&DownloadParams {
                project_id: "root2".into(),
                version_id: "r2".into(),
                provider: None,
                instance_id: h.instance_id.clone(),
                kind: "mod".into(),
            })
            .unwrap();
        let (code, msg) = wait_task(&h.rx, &out.task_id).unwrap_err();
        assert_eq!(code, "INVALID_ARGUMENT");
        assert!(msg.contains("DepX"), "错误信息要点名依赖：{msg}");
        assert!(msg.contains("1.21.4"), "错误信息要说清版本原因：{msg}");
        assert!(!server.hits().iter().any(|p| p == "/files/root2.jar"));

        // incompatible 类型：直接拒绝并点名冲突项目
        server.put_json(
            "/version/r3",
            &mr_version(
                "root3",
                "r3",
                "root3.jar",
                &format!("{base}/files/root3.jar"),
                &root_jar,
                vec![json!({"project_id":"badmod","version_id":null,"dependency_type":"incompatible"})],
                "1.21.4",
                "fabric",
                "release",
                "2026-01-03T00:00:00Z",
            ),
        );
        server.put_json("/project/root3", &mr_project("root3", "Root3", "MIT"));
        server.put_json("/project/badmod", &mr_project("badmod", "BadMod", "MIT"));
        let out3 = h
            .resource
            .download(&DownloadParams {
                project_id: "root3".into(),
                version_id: "r3".into(),
                provider: None,
                instance_id: h.instance_id.clone(),
                kind: "mod".into(),
            })
            .unwrap();
        let (code3, msg3) = wait_task(&h.rx, &out3.task_id).unwrap_err();
        assert_eq!(code3, "INVALID_ARGUMENT");
        assert!(msg3.contains("BadMod"), "{msg3}");
    }

    #[test]
    fn download_resourcepack_and_shader_to_correct_dirs() {
        let server = FakeServer::start();
        let h = harness(&server);
        let base = server.base.clone();
        let rp_zip = zip_bytes(&[("pack.mcmeta", b"{\"pack\":{\"pack_format\":15}}")]);
        let sh_zip = zip_bytes(&[("shaders/basic.fsh", b"// shader")]);
        server.put("/files/pack.zip", &rp_zip);
        server.put("/files/shader.zip", &sh_zip);
        server.put_json(
            "/version/rp1",
            &mr_version(
                "rp",
                "rp1",
                "pack.zip",
                &format!("{base}/files/pack.zip"),
                &rp_zip,
                vec![],
                "1.21.4",
                "minecraft",
                "release",
                "2026-01-01T00:00:00Z",
            ),
        );
        server.put_json("/project/rp", &mr_project("rp", "Pack", "CC-BY-4.0"));
        server.put_json(
            "/version/sh1",
            &mr_version(
                "sh",
                "sh1",
                "shader.zip",
                &format!("{base}/files/shader.zip"),
                &sh_zip,
                vec![],
                "1.21.4",
                "iris",
                "release",
                "2026-01-01T00:00:00Z",
            ),
        );
        server.put_json("/project/sh", &mr_project("sh", "Shader", "MIT"));

        let out = h
            .resource
            .download(&DownloadParams {
                project_id: "rp".into(),
                version_id: "rp1".into(),
                provider: None,
                instance_id: h.instance_id.clone(),
                kind: "resourcepack".into(),
            })
            .unwrap();
        wait_task(&h.rx, &out.task_id).unwrap_or_else(|(c, m)| panic!("{c}: {m}"));
        assert!(h.root.path().join("resourcepacks").join("pack.zip").is_file());

        let out = h
            .resource
            .download(&DownloadParams {
                project_id: "sh".into(),
                version_id: "sh1".into(),
                provider: None,
                instance_id: h.instance_id.clone(),
                kind: "shader".into(),
            })
            .unwrap();
        wait_task(&h.rx, &out.task_id).unwrap_or_else(|(c, m)| panic!("{c}: {m}"));
        assert!(h.root.path().join("shaderpacks").join("shader.zip").is_file());
        let list = h
            .resource
            .list(&ListResourcesParams {
                instance_id: h.instance_id.clone(),
                kind: None,
            })
            .unwrap();
        assert_eq!(list.total, 2);
    }

    // ---------- M11 导入 / 冲突 / 安全 ----------

    #[test]
    fn import_local_all_types_conflicts_and_remove() {
        let server = FakeServer::start();
        let h = harness(&server);
        let imp = h.root.path().join("imports");
        fs::create_dir_all(&imp).unwrap();

        let mod_path = imp.join("my-mod.jar");
        fs::write(&mod_path, jar_bytes()).unwrap();
        let mod_fid = pick_file(&h, &mod_path);

        // 第一次导入 mod → 进 mods/
        let r1 = h
            .resource
            .import_local(&ImportLocalParams {
                file_id: mod_fid.clone(),
                instance_id: h.instance_id.clone(),
                kind: "mod".into(),
                conflict_strategy: None,
            })
            .unwrap();
        assert_eq!(r1.imported_resource_ids.len(), 1);
        assert!(h.root.path().join("mods").join("my-mod.jar").is_file());

        // 第二次 rename → 改名
        let r2 = h
            .resource
            .import_local(&ImportLocalParams {
                file_id: mod_fid.clone(),
                instance_id: h.instance_id.clone(),
                kind: "mod".into(),
                conflict_strategy: Some("rename".into()),
            })
            .unwrap();
        assert_eq!(r2.conflicts.len(), 1);
        assert_eq!(r2.conflicts[0].resolved, "rename");
        assert_eq!(r2.conflicts[0].renamed_to.as_deref(), Some("my-mod_1.jar"));

        // 第三次 skip → 不导入
        let r3 = h
            .resource
            .import_local(&ImportLocalParams {
                file_id: mod_fid.clone(),
                instance_id: h.instance_id.clone(),
                kind: "mod".into(),
                conflict_strategy: Some("skip".into()),
            })
            .unwrap();
        assert!(r3.imported_resource_ids.is_empty());
        assert_eq!(r3.conflicts[0].resolved, "skip");

        // 资源包 / 光影 / 存档
        let rp = imp.join("pack.zip");
        fs::write(&rp, zip_bytes(&[("pack.mcmeta", b"{\"pack\":{\"pack_format\":15}}")])).unwrap();
        let rp_fid = pick_file(&h, &rp);
        let r = h
            .resource
            .import_local(&ImportLocalParams {
                file_id: rp_fid,
                instance_id: h.instance_id.clone(),
                kind: "resourcepack".into(),
                conflict_strategy: None,
            })
            .unwrap();
        assert_eq!(r.imported_resource_ids.len(), 1);
        assert!(h.root.path().join("resourcepacks").join("pack.zip").is_file());

        let sh = imp.join("shader.zip");
        fs::write(&sh, zip_bytes(&[("shaders/basic.fsh", b"// shader")])).unwrap();
        let sh_fid = pick_file(&h, &sh);
        let r = h
            .resource
            .import_local(&ImportLocalParams {
                file_id: sh_fid,
                instance_id: h.instance_id.clone(),
                kind: "shader".into(),
                conflict_strategy: None,
            })
            .unwrap();
        assert_eq!(r.imported_resource_ids.len(), 1);
        assert!(h.root.path().join("shaderpacks").join("shader.zip").is_file());

        let sv = imp.join("world.zip");
        fs::write(
            &sv,
            zip_bytes(&[
                ("world/level.dat", &level_dat_gz("MyWorld")),
                ("world/region/r.0.0.mca", b"region"),
            ]),
        )
        .unwrap();
        let sv_fid = pick_file(&h, &sv);
        let r = h
            .resource
            .import_local(&ImportLocalParams {
                file_id: sv_fid.clone(),
                instance_id: h.instance_id.clone(),
                kind: "save".into(),
                conflict_strategy: None,
            })
            .unwrap();
        assert_eq!(r.imported_resource_ids.len(), 1);
        assert!(h
            .root
            .path()
            .join("saves")
            .join("MyWorld")
            .join("level.dat")
            .is_file());
        // 存档重名 skip / rename
        let skip = h
            .resource
            .import_local(&ImportLocalParams {
                file_id: sv_fid.clone(),
                instance_id: h.instance_id.clone(),
                kind: "save".into(),
                conflict_strategy: Some("skip".into()),
            })
            .unwrap();
        assert!(skip.imported_resource_ids.is_empty());
        assert_eq!(skip.conflicts[0].resolved, "skip");
        let ren = h
            .resource
            .import_local(&ImportLocalParams {
                file_id: sv_fid,
                instance_id: h.instance_id.clone(),
                kind: "save".into(),
                conflict_strategy: Some("rename".into()),
            })
            .unwrap();
        assert_eq!(ren.conflicts[0].renamed_to.as_deref(), Some("MyWorld_1"));
        assert!(h.root.path().join("saves").join("MyWorld_1").join("level.dat").is_file());

        // 列表：mod 2 + resourcepack 1 + shader 1 + save 2 = 6
        let list = h
            .resource
            .list(&ListResourcesParams {
                instance_id: h.instance_id.clone(),
                kind: None,
            })
            .unwrap();
        assert_eq!(list.total, 6);
        let mod_items: Vec<_> = list.items.iter().filter(|i| i.kind == "mod").collect();
        assert_eq!(mod_items.len(), 2);

        // 取消登记保留文件
        let rid = mod_items[0].resource_id.clone();
        h.resource
            .remove(&RemoveResourceParams {
                instance_id: h.instance_id.clone(),
                resource_id: rid,
                delete_file: false,
            })
            .unwrap();
        let list2 = h
            .resource
            .list(&ListResourcesParams {
                instance_id: h.instance_id.clone(),
                kind: None,
            })
            .unwrap();
        assert_eq!(list2.total, 5);
        assert!(h.root.path().join("mods").join("my-mod.jar").is_file());

        // 删除文件
        let rid2 = mod_items[1].resource_id.clone();
        h.resource
            .remove(&RemoveResourceParams {
                instance_id: h.instance_id.clone(),
                resource_id: rid2,
                delete_file: true,
            })
            .unwrap();
        let list3 = h
            .resource
            .list(&ListResourcesParams {
                instance_id: h.instance_id.clone(),
                kind: None,
            })
            .unwrap();
        assert_eq!(list3.total, 4);
    }

    #[test]
    fn import_rejects_malicious_archives_and_fake_jar() {
        let server = FakeServer::start();
        let h = harness(&server);
        let imp = h.root.path().join("imports");
        fs::create_dir_all(&imp).unwrap();

        // 路径穿越
        let evil = imp.join("evil.zip");
        fs::write(&evil, zip_bytes(&[("../evil.txt", b"x")])).unwrap();
        let fid = pick_file(&h, &evil);
        let e = h
            .resource
            .import_local(&ImportLocalParams {
                file_id: fid,
                instance_id: h.instance_id.clone(),
                kind: "shader".into(),
                conflict_strategy: None,
            })
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert!(!h.root.path().join("evil.txt").exists());
        assert!(!h.root.path().join("shaderpacks").join("evil.zip").exists());

        // 绝对路径
        let abs = imp.join("abs.zip");
        fs::write(&abs, zip_bytes(&[("/abs.txt", b"x")])).unwrap();
        let fid = pick_file(&h, &abs);
        assert_eq!(
            h.resource
                .import_local(&ImportLocalParams {
                    file_id: fid,
                    instance_id: h.instance_id.clone(),
                    kind: "shader".into(),
                    conflict_strategy: None,
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );

        // txt 改名 jar
        let fake = imp.join("fake.jar");
        fs::write(&fake, b"this is plain text").unwrap();
        let fid = pick_file(&h, &fake);
        assert_eq!(
            h.resource
                .import_local(&ImportLocalParams {
                    file_id: fid,
                    instance_id: h.instance_id.clone(),
                    kind: "mod".into(),
                    conflict_strategy: None,
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );

        // 光影缺 shaders/
        let no_shader = imp.join("no_shader.zip");
        fs::write(&no_shader, zip_bytes(&[("readme.txt", b"x")])).unwrap();
        let fid = pick_file(&h, &no_shader);
        assert_eq!(
            h.resource
                .import_local(&ImportLocalParams {
                    file_id: fid,
                    instance_id: h.instance_id.clone(),
                    kind: "shader".into(),
                    conflict_strategy: None,
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );

        // 资源包缺 pack.mcmeta
        let no_meta = imp.join("no_meta.zip");
        fs::write(&no_meta, zip_bytes(&[("assets/a.txt", b"x")])).unwrap();
        let fid = pick_file(&h, &no_meta);
        assert_eq!(
            h.resource
                .import_local(&ImportLocalParams {
                    file_id: fid,
                    instance_id: h.instance_id.clone(),
                    kind: "resourcepack".into(),
                    conflict_strategy: None,
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );

        // 存档多 level.dat
        let multi = imp.join("multi.zip");
        let ld = level_dat_gz("A");
        fs::write(
            &multi,
            zip_bytes(&[("a/level.dat", &ld), ("b/level.dat", &ld)]),
        )
        .unwrap();
        let fid = pick_file(&h, &multi);
        assert_eq!(
            h.resource
                .import_local(&ImportLocalParams {
                    file_id: fid,
                    instance_id: h.instance_id.clone(),
                    kind: "save".into(),
                    conflict_strategy: None,
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );

        // 符号链接 zip
        let symlink = imp.join("symlink.zip");
        {
            let f = fs::File::create(&symlink).unwrap();
            let mut w = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o120777);
            w.add_symlink("link", "target", opts).unwrap();
            w.finish().unwrap();
        }
        let fid = pick_file(&h, &symlink);
        assert_eq!(
            h.resource
                .import_local(&ImportLocalParams {
                    file_id: fid,
                    instance_id: h.instance_id.clone(),
                    kind: "shader".into(),
                    conflict_strategy: None,
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }

    // ---------- 扫描 / 共享 / 删除保护 ----------

    #[test]
    fn scan_dedup_shared_registry_and_in_use() {
        let server = FakeServer::start();
        let h = harness(&server);
        // 先建第二个共享实例，确保扫描登记对两个实例可见
        let second = make_instance(&h.instances, &h.root.path(), "t2");
        fs::create_dir_all(h.root.path().join("mods")).unwrap();
        fs::write(h.root.path().join("mods").join("a.jar"), jar_bytes()).unwrap();
        fs::write(h.root.path().join("mods").join("readme.txt"), b"hi").unwrap();

        let scan = h
            .resource
            .scan(&ScanParams {
                instance_id: h.instance_id.clone(),
            })
            .unwrap();
        assert_eq!(scan.registered.len(), 1);
        assert_eq!(scan.skipped.len(), 1);
        assert_eq!(scan.skipped[0].reason, "unsupported");
        assert!(!scan.partial);

        // 再扫描 → duplicate
        let scan2 = h
            .resource
            .scan(&ScanParams {
                instance_id: h.instance_id.clone(),
            })
            .unwrap();
        assert_eq!(scan2.registered.len(), 0);
        assert!(scan2.skipped.iter().any(|s| s.reason == "duplicate"));

        let list1 = h
            .resource
            .list(&ListResourcesParams {
                instance_id: h.instance_id.clone(),
                kind: None,
            })
            .unwrap();
        let list2 = h
            .resource
            .list(&ListResourcesParams {
                instance_id: second.clone(),
                kind: None,
            })
            .unwrap();
        assert_eq!(list1.total, 1);
        assert_eq!(list2.total, 1);
        assert_eq!(list1.items[0].resource_id, list2.items[0].resource_id);
        let rid = list1.items[0].resource_id.clone();

        // 共享模式下另一实例仍引用 → RESOURCE_IN_USE
        let e = h
            .resource
            .remove(&RemoveResourceParams {
                instance_id: h.instance_id.clone(),
                resource_id: rid.clone(),
                delete_file: true,
            })
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::ResourceInUse);

        // 取消本实例登记（保留文件）
        h.resource
            .remove(&RemoveResourceParams {
                instance_id: h.instance_id.clone(),
                resource_id: rid.clone(),
                delete_file: false,
            })
            .unwrap();
        assert!(h.root.path().join("mods").join("a.jar").is_file());
        let list1b = h
            .resource
            .list(&ListResourcesParams {
                instance_id: h.instance_id.clone(),
                kind: None,
            })
            .unwrap();
        assert_eq!(list1b.total, 0);
        let list2b = h
            .resource
            .list(&ListResourcesParams {
                instance_id: second.clone(),
                kind: None,
            })
            .unwrap();
        assert_eq!(list2b.total, 1);

        // 只剩 second 引用 → 可删除文件
        h.resource
            .remove(&RemoveResourceParams {
                instance_id: second,
                resource_id: rid,
                delete_file: true,
            })
            .unwrap();
        assert!(!h.root.path().join("mods").join("a.jar").exists());
    }

    // ---------- CurseForge 链接解析（v11 4.3 免 Key） ----------

    #[test]
    fn curseforge_link_parsing_and_missing_file_id() {
        let cf = parse_curseforge_url(
            "https://www.curseforge.com/minecraft/mc-mods/sodium/files/5512345",
        )
        .unwrap();
        assert_eq!(cf.slug, "sodium");
        assert_eq!(cf.file_id.as_deref(), Some("5512345"));
        assert_eq!(cf.kind, "mod");
        assert!(cf.direct_url.is_none());

        let rp = parse_curseforge_url(
            "https://www.curseforge.com/minecraft/texture-packs/fresh-animations/files/123",
        )
        .unwrap();
        assert_eq!(rp.kind, "resourcepack");
        let sh = parse_curseforge_url(
            "https://www.curseforge.com/minecraft/shaders/complementary-unbound/files/456",
        )
        .unwrap();
        assert_eq!(sh.kind, "shader");

        // 缺文件 id → 明确报错
        let e = parse_curseforge_url("https://www.curseforge.com/minecraft/mc-mods/sodium")
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert!(e.message.contains("文件 id"), "{}", e.message);

        // 整合包不在本阶段
        let e = parse_curseforge_url(
            "https://www.curseforge.com/minecraft/modpacks/foo/files/1",
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);

        // forgecdn 直链
        let direct = parse_curseforge_url(
            "https://mediafilez.forgecdn.net/files/5512/345/sodium-0.6.13.jar",
        )
        .unwrap();
        assert!(direct.direct_url.is_some());
        assert_eq!(direct.file_name.as_deref(), Some("sodium-0.6.13.jar"));

        // 非 CurseForge 域名
        assert_eq!(
            parse_curseforge_url("https://example.com/x/files/1")
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }

    // ---------- 真实网络（ignored） ----------

    #[test]
    #[ignore = "真实网络：请求 Modrinth 搜索 sodium"]
    fn real_modrinth_search_sodium() {
        let server = FakeServer::start();
        let h = harness(&server);
        let real = ResourceService::new(
            h.resource.engine.clone(),
            h.instances.clone(),
            h.resource.installer.clone(),
            h.resource.launcher.clone(),
            h.resource.logs.clone(),
            h.resource.tasks.clone(),
            h.file_auth.clone(),
            h._cfg.path().to_path_buf(),
        );
        let out = real
            .search(&SearchParams {
                keyword: "sodium".into(),
                kind: Some("mod".into()),
                version: Some("1.21.4".into()),
                loader: Some("fabric".into()),
                provider: Some("modrinth".into()),
                cursor: None,
                page_size: Some(5),
            })
            .unwrap();
        eprintln!("真实搜索 sodium 命中 {} 项", out.items.len());
        assert!(!out.items.is_empty());
        assert!(out.items.iter().any(|i| i.title.eq_ignore_ascii_case("Sodium")));
    }

    fn real_service(h: &H) -> ResourceService {
        ResourceService::new(
            h.resource.engine.clone(),
            h.instances.clone(),
            h.resource.installer.clone(),
            h.resource.launcher.clone(),
            h.resource.logs.clone(),
            h.resource.tasks.clone(),
            h.file_auth.clone(),
            h._cfg.path().to_path_buf(),
        )
    }

    #[test]
    #[ignore = "真实网络：下载 Sodium 1.21.4 Fabric 到临时实例（约 1.3MB）"]
    fn real_sodium_download_1_21_4() {
        let server = FakeServer::start();
        let h = harness(&server);
        let real = real_service(&h);
        let versions = real
            .get_versions(&GetVersionsParams {
                project_id: "AANobbMI".into(),
                provider: Some("modrinth".into()),
            })
            .unwrap();
        let v = versions
            .versions
            .iter()
            .find(|v| {
                v.game_versions.iter().any(|g| g == "1.21.4")
                    && v.loaders.iter().any(|l| l == "fabric")
            })
            .expect("Sodium 1.21.4 Fabric 版本");
        eprintln!(
            "真实 Sodium 版本：{} / {} / {} bytes / deps=见响应",
            v.version_id, v.file_name, v.file_size
        );
        let out = real
            .download(&DownloadParams {
                project_id: "AANobbMI".into(),
                version_id: v.version_id.clone(),
                provider: Some("modrinth".into()),
                instance_id: h.instance_id.clone(),
                kind: "mod".into(),
            })
            .unwrap();
        let res = wait_task_for(&h.rx, &out.task_id, 300)
            .unwrap_or_else(|(c, m)| panic!("{c}: {m}"));
        eprintln!("真实 Sodium 安装结果：{res}");
        assert_eq!(res["installed"].as_array().unwrap().len(), 1);
        assert!(h.root.path().join("mods").join(&v.file_name).is_file());
        let list = real
            .list(&ListResourcesParams {
                instance_id: h.instance_id.clone(),
                kind: None,
            })
            .unwrap();
        assert_eq!(list.total, 1);
        assert!(!list.items[0].license.is_empty());
    }

    #[test]
    #[ignore = "真实网络：Mod Menu 13.0.4 自动补齐 Fabric API / Placeholder API（约几 MB）"]
    fn real_modmenu_dependency_chain() {
        let server = FakeServer::start();
        let h = harness(&server);
        let real = real_service(&h);
        let out = real
            .download(&DownloadParams {
                project_id: "mOgUt4GM".into(),
                version_id: "qEKKsTqd".into(),
                provider: Some("modrinth".into()),
                instance_id: h.instance_id.clone(),
                kind: "mod".into(),
            })
            .unwrap();
        let res = wait_task_for(&h.rx, &out.task_id, 600)
            .unwrap_or_else(|(c, m)| panic!("{c}: {m}"));
        eprintln!("真实 Mod Menu 安装结果：{res}");
        let installed = res["installed"].as_array().unwrap();
        let pids: Vec<&str> = installed
            .iter()
            .map(|x| x["projectId"].as_str().unwrap())
            .collect();
        assert!(pids.contains(&"mOgUt4GM"));
        assert!(pids.contains(&"P7dR8mSH"), "应自动装 Fabric API：{pids:?}");
        assert!(pids.contains(&"eXts2L7r"), "应自动装 Placeholder API：{pids:?}");
        assert_eq!(installed.len(), 3);
    }
}
