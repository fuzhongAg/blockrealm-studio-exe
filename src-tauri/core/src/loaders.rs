//! 加载器与叠加层（1.3.1 install_version 非 vanilla 分支、list_overlays、install_overlay）。
//!
//! - Fabric / Quilt：meta API 生成 profile JSON（inheritsFrom 原版），走同一套安装管线；
//! - Forge / NeoForge（1.13+ / 1.20.1+）：官方 maven 下 installer jar，跑 `--installClient`，
//!   失败或取消回滚本次新建的版本目录；
//! - 叠加层（OptiFine / LiteLoader）：不改原版本目录，新建 versions/<原版本>-<叠加层>/，
//!   版本 JSON inheritsFrom 原版本；OptiFine 直链只从页面 href 原文解析，绝不自行拼接；
//!   哈希按 4.6 规则 5：源方不给就如实记录，不假装校验过。

use crate::downloader::{host_of, DownloadEngine, ExpectedHash, HashAlg};
use crate::error::{ApiError, ErrorCode};
use crate::install::{VersionInfo, VersionInstaller};
use crate::instance::{detect_loader, detect_loader_version, probe_java, InstanceManager};
use crate::java::java_bin;
use crate::launch::Launcher;
use crate::logs::{LogType, Logs};
use crate::task::{TaskCtl, TaskManager};
use crate::versions::VersionListService;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const DEFAULT_FABRIC_META: &str = "https://meta.fabricmc.net/v2";
pub const DEFAULT_QUILT_META: &str = "https://meta.quiltmc.org/v3";
pub const DEFAULT_FORGE_MAVEN: &str = "https://maven.minecraftforge.net";
pub const DEFAULT_FORGE_PROMOTIONS: &str =
    "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
pub const DEFAULT_NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases";
pub const DEFAULT_NEOFORGE_VERSIONS: &str =
    "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge";
pub const DEFAULT_OPTIFINE_DOWNLOADS: &str = "https://optifine.net/downloads";
pub const DEFAULT_OPTIFINE_MIRROR: &str = "https://optifine.fastmcmirror.org/versionList";
/// 叠加层清单缓存 TTL：12 小时（1.3.1 list_overlays (d)）。
pub const OVERLAY_TTL: Duration = Duration::from_secs(12 * 60 * 60);
/// Forge 一代只支持 1.13 及以上；NeoForge 从 1.20.1 起存在。
pub const FORGE_MIN_MC: &str = "1.13";
pub const NEOFORGE_MIN_MC: &str = "1.20.1";
/// LiteLoader 停更于 1.12.2（1.3.1 list_overlays (c)）。
pub const LITELOADER_MAX_MC: &str = "1.12.2";

const INSTALLER_TIMEOUT: Duration = Duration::from_secs(600);

/// 叠加层条目（1.3.1 list_overlays 出参元素）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayEntry {
    pub overlay_id: String,
    pub kind: String,
    pub mc_version: String,
    pub version: String,
    pub channel: String,
    pub forge_version: Option<String>,
    pub file_name: String,
    pub download_url: String,
    pub size_bytes: Option<i64>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListOverlaysOut {
    pub overlays: Vec<OverlayEntry>,
    pub next_cursor: Option<String>,
    pub parse_ok: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallOverlayOut {
    pub task_id: String,
    pub version_id: String,
}

/// 内置静态表条目（B 档第三级：随应用版本发布，不联网更新）。
struct StaticOverlay {
    mc: &'static str,
    version: &'static str,
    forge: Option<&'static str>,
    preview: bool,
}

const OPTIFINE_STATIC: &[StaticOverlay] = &[
    StaticOverlay { mc: "1.21.4", version: "HD_U_J3", forge: Some("54.1.0"), preview: false },
    StaticOverlay { mc: "1.21.1", version: "HD_U_J2", forge: None, preview: false },
    StaticOverlay { mc: "1.20.1", version: "HD_U_I6", forge: Some("47.3.0"), preview: false },
    StaticOverlay { mc: "1.19.4", version: "HD_U_I4", forge: None, preview: false },
    StaticOverlay { mc: "1.18.2", version: "HD_U_H7", forge: None, preview: false },
    StaticOverlay { mc: "1.17.1", version: "HD_U_H4", forge: None, preview: false },
    StaticOverlay { mc: "1.16.5", version: "HD_U_G8", forge: None, preview: false },
    StaticOverlay { mc: "1.12.2", version: "HD_U_G5", forge: None, preview: false },
    StaticOverlay { mc: "1.8.9", version: "HD_U_M5", forge: None, preview: false },
    StaticOverlay { mc: "1.7.10", version: "HD_U_E7", forge: None, preview: false },
];

const LITELOADER_STATIC: &[&str] = &[
    "1.12.2", "1.12.1", "1.12", "1.11.2", "1.11", "1.10.2", "1.9.4", "1.8.9", "1.7.10",
];

type JavaLookup = Arc<dyn Fn(i32) -> Option<PathBuf> + Send + Sync>;

/// 加载器与叠加层服务。
#[derive(Clone)]
pub struct LoaderService {
    engine: DownloadEngine,
    installer: VersionInstaller,
    versions: Arc<VersionListService>,
    logs: Arc<Logs>,
    fabric_meta: String,
    quilt_meta: String,
    forge_maven: String,
    forge_promotions: String,
    neoforge_maven: String,
    neoforge_versions: String,
    optifine_downloads: String,
    optifine_mirror: String,
    overlay_cache: Arc<Mutex<HashMap<String, (i64, Vec<OverlayEntry>, bool)>>>,
    java_lookup: JavaLookup,
}

impl LoaderService {
    pub fn new(
        engine: DownloadEngine,
        installer: VersionInstaller,
        versions: Arc<VersionListService>,
        logs: Arc<Logs>,
    ) -> Self {
        Self {
            engine,
            installer,
            versions,
            logs,
            fabric_meta: DEFAULT_FABRIC_META.to_string(),
            quilt_meta: DEFAULT_QUILT_META.to_string(),
            forge_maven: DEFAULT_FORGE_MAVEN.to_string(),
            forge_promotions: DEFAULT_FORGE_PROMOTIONS.to_string(),
            neoforge_maven: DEFAULT_NEOFORGE_MAVEN.to_string(),
            neoforge_versions: DEFAULT_NEOFORGE_VERSIONS.to_string(),
            optifine_downloads: DEFAULT_OPTIFINE_DOWNLOADS.to_string(),
            optifine_mirror: DEFAULT_OPTIFINE_MIRROR.to_string(),
            overlay_cache: Arc::new(Mutex::new(HashMap::new())),
            java_lookup: Arc::new(default_java_lookup),
        }
    }

    /// 测试/镜像覆盖各上游地址（生产保持默认官方地址）。
    pub fn with_upstreams(
        mut self,
        fabric_meta: &str,
        quilt_meta: &str,
        forge_maven: &str,
        forge_promotions: &str,
        neoforge_maven: &str,
        neoforge_versions: &str,
        optifine_downloads: &str,
        optifine_mirror: &str,
    ) -> Self {
        self.fabric_meta = fabric_meta.trim_end_matches('/').to_string();
        self.quilt_meta = quilt_meta.trim_end_matches('/').to_string();
        self.forge_maven = forge_maven.trim_end_matches('/').to_string();
        self.forge_promotions = forge_promotions.to_string();
        self.neoforge_maven = neoforge_maven.trim_end_matches('/').to_string();
        self.neoforge_versions = neoforge_versions.to_string();
        self.optifine_downloads = optifine_downloads.to_string();
        self.optifine_mirror = optifine_mirror.to_string();
        self
    }

    pub fn with_java_lookup<F>(mut self, f: F) -> Self
    where
        F: Fn(i32) -> Option<PathBuf> + Send + Sync + 'static,
    {
        self.java_lookup = Arc::new(f);
        self
    }

    // ============================== list_overlays ==============================

    /// launcher/list_overlays({ kind, mcVersion, { cursor, pageSize } })（1.3.1）。
    pub fn list_overlays(
        &self,
        kind: &str,
        mc_version: &str,
        cursor: Option<&str>,
        page_size: Option<i64>,
    ) -> Result<ListOverlaysOut, ApiError> {
        if kind != "optifine" && kind != "liteloader" {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("kind 取值非法：{kind}（应为 optifine | liteloader）"),
            ));
        }
        let mc = mc_version.trim();
        if mc.is_empty() || !mc.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_') {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "mcVersion 不能为空且只能是游戏版本号形态",
            ));
        }
        let size = match page_size {
            None => 20usize,
            Some(n) if n <= 0 => {
                return Err(ApiError::new(ErrorCode::InvalidArgument, "pageSize 越界"));
            }
            Some(n) => (n as usize).min(100),
        };
        let offset: usize = match cursor {
            None | Some("") => 0,
            Some(c) => c.parse().map_err(|_| {
                ApiError::new(ErrorCode::InvalidArgument, "cursor 非法")
            })?,
        };

        let (all, parse_ok) = self.overlay_entries(kind, mc)?;
        let total = all.len();
        let start = offset.min(total);
        let end = (start + size).min(total);
        let page = all[start..end].to_vec();
        let next_cursor = if end < total {
            Some(end.to_string())
        } else {
            None
        };
        Ok(ListOverlaysOut {
            overlays: page,
            next_cursor,
            parse_ok,
        })
    }

    /// 取某 kind + mcVersion 的完整叠加层清单（带 12 小时缓存；三级降级）。
    fn overlay_entries(&self, kind: &str, mc: &str) -> Result<(Vec<OverlayEntry>, bool), ApiError> {
        let key = format!("{kind}|{mc}");
        if let Ok(g) = self.overlay_cache.lock() {
            if let Some((at, list, parse_ok)) = g.get(&key) {
                if now_ms() - at < OVERLAY_TTL.as_millis() as i64 {
                    return Ok((list.clone(), *parse_ok));
                }
            }
        }
        let (list, parse_ok) = if kind == "liteloader" {
            let entries = liteloader_static_entries(mc);
            (entries, false)
        } else {
            self.fetch_optifine_entries(mc)?
        };
        if let Ok(mut g) = self.overlay_cache.lock() {
            g.insert(key, (now_ms(), list.clone(), parse_ok));
        }
        Ok((list, parse_ok))
    }

    fn fetch_optifine_entries(&self, mc: &str) -> Result<(Vec<OverlayEntry>, bool), ApiError> {
        let ctl = TaskCtl::detached();
        // 第一级：实时解析官网 downloads 页面（href 原文整串使用，禁止自拼）。
        if let Ok(bytes) = self.engine.fetch_bytes(&self.optifine_downloads, &ctl) {
            let html = String::from_utf8_lossy(&bytes);
            let origin = origin_of(&self.optifine_downloads);
            let mut entries: Vec<OverlayEntry> = parse_optifine_page(&html, &origin)
                .into_iter()
                .filter(|e| e.mc_version == mc)
                .collect();
            if !entries.is_empty() {
                entries.sort_by(|a, b| {
                    (b.channel == "release")
                        .cmp(&(a.channel == "release"))
                        .then_with(|| b.version.cmp(&a.version))
                });
                return Ok((entries, true));
            }
        }
        // 第二级：第三方镜像清单（探活失败静默跳过，不把外站故障报成本功能故障）。
        if let Ok(bytes) = self.engine.fetch_bytes(&self.optifine_mirror, &ctl) {
            if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
                let mut entries: Vec<OverlayEntry> = parse_mirror_list(&val)
                    .into_iter()
                    .filter(|e| e.mc_version == mc)
                    .collect();
                if !entries.is_empty() {
                    entries.sort_by(|a, b| b.version.cmp(&a.version));
                    return Ok((entries, false));
                }
            }
        }
        // 第三级：内置静态表（parseOk=false，界面必须提示“可能不是最新”）。
        let entries: Vec<OverlayEntry> = OPTIFINE_STATIC
            .iter()
            .filter(|s| s.mc == mc)
            .map(|s| {
                let file = format!("OptiFine_{}_{}.jar", s.mc, s.version);
                OverlayEntry {
                    overlay_id: format!("optifine:{}:{}", s.mc, s.version),
                    kind: "optifine".into(),
                    mc_version: s.mc.into(),
                    version: s.version.into(),
                    channel: if s.preview { "preview".into() } else { "release".into() },
                    forge_version: s.forge.map(|v| v.to_string()),
                    file_name: file,
                    // 静态表无直链（官网链接带一次性凭据，不可自拼），仅给出官方页面地址。
                    download_url: "https://optifine.net/downloads".into(),
                    size_bytes: None,
                    source: "builtin_static".into(),
                }
            })
            .collect();
        if entries.is_empty() {
            return Err(ApiError::new(
                ErrorCode::ProviderUnavailable,
                format!("OptiFine 官方页与镜像均取不到，且内置静态表无 {mc} 条目"),
            ));
        }
        Ok((entries, false))
    }
}

/// 默认 Java 查找：JAVA_HOME 或 PATH 上的 java，且主版本必须等于所需版本。
fn default_java_lookup(major: i32) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(home) = std::env::var("JAVA_HOME") {
        candidates.push(PathBuf::from(home).join("bin").join(java_bin()));
    }
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            candidates.push(dir.join(java_bin()));
        }
    }
    for exe in candidates {
        if let Some(info) = probe_java(&exe) {
            if info.major == major {
                return Some(exe);
            }
        }
    }
    None
}

fn origin_of(url: &str) -> String {
    match url.find("://") {
        Some(idx) => {
            let rest = &url[idx + 3..];
            match rest.find('/') {
                Some(slash) => url[..idx + 3 + slash].to_string(),
                None => url.to_string(),
            }
        }
        None => String::new(),
    }
}

fn liteloader_static_entries(mc: &str) -> Vec<OverlayEntry> {
    if compare_versions(mc, LITELOADER_MAX_MC) == Some(std::cmp::Ordering::Greater) {
        return Vec::new();
    }
    LITELOADER_STATIC
        .iter()
        .filter(|v| **v == mc)
        .map(|v| OverlayEntry {
            overlay_id: format!("liteloader:{v}:{v}"),
            kind: "liteloader".into(),
            mc_version: (*v).into(),
            version: (*v).into(),
            channel: "release".into(),
            forge_version: None,
            file_name: format!("liteloader-installer-{v}.jar"),
            // 静态表只记录官网下载页（无稳定直链），安装时返回 PROVIDER_UNAVAILABLE 提示手动获取。
            download_url: "https://www.liteloader.com/download".into(),
            size_bytes: None,
            source: "builtin_static".into(),
        })
        .collect()
}

/// 解析官网 downloads 页面：只从 href 原文里提取 `f=OptiFine_<mc>_<version>.jar` 整串链接，
/// 不自行拼接 URL；页面结构变化导致解析不到即视为解析失败（走降级）。
pub fn parse_optifine_page(html: &str, origin: &str) -> Vec<OverlayEntry> {
    let mut out: Vec<OverlayEntry> = Vec::new();
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut search_from = 0usize;
    while let Some(pos) = html[search_from..].find("href=\"") {
        let start = search_from + pos + 6;
        let Some(end_rel) = html[start..].find('"') else { break };
        let end = start + end_rel;
        let href_raw = &html[start..end];
        // 有些页面把整个跳转 href 百分号编码一次：先解一次用于识别 f= 与内层 url=，
        // 解码后内层 URL 的 &x= 原样保留，不再二次解码。
        let href_decoded = if href_raw.contains('%') {
            percent_decode_once(href_raw)
        } else {
            href_raw.to_string()
        };
        let href = href_decoded.as_str();
        let href_start_abs = start;
        search_from = end + 1;
        if !href.contains("f=OptiFine_") && !href.contains("f=preview_OptiFine_") {
            continue;
        }
        let Some(fpos) = href.find("f=") else { continue };
        let after_f = &href[fpos + 2..];
        let fname_end = after_f.find('&').unwrap_or(after_f.len());
        let file_name = &after_f[..fname_end];
        if !file_name.ends_with(".jar") {
            continue;
        }
        let no_ext = &file_name[..file_name.len() - 4];
        let (file_preview, stem) = match no_ext.strip_prefix("preview_") {
            Some(rest) => (true, rest),
            None => (false, no_ext),
        };
        let Some(stem) = stem.strip_prefix("OptiFine_") else { continue };
        let Some((mc, version)) = stem.split_once('_') else { continue };
        if mc.is_empty() || version.is_empty() {
            continue;
        }
        let overlay_id = format!("optifine:{mc}:{version}");
        // 真实页面同一版本会同时出现“下载按钮（adfoc 跳转，内嵌 adloadx?...&x=凭据）”与
        // “(Mirror) 直链（无 x=）”：优先保留带 x= 的那条原串。
        let resolved_url = if href.starts_with("http") {
            href.to_string()
        } else if href.starts_with('/') {
            format!("{origin}{href}")
        } else {
            format!("{origin}/{href}")
        };
        if let Some(pos) = seen.iter().position(|(id, _)| id == &overlay_id) {
            if !seen[pos].1.contains("x=") && resolved_url.contains("x=") {
                seen[pos].1 = resolved_url.clone();
                if let Some(e) = out.iter_mut().find(|e| e.overlay_id == overlay_id) {
                    e.download_url = resolved_url;
                    e.file_name = file_name.to_string();
                }
            }
            continue;
        }
        seen.push((overlay_id.clone(), resolved_url.clone()));
        // adfoc 跳转链接：href 形如 ...?id=...&url=http://optifine.net/adloadx?f=...&x=...
        // 取内层 url= 之后到结尾的原文（仍整串来自 href，不自行拼接）；若内层做过一次
        // 百分号编码（url=http%3A%2F%2F...%26x%3D...）只解一次，保留 &x= 完整不截断。
        let download_url = if let Some(idx) = href.find("url=") {
            let rest = &href[idx + 4..];
            let lower = rest.to_ascii_lowercase();
            if lower.starts_with("http") {
                rest.to_string()
            } else if lower.starts_with("http%3a") {
                percent_decode_once(rest)
            } else {
                resolved_url
            }
        } else {
            resolved_url
        };
        // 页面上下文里找 Forge 配套版本（±160 字节）与 preview 标记（仅文件名/紧邻 40 字节）。
        let win_start = href_start_abs.saturating_sub(160);
        let win_end = (end + 160).min(html.len());
        let window = &html[win_start..win_end];
        let near_start = href_start_abs.saturating_sub(40);
        let near_end = (end + 40).min(html.len());
        let near = &html[near_start..near_end];
        let preview = file_preview
            || version.to_ascii_lowercase().contains("pre")
            || near.to_ascii_lowercase().contains("preview");
        let forge_version = find_forge_version(window);
        out.push(OverlayEntry {
            overlay_id,
            kind: "optifine".into(),
            mc_version: mc.to_string(),
            version: version.to_string(),
            channel: if preview { "preview".into() } else { "release".into() },
            forge_version,
            file_name: file_name.to_string(),
            download_url,
            size_bytes: None,
            source: "optifine_site".into(),
        });
    }
    out
}

fn find_forge_version(window: &str) -> Option<String> {
    let mut from = 0usize;
    while let Some(pos) = window[from..].find("Forge") {
        let start = from + pos + 5;
        from = start;
        let rest = &window[start..];
        let mut chars = rest.char_indices().peekable();
        while let Some((i, c)) = chars.peek().copied() {
            if c.is_ascii_digit() {
                let mut end = i;
                for (j, ch) in rest[i..].char_indices() {
                    if ch.is_ascii_digit() || ch == '.' {
                        end = i + j + ch.len_utf8();
                    } else {
                        break;
                    }
                }
                let token = rest[i..end].trim_end_matches('.').to_string();
                if token.contains('.') {
                    return Some(token);
                }
                break;
            }
            if !(c.is_whitespace() || c == ':' || c == '>' || c == '=' || c == '"' || c == '\'') {
                break;
            }
            chars.next();
        }
    }
    None
}

/// 解析镜像清单（FastMinecraftMirror /versionList）：兼容对象映射与数组两种形态。
pub fn parse_mirror_list(val: &Value) -> Vec<OverlayEntry> {
    let mut out = Vec::new();
    if let Some(obj) = val.as_object() {
        for (mc, versions) in obj {
            if let Some(arr) = versions.as_array() {
                for item in arr {
                    if let Some(ver) = item.as_str() {
                        out.push(static_mirror_entry(mc, ver, None));
                    } else if let Some(ver) = item.get("version").and_then(|v| v.as_str()) {
                        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
                        let forge = item.get("forgeVersion").and_then(|v| v.as_str());
                        out.push(mirror_entry(mc, ver, url, forge));
                    }
                }
            }
        }
    } else if let Some(arr) = val.as_array() {
        for item in arr {
            let Some(mc) = item
                .get("mcVersion")
                .or_else(|| item.get("mc"))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            let Some(ver) = item.get("version").and_then(|v| v.as_str()) else {
                continue;
            };
            let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let forge = item.get("forgeVersion").and_then(|v| v.as_str());
            out.push(mirror_entry(mc, ver, url, forge));
        }
    }
    out
}

fn mirror_entry(mc: &str, ver: &str, url: &str, forge: Option<&str>) -> OverlayEntry {
    let download_url = if url.is_empty() {
        "https://optifine.net/downloads".to_string()
    } else {
        url.to_string()
    };
    OverlayEntry {
        overlay_id: format!("optifine:{mc}:{ver}"),
        kind: "optifine".into(),
        mc_version: mc.to_string(),
        version: ver.to_string(),
        channel: if ver.to_ascii_lowercase().contains("pre") {
            "preview".into()
        } else {
            "release".into()
        },
        forge_version: forge.map(|s| s.to_string()),
        file_name: format!("OptiFine_{mc}_{ver}.jar"),
        download_url,
        size_bytes: None,
        source: "fastmcmirror".into(),
    }
}

fn static_mirror_entry(mc: &str, ver: &str, forge: Option<&str>) -> OverlayEntry {
    mirror_entry(mc, ver, "", forge)
}

/// 版本号数值比较（按 `.` 分段；非数字段按 0 处理）；返回 None 表示格式不可比。
pub fn compare_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    let pa: Vec<u64> = a.split('.').map(|s| s.parse().unwrap_or(0)).collect();
    let pb: Vec<u64> = b.split('.').map(|s| s.parse().unwrap_or(0)).collect();
    if pa.is_empty() || pb.is_empty() {
        return None;
    }
    let n = pa.len().max(pb.len());
    for i in 0..n {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x != y {
            return Some(x.cmp(&y));
        }
    }
    Some(std::cmp::Ordering::Equal)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ============================== install_version（加载器分支） ==============================

impl LoaderService {
    /// launcher/install_version 的加载器分支（fabric | quilt | forge | neoforge）。
    pub fn install_version(
        &self,
        instances: &Arc<InstanceManager>,
        launcher: &Launcher,
        tasks: &TaskManager,
        instance_id: &str,
        info: &VersionInfo,
    ) -> Result<String, ApiError> {
        let record = instances.find(instance_id)?;
        if launcher.is_running(instance_id) || self.installer.is_busy(instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "实例正在运行或有安装任务进行中，无法安装版本",
            ));
        }
        let mc = info.version_id.trim().to_string();
        if mc.is_empty() {
            return Err(ApiError::new(ErrorCode::InvalidArgument, "versionId 不能为空"));
        }
        let loader = info.loader_type.trim().to_string();
        if !matches!(loader.as_str(), "fabric" | "quilt" | "forge" | "neoforge") {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("加载器 {loader} 的安装暂不支持（仅 vanilla | fabric | quilt | forge | neoforge）"),
            ));
        }
        let loader_version = info.loader_version.trim().to_string();

        // 版本区间约束：Forge 一代只支持 1.13+；NeoForge 从 1.20.1 起。
        if loader == "forge" && compare_versions(&mc, FORGE_MIN_MC) == Some(std::cmp::Ordering::Less) {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("Forge {mc} 安装不在本代范围（仅支持 {FORGE_MIN_MC} 及以上）"),
            ));
        }
        if loader == "neoforge"
            && compare_versions(&mc, NEOFORGE_MIN_MC) == Some(std::cmp::Ordering::Less)
        {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("NeoForge 从 {NEOFORGE_MIN_MC} 起才存在，{mc} 无 NeoForge 构建"),
            ));
        }
        // 版本号合法性：不在可装清单且本地也没有 → INVALID_ARGUMENT（下载尚未开始）。
        if self.versions.lookup(&mc)?.is_none() {
            let local = PathBuf::from(&record.dir_path)
                .join("versions")
                .join(&mc)
                .join(format!("{mc}.json"));
            if !local.is_file() {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("版本 {mc} 不在可装清单内"),
                ));
            }
        }
        if !self.installer.try_mark_busy(instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "该实例已有安装任务进行中",
            ));
        }
        let svc = self.clone();
        let instances2 = instances.clone();
        let iid = instance_id.to_string();
        Ok(tasks.spawn(true, move |ctl| {
            let res = svc.run_loader_install(
                &instances2,
                &record,
                &iid,
                &mc,
                &loader,
                &loader_version,
                &ctl,
            );
            svc.installer.unmark_busy(&iid);
            res
        }))
    }

    /// 同步安装加载器（供整合包任务体复用同一套加载器安装逻辑，不另起栈、不再 spawn 子任务）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn install_into(
        &self,
        instances: &Arc<InstanceManager>,
        record: &crate::instance::InstanceRecord,
        instance_id: &str,
        mc: &str,
        loader: &str,
        loader_version: &str,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        let mc = mc.trim().to_string();
        if mc.is_empty() {
            return Err(ApiError::new(ErrorCode::InvalidArgument, "versionId 不能为空"));
        }
        if !matches!(loader, "fabric" | "quilt" | "forge" | "neoforge") {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("加载器 {loader} 的安装暂不支持（仅 fabric | quilt | forge | neoforge）"),
            ));
        }
        if loader == "forge" && compare_versions(&mc, FORGE_MIN_MC) == Some(std::cmp::Ordering::Less) {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("Forge {mc} 安装不在本代范围（仅支持 {FORGE_MIN_MC} 及以上）"),
            ));
        }
        if loader == "neoforge"
            && compare_versions(&mc, NEOFORGE_MIN_MC) == Some(std::cmp::Ordering::Less)
        {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("NeoForge 从 {NEOFORGE_MIN_MC} 起才存在，{mc} 无 NeoForge 构建"),
            ));
        }
        self.run_loader_install(
            instances,
            record,
            instance_id,
            &mc,
            loader,
            loader_version.trim(),
            ctl,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn run_loader_install(
        &self,
        instances: &Arc<InstanceManager>,
        record: &crate::instance::InstanceRecord,
        instance_id: &str,
        mc: &str,
        loader: &str,
        loader_version: &str,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        let root = PathBuf::from(&record.dir_path);
        self.logs.write(
            LogType::App,
            &format!("install_version({loader}) 开始：instance={instance_id} mc={mc} loaderVersion={loader_version}"),
        );
        let result = match loader {
            "fabric" | "quilt" => {
                self.install_fabric_like(&root, instances, instance_id, mc, loader, loader_version, ctl)
            }
            "forge" | "neoforge" => {
                self.install_forge_like(&root, instances, instance_id, mc, loader, loader_version, ctl)
            }
            other => Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("加载器 {other} 不受支持"),
            )),
        }?;
        let effective = result
            .get("versionId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        // 装完验证继承链没断：合并后可解析、主类非空、父版本 JSON 存在。
        let merged = self.verify_chain(&root, &effective)?;
        let main_class = merged.get("mainClass").and_then(|v| v.as_str()).unwrap_or("");
        if main_class.is_empty() {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("加载器安装产物 {effective} 缺少 mainClass，拒绝登记"),
            ));
        }
        self.logs.write(
            LogType::App,
            &format!("install_version({loader}) 完成：instance={instance_id} version={effective}"),
        );
        Ok(result)
    }

    /// 验证继承链：逐层 JSON 存在且可解析、无环、合并结果有 mainClass。
    pub(crate) fn verify_chain(&self, root: &Path, version_id: &str) -> Result<Value, ApiError> {
        fn rec(root: &Path, id: &str, seen: &mut Vec<String>) -> Result<Value, ApiError> {
            if seen.iter().any(|s| s == id) {
                return Err(ApiError::new(
                    ErrorCode::LoaderUnsupported,
                    "版本继承链存在环，拒绝登记",
                ));
            }
            seen.push(id.to_string());
            let path = root
                .join("versions")
                .join(id)
                .join(format!("{id}.json"));
            let text = fs::read_to_string(&path).map_err(|_| {
                ApiError::new(
                    ErrorCode::LoaderUnsupported,
                    format!("继承链父版本 JSON 缺失：versions/{id}/{id}.json"),
                )
            })?;
            let child: Value = serde_json::from_str(&text).map_err(|e| {
                ApiError::new(
                    ErrorCode::LoaderUnsupported,
                    format!("版本 JSON 解析失败（{id}）：{e}"),
                )
            })?;
            let parent_id = child
                .get("inheritsFrom")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if parent_id.is_empty() {
                return Ok(child);
            }
            let parent = rec(root, &parent_id, seen)?;
            Ok(crate::install::merge_version_json(&child, &parent))
        }
        let mut seen = Vec::new();
        rec(root, version_id, &mut seen)
    }

    fn install_fabric_like(
        &self,
        root: &Path,
        instances: &Arc<InstanceManager>,
        instance_id: &str,
        mc: &str,
        loader: &str,
        loader_version: &str,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        let meta = if loader == "fabric" {
            &self.fabric_meta
        } else {
            &self.quilt_meta
        };
        let lv = if loader_version.is_empty() {
            self.resolve_loader_latest(meta, mc, ctl)?
        } else {
            loader_version.to_string()
        };
        let profile_url = format!("{meta}/versions/loader/{mc}/{lv}/profile/json");
        let bytes = crate::downloader::retry_transient(ctl, 2, || {
            self.engine.fetch_bytes(&profile_url, ctl)
        })
        .map_err(|e| {
            ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("{loader} {lv} 不支持游戏版本 {mc}（meta 未返回 profile）：{}", e.message),
            )
        })?;
        let mut profile: Value = serde_json::from_slice(&bytes).map_err(|e| {
            ApiError::new(
                ErrorCode::ProviderUnavailable,
                format!("{loader} profile 解析失败：{e}"),
            )
        })?;
        // 真实 Fabric/Quilt profile 里部分 library（intermediary、fabric-loader）不带哈希字段，
        // 但同一 maven 仓库提供 .sha1 sidecar：按规则 6 取源方哈希，取不到才报 HASH_MISMATCH。
        fill_missing_hashes_from_maven(&self.engine, &mut profile, ctl)?;
        let profile_id = profile
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let inherits = profile
            .get("inheritsFrom")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let main_class = profile
            .get("mainClass")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if profile_id.is_empty() || inherits != mc || main_class.is_empty() {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("{loader} profile 不完整（id/inheritsFrom/mainClass 缺失或与 {mc} 不符）"),
            ));
        }
        // 写入 versions/<profileId>/<profileId>.json（先写临时文件再改名，避免半截 JSON）。
        let dir = root.join("versions").join(&profile_id);
        fs::create_dir_all(&dir).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("创建版本目录失败：{e}"))
        })?;
        let json_path = dir.join(format!("{profile_id}.json"));
        let tmp = dir.join(format!(".{profile_id}.json.tmp"));
        let pretty = serde_json::to_vec_pretty(&profile)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("profile 序列化失败：{e}")))?;
        fs::write(&tmp, &pretty)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("profile 写盘失败：{e}")))?;
        fs::rename(&tmp, &json_path)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("profile 提交失败：{e}")))?;

        // 走统一安装管线：合并继承链、下 client jar / libraries / assets、校验、登记。
        self.installer.install_into(
            instances,
            root,
            instance_id,
            &profile_id,
            Some(loader),
            ctl,
        )
    }

    fn resolve_loader_latest(&self, meta: &str, mc: &str, ctl: &TaskCtl) -> Result<String, ApiError> {
        let url = format!("{meta}/versions/loader/{mc}");
        let bytes = crate::downloader::retry_transient(ctl, 2, || {
            self.engine.fetch_bytes(&url, ctl)
        })
        .map_err(|e| {
            ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("游戏版本 {mc} 没有可用的加载器构建：{}", e.message),
            )
        })?;
        let val: Value = serde_json::from_slice(&bytes).map_err(|e| {
            ApiError::new(ErrorCode::ProviderUnavailable, format!("加载器清单解析失败：{e}"))
        })?;
        let arr = val.as_array().ok_or_else(|| {
            ApiError::new(ErrorCode::ProviderUnavailable, "加载器清单结构异常")
        })?;
        if arr.is_empty() {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("游戏版本 {mc} 没有可用的加载器构建"),
            ));
        }
        // 优先稳定版，其次第一条。
        let stable = arr.iter().find(|item| {
            item.get("loader")
                .and_then(|l| l.get("stable"))
                .and_then(|s| s.as_bool())
                .unwrap_or(false)
        });
        let chosen = stable.or_else(|| arr.first()).unwrap();
        chosen
            .get("loader")
            .and_then(|l| l.get("version"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| ApiError::new(ErrorCode::ProviderUnavailable, "加载器清单缺少版本号"))
    }

    #[allow(clippy::too_many_arguments)]
    fn install_forge_like(
        &self,
        root: &Path,
        instances: &Arc<InstanceManager>,
        instance_id: &str,
        mc: &str,
        loader: &str,
        loader_version: &str,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        let lv = if loader_version.is_empty() {
            self.resolve_forge_latest(mc, loader, ctl)?
        } else {
            loader_version.to_string()
        };
        let (installer_url, sha1_url) = if loader == "forge" {
            let file = format!("forge-{mc}-{lv}-installer.jar");
            (
                format!("{}/net/minecraftforge/forge/{mc}-{lv}/{file}", self.forge_maven),
                format!("{}/net/minecraftforge/forge/{mc}-{lv}/{file}.sha1", self.forge_maven),
            )
        } else {
            let file = format!("neoforge-{lv}-installer.jar");
            (
                format!("{}/net/neoforged/neoforge/{lv}/{file}", self.neoforge_maven),
                format!("{}/net/neoforged/neoforge/{lv}/{file}.sha1", self.neoforge_maven),
            )
        };
        // 安装器所需 Java：按 MC 版本对应的大版本；本机没有则拒绝并说明需要哪个版本。
        let required = crate::launch::fallback_java_major(mc).unwrap_or(17);
        let java = (self.java_lookup)(required).ok_or_else(|| {
            ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!(
                    "安装 {loader} 需要 Java {required}，本机未找到匹配运行时；请先通过 launcher/install_java 安装 Java {required}"
                ),
            )
        })?;

        // 下载 installer jar（A 档：校验 maven 提供的 .sha1）。
        let sha1_text = crate::downloader::retry_transient(ctl, 2, || {
            self.engine.fetch_bytes(&sha1_url, ctl)
        })
            .map_err(|e| {
                ApiError::new(
                    ErrorCode::DownloadFailed,
                    format!("获取 {loader} 安装器校验和失败：{}", e.message),
                )
                .with_detail(format!("官方源（{}）：{}，耗时 0.0s", host_of(&sha1_url), e.message))
            })?;
        let sha1 = String::from_utf8_lossy(&sha1_text)
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();
        if sha1.len() != 40 {
            return Err(ApiError::new(
                ErrorCode::HashMismatch,
                format!("{loader} 安装器校验和格式异常"),
            )
            .with_detail(format!("官方源（{}）：.sha1 内容不合法", host_of(&sha1_url))));
        }
        let tmp_dir = root.join(format!(".loader-tmp-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&tmp_dir)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("创建安装器临时目录失败：{e}")))?;
        let installer_path = tmp_dir.join("installer.jar");
        let hashes = vec![ExpectedHash {
            alg: HashAlg::Sha1,
            hex: sha1,
        }];
        let dl = crate::downloader::retry_transient(ctl, 2, || {
            self.engine
                .download_file(&installer_url, &installer_path, &hashes, None, ctl)
        });
        if let Err(e) = dl {
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(e);
        }

        // 安装器要求目录里有 launcher_profiles.json，缺失时补一个空壳（不覆盖已有文件）。
        let profiles = root.join("launcher_profiles.json");
        if !profiles.is_file() {
            let _ = fs::write(&profiles, r#"{"profiles":{}}"#);
        }

        // 记录安装前的版本目录，失败/取消时回滚本次新建的目录。
        let versions_dir = root.join("versions");
        fs::create_dir_all(&versions_dir)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("创建 versions/ 失败：{e}")))?;
        let before = list_dirs(&versions_dir);
        let run_res = run_installer_child(&java, &installer_path, root, ctl);
        let _ = fs::remove_dir_all(&tmp_dir);
        if let Err(e) = run_res {
            rollback_new_dirs(&versions_dir, &before);
            return Err(e);
        }

        // 找安装器新生成的版本目录（JSON 的 inheritsFrom 指向该 MC 版本）。
        let after = list_dirs(&versions_dir);
        let new_dirs: Vec<String> = after
            .into_iter()
            .filter(|d| !before.contains(d))
            .collect();
        let mut found: Option<String> = None;
        for d in &new_dirs {
            let jp = versions_dir.join(d).join(format!("{d}.json"));
            if let Ok(text) = fs::read_to_string(&jp) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    let inherits = v.get("inheritsFrom").and_then(|x| x.as_str()).unwrap_or("");
                    if inherits == mc || d.contains(loader) {
                        found = Some(d.clone());
                        break;
                    }
                }
            }
        }
        let Some(new_id) = found else {
            rollback_new_dirs(&versions_dir, &before);
            return Err(ApiError::new(
                ErrorCode::DownloadFailed,
                format!("{loader} 安装器执行完成但未生成版本目录"),
            ));
        };
        // 安装器产物走统一管线补全/校验（libraries、assets、client jar）。
        match self.installer.install_into(
            instances,
            root,
            instance_id,
            &new_id,
            Some(loader),
            ctl,
        ) {
            Ok(done) => Ok(done),
            Err(e) => {
                if e.code != ErrorCode::TaskCancelled {
                    rollback_new_dirs(&versions_dir, &before);
                }
                Err(e)
            }
        }
    }

    fn resolve_forge_latest(&self, mc: &str, loader: &str, ctl: &TaskCtl) -> Result<String, ApiError> {
        if loader == "forge" {
            let bytes = crate::downloader::retry_transient(ctl, 2, || {
                self.engine.fetch_bytes(&self.forge_promotions, ctl)
            })?;
            let val: Value = serde_json::from_slice(&bytes).map_err(|e| {
                ApiError::new(ErrorCode::ProviderUnavailable, format!("Forge 版本清单解析失败：{e}"))
            })?;
            let promos = val.get("promos").cloned().unwrap_or(Value::Null);
            for key in [format!("{mc}-recommended"), format!("{mc}-latest")] {
                if let Some(v) = promos.get(&key).and_then(|v| v.as_str()) {
                    return Ok(v.to_string());
                }
            }
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("Forge 没有适配 {mc} 的构建"),
            ));
        }
        // NeoForge：版本号形如 21.4.100（MC 1.21.4）或 47.1.x（MC 1.20.1）。
        let prefix = if mc == "1.20.1" {
            "47.".to_string()
        } else {
            let parts: Vec<&str> = mc.split('.').collect();
            if parts.len() >= 3 {
                format!("{}.{}.", parts[1], parts[2])
            } else {
                return Err(ApiError::new(
                    ErrorCode::LoaderUnsupported,
                    format!("无法从 {mc} 推断 NeoForge 版本前缀"),
                ));
            }
        };
        let bytes = crate::downloader::retry_transient(ctl, 2, || {
            self.engine.fetch_bytes(&self.neoforge_versions, ctl)
        })?;
        let val: Value = serde_json::from_slice(&bytes).map_err(|e| {
            ApiError::new(ErrorCode::ProviderUnavailable, format!("NeoForge 版本清单解析失败：{e}"))
        })?;
        let arr = val
            .get("versions")
            .and_then(|v| v.as_array())
            .ok_or_else(|| ApiError::new(ErrorCode::ProviderUnavailable, "NeoForge 清单结构异常"))?;
        let mut versions: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|v| v.starts_with(&prefix))
            .map(|s| s.to_string())
            .collect();
        versions.sort_by(|a, b| compare_versions(a, b).unwrap_or(std::cmp::Ordering::Equal));
        versions.pop().ok_or_else(|| {
            ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("NeoForge 没有适配 {mc} 的构建"),
            )
        })
    }
}

/// 叠加层元数据（写入 versions/<overlayVersionId>/overlay.json）：
/// 记录本叠加层实际写进 mods/ 的 jar（相对 root 的路径），供卸载与换版本清理使用。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OverlayMeta {
    kind: String,
    overlay_id: String,
    target: String,
    /// 形如 "mods/OptiFine_1.20.1_HD_U_I6.jar"；vanilla standalone 叠加层为 None。
    #[serde(default)]
    mods_jar: Option<String>,
}

/// 百分号解码一次（不二次解码；非法序列原样保留）。
fn percent_decode_once(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn overlay_meta_path(root: &Path, overlay_version_id: &str) -> PathBuf {
    root.join("versions").join(overlay_version_id).join("overlay.json")
}

fn read_overlay_meta(root: &Path, overlay_version_id: &str) -> Option<OverlayMeta> {
    let text = fs::read_to_string(overlay_meta_path(root, overlay_version_id)).ok()?;
    serde_json::from_str::<OverlayMeta>(&text).ok()
}

/// 只删除叠加层元数据里记录过的 mods jar，不碰用户手动放进 mods/ 的文件。
fn remove_recorded_mods_jar(root: &Path, meta: &OverlayMeta) {
    let Some(rel) = meta.mods_jar.as_deref() else { return };
    // 防御：只允许删除 root/mods/ 下的文件，拒绝任何越界路径。
    let Ok(rel_path) = Path::new(rel).strip_prefix("mods") else { return };
    if rel_path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return;
    }
    let _ = fs::remove_file(root.join("mods").join(rel_path));
}

/// 装新叠加层前清理旧叠加层记录过的 mods jar（只清元数据记录过的，不动用户手动放置的 jar）。
fn cleanup_recorded_mods_jars(root: &Path, except_version_id: &str) {
    let versions_dir = root.join("versions");
    let Ok(entries) = fs::read_dir(&versions_dir) else { return };
    for e in entries.flatten() {
        let dir = e.path();
        if !dir.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if name == except_version_id {
            continue;
        }
        if let Some(meta) = read_overlay_meta(root, &name) {
            remove_recorded_mods_jar(root, &meta);
        }
    }
}

fn maven_coord_path(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 {
        return None;
    }
    let (g, a, v) = (parts[0], parts[1], parts[2]);
    let cls = parts.get(3).map(|c| format!("-{c}")).unwrap_or_default();
    Some(format!(
        "{}/{}/{}/{}-{}{}.jar",
        g.replace('.', "/"),
        a,
        v,
        a,
        v,
        cls
    ))
}

/// 为缺少哈希的 library 从同源 maven 的 `.sha1` sidecar 取哈希（仍属源方提供，不自行计算）。
fn fill_missing_hashes_from_maven(
    engine: &DownloadEngine,
    profile: &mut Value,
    ctl: &TaskCtl,
) -> Result<(), ApiError> {
    let Some(libs) = profile.get_mut("libraries").and_then(|l| l.as_array_mut()) else {
        return Ok(());
    };
    for lib in libs.iter_mut() {
        let has = lib
            .get("sha1")
            .and_then(|v| v.as_str())
            .map(|s| !s.is_empty())
            .unwrap_or(false)
            || lib
                .pointer("/downloads/artifact/sha1")
                .and_then(|v| v.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false);
        if has {
            continue;
        }
        let name = lib.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let Some(path) = maven_coord_path(&name) else { continue };
        let base = lib
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("https://libraries.minecraft.net/");
        let url = format!("{}{}", base.trim_end_matches('/').to_string() + "/", path);
        let sha1_url = format!("{url}.sha1");
        let sha_bytes = crate::downloader::retry_transient(ctl, 2, || {
            engine.fetch_bytes(&sha1_url, ctl)
        })
        .map_err(|e| {
            ApiError::new(
                ErrorCode::HashMismatch,
                format!("源方未提供哈希且 maven .sha1 获取失败（{name}）：{}", e.message),
            )
        })?;
        let sha = String::from_utf8_lossy(&sha_bytes)
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();
        if sha.len() != 40 {
            return Err(ApiError::new(
                ErrorCode::HashMismatch,
                format!("maven .sha1 内容格式异常：{name}"),
            ));
        }
        if let Some(obj) = lib.as_object_mut() {
            obj.insert("sha1".into(), Value::String(sha));
        }
    }
    Ok(())
}

fn parse_proxy_host_port(raw: &str) -> Option<(String, u16)> {
    let trimmed = raw.trim().trim_end_matches('/');
    let rest = trimmed.split_once("://").map(|(_, r)| r).unwrap_or(trimmed);
    let (host, port) = rest.rsplit_once(':')?;
    let host = host.trim_matches(|c| c == '[' || c == ']');
    let port: u16 = port.parse().ok()?;
    Some((host.to_string(), port))
}

fn list_dirs(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn rollback_new_dirs(versions_dir: &Path, before: &[String]) {
    for d in list_dirs(versions_dir) {
        if !before.contains(&d) && !d.starts_with(".tmp-") {
            let _ = fs::remove_dir_all(versions_dir.join(&d));
        }
    }
}

/// 运行加载器安装器（`java -jar installer --installClient <root>`），可取消、有超时。
fn run_installer_child(java: &Path, installer: &Path, root: &Path, ctl: &TaskCtl) -> Result<(), ApiError> {
    let started = Instant::now();
    let mut cmd = Command::new(java);
    // 系统代理：安装器自身（Java 网络栈）不读 HTTP(S)_PROXY 环境变量，需显式转成 JVM 属性。
    for (env_key, prop) in [("HTTPS_PROXY", "https"), ("https_proxy", "https"), ("HTTP_PROXY", "http"), ("http_proxy", "http")] {
        if let Ok(raw) = std::env::var(env_key) {
            if let Some((host, port)) = parse_proxy_host_port(&raw) {
                cmd.arg(format!("-D{prop}.proxyHost={host}"))
                    .arg(format!("-D{prop}.proxyPort={port}"));
                break;
            }
        }
    }
    let mut child = cmd
        .arg("-jar")
        .arg(installer)
        .arg("--installClient")
        .arg(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            ApiError::new(ErrorCode::DownloadFailed, format!("启动加载器安装器失败：{e}"))
        })?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                let mut err_text = String::new();
                if let Some(mut se) = child.stderr.take() {
                    use std::io::Read;
                    let _ = se.read_to_string(&mut err_text);
                }
                let tail: String = err_text.chars().rev().take(200).collect::<String>().chars().rev().collect();
                return Err(ApiError::new(
                    ErrorCode::DownloadFailed,
                    format!("加载器安装器退出码 {:?}", status.code()),
                )
                .with_detail(format!(
                    "安装器（本地）：执行失败，耗时 {:.1}s；输出尾部：{}",
                    started.elapsed().as_secs_f64(),
                    tail.trim().replace('\n', " ")
                )));
            }
            Ok(None) => {
                if let Err(e) = ctl.checkpoint() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e);
                }
                if started.elapsed() > INSTALLER_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ApiError::new(
                        ErrorCode::DownloadFailed,
                        "加载器安装器执行超时",
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(ApiError::new(
                    ErrorCode::DownloadFailed,
                    format!("等待加载器安装器失败：{e}"),
                ));
            }
        }
    }
}

// ============================== install_overlay ==============================

impl LoaderService {
    /// launcher/install_overlay(instanceId, { kind, overlayId })（1.3.1）。
    pub fn install_overlay(
        &self,
        instances: &Arc<InstanceManager>,
        launcher: &Launcher,
        tasks: &TaskManager,
        instance_id: &str,
        kind: &str,
        overlay_id: &str,
    ) -> Result<InstallOverlayOut, ApiError> {
        if kind != "optifine" && kind != "liteloader" {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("kind 取值非法：{kind}（应为 optifine | liteloader）"),
            ));
        }
        let parts: Vec<&str> = overlay_id.split(':').collect();
        if parts.len() != 3 || parts[0] != kind || parts[1].is_empty() || parts[2].is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("overlayId 形态不符：{overlay_id}（应为 kind:mcVersion:version 且与 kind 一致）"),
            ));
        }
        let (mc, ov_ver) = (parts[1].to_string(), parts[2].to_string());

        let record = instances.find(instance_id)?;
        if launcher.is_running(instance_id) || self.installer.is_busy(instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "实例正在运行或有安装任务进行中，无法安装叠加层",
            ));
        }

        // 同源校验：overlayId 必须来自（最近一次或当前缓存/实时查询的）list_overlays 返回。
        let (entries, _) = self.overlay_entries(kind, &mc)?;
        let Some(entry) = entries.iter().find(|e| e.overlay_id == overlay_id).cloned() else {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("overlayId {overlay_id} 不来自 list_overlays 的返回"),
            ));
        };

        let target = record.version_id.trim().to_string();
        if target.is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "实例尚未安装任何版本，无法安装叠加层",
            ));
        }
        let root = PathBuf::from(&record.dir_path);
        if !root.join("versions").join(&target).join(format!("{target}.json")).is_file() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("实例当前版本 {target} 不存在，无法叠加"),
            ));
        }
        // 目标版本的基础 MC 版本必须与 overlayId 的 mcVersion 一致。
        let base_mc = base_mc_version(&root, &target);
        if base_mc != mc {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "overlayId 的 mcVersion（{mc}）与实例当前版本的基础版本（{base_mc}）不一致"
                ),
            ));
        }
        let merged = self.verify_chain(&root, &target)?;
        let (loader, installed_loader_ver) = loader_of_merged(&merged, &target);

        // 叠加三规则。
        if kind == "liteloader"
            && compare_versions(&mc, LITELOADER_MAX_MC) == Some(std::cmp::Ordering::Greater)
        {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("LiteLoader 停更于 {LITELOADER_MAX_MC}，不支持 {mc}"),
            ));
        }
        if kind == "optifine" && (loader == "fabric" || loader == "quilt") {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("OptiFine 不能叠加在 {loader} 版本上（Fabric 侧对应 OptiFabric，不在本接口范围）"),
            ));
        }
        if kind == "optifine" && loader == "forge" {
            if let Some(ov_forge) = entry.forge_version.as_deref() {
                if !installed_loader_ver.is_empty() {
                    if let Some(std::cmp::Ordering::Less) =
                        compare_versions(ov_forge, &installed_loader_ver)
                    {
                        return Err(ApiError::new(
                            ErrorCode::LoaderUnsupported,
                            format!(
                                "OptiFine {} 要求 Forge {}，低于本机已装 Forge {}，拒绝叠加",
                                entry.version, ov_forge, installed_loader_ver
                            ),
                        )
                        .with_detail(format!(
                            "配套 Forge 版本：{}；本机已装 Forge 版本：{}（同一 MC {mc} 内比较）",
                            ov_forge, installed_loader_ver
                        )));
                    }
                }
            }
        }

        let new_version_id = match kind {
            "optifine" => format!("{target}-OptiFine_{ov_ver}"),
            _ => format!("{target}-LiteLoader_{ov_ver}"),
        };
        if !self.installer.try_mark_busy(instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "该实例已有安装任务进行中",
            ));
        }
        let svc = self.clone();
        let instances2 = instances.clone();
        let iid = instance_id.to_string();
        let vid = new_version_id.clone();
        let target2 = target.clone();
        let task_id = tasks.spawn(true, move |ctl| {
            let res = svc.run_overlay_install(
                &instances2,
                &root,
                &iid,
                &target2,
                &vid,
                &entry,
                &ctl,
            );
            svc.installer.unmark_busy(&iid);
            res
        });
        Ok(InstallOverlayOut {
            task_id,
            version_id: new_version_id,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn run_overlay_install(
        &self,
        _instances: &Arc<InstanceManager>,
        root: &Path,
        instance_id: &str,
        target: &str,
        new_version_id: &str,
        entry: &OverlayEntry,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        if entry.source == "builtin_static" {
            return Err(ApiError::new(
                ErrorCode::ProviderUnavailable,
                format!(
                    "{} 的下载直链只能从官网页面实时解析（链接带一次性凭据，不可自拼），内置静态表不含直链；请联网后重试或从官网手动下载",
                    entry.kind
                ),
            ));
        }
        let versions_dir = root.join("versions");
        fs::create_dir_all(&versions_dir)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("创建 versions/ 失败：{e}")))?;
        let tmp = versions_dir.join(format!(".tmp-overlay-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&tmp)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("创建临时目录失败：{e}")))?;
        let guard = DirGuard::new(tmp.clone());

        let jar_dest = tmp.join(&entry.file_name);
        // 4.6 规则 5 / 1.3.1 install_overlay (d)：源方不给哈希就不假装校验过，记录文件名与大小。
        crate::downloader::retry_transient(ctl, 2, || {
            self.engine.download_unverified(
                &entry.download_url,
                &jar_dest,
                entry.size_bytes.map(|s| s as u64),
                ctl,
            )
        })?;
        let size = fs::metadata(&jar_dest).map(|m| m.len()).unwrap_or(0);
        self.logs.write(
            LogType::App,
            &format!(
                "install_overlay：{} 该源未提供哈希，仅记录文件大小供事后核对（{}，{} 字节）",
                entry.overlay_id, entry.file_name, size
            ),
        );

        // 目标版本的加载器类型决定 OptiFine 的加载路径：
        // - vanilla：standalone，OptiFine jar 作为版本主 jar（versions/<newId>/<newId>.jar），不写 mods/；
        // - forge / neoforge（1.13+ 走 modlauncher）：OptiFine 只以模组形式放 mods/，
        //   版本主 jar 复制目标版本的主 jar，版本 JSON 不声明 OptiFine library / tweaker / -Dfml 参数，
        //   避免同一份 OptiFine 既在 classpath 又作为模组被加载两次。
        let merged_target = self.verify_chain(root, target)?;
        let (target_loader, _) = loader_of_merged(&merged_target, target);
        let mod_based = entry.kind == "optifine"
            && (target_loader == "forge" || target_loader == "neoforge");
        let main_jar = tmp.join(format!("{new_version_id}.jar"));
        let mods_jar_rel: Option<String> = if mod_based {
            let target_jar = versions_dir.join(target).join(format!("{target}.jar"));
            if !target_jar.is_file() {
                return Err(ApiError::new(
                    ErrorCode::DownloadFailed,
                    format!(
                        "目标版本主 jar 缺失：versions/{target}/{target}.jar，无法生成叠加层"
                    ),
                ));
            }
            fs::copy(&target_jar, &main_jar)
                .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("复制目标主 jar 失败：{e}")))?;
            // 换版本前先清掉旧叠加层记录过的 mods jar（用户手动放的 jar 不碰），
            // 避免 mods/ 同时存在两个 OptiFine 导致 Forge 启动报模组重复。
            cleanup_recorded_mods_jars(root, new_version_id);
            let mods = root.join("mods");
            fs::create_dir_all(&mods)
                .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("创建 mods/ 失败：{e}")))?;
            fs::copy(&jar_dest, mods.join(&entry.file_name))
                .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("写入 mods/ 失败：{e}")))?;
            let _ = fs::remove_file(&jar_dest);
            Some(format!("mods/{}", entry.file_name))
        } else {
            fs::rename(&jar_dest, &main_jar)
                .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("重命名叠加层 jar 失败：{e}")))?;
            None
        };

        // 记录本叠加层写进 mods/ 的 jar，卸载/换版本时只按记录清理。
        let meta = OverlayMeta {
            kind: entry.kind.clone(),
            overlay_id: entry.overlay_id.clone(),
            target: target.to_string(),
            mods_jar: mods_jar_rel,
        };
        fs::write(
            tmp.join("overlay.json"),
            serde_json::to_string_pretty(&meta).map_err(|e| {
                ApiError::new(ErrorCode::DiskFull, format!("叠加层元数据序列化失败：{e}"))
            })?,
        )
        .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("叠加层元数据写盘失败：{e}")))?;

        let json_path = tmp.join(format!("{new_version_id}.json"));
        let overlay_json = json!({
            "id": new_version_id,
            "type": "release",
            "inheritsFrom": target,
            "libraries": [],
        });
        let text = serde_json::to_string_pretty(&overlay_json)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("叠加层 JSON 序列化失败：{e}")))?;
        fs::write(&json_path, text)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("叠加层 JSON 写盘失败：{e}")))?;

        // 提交：tmp → versions/<newVersionId>/（已存在旧目录时先清掉，只动这一个目录）。
        let final_dir = versions_dir.join(new_version_id);
        if final_dir.exists() {
            fs::remove_dir_all(&final_dir).map_err(|e| {
                ApiError::new(ErrorCode::DiskFull, format!("清理旧叠加层目录失败：{e}"))
            })?;
        }
        fs::rename(&tmp, &final_dir)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("提交叠加层目录失败：{e}")))?;
        guard.commit();

        self.logs.write(
            LogType::App,
            &format!(
                "install_overlay 完成：instance={instance_id} target={target} version={new_version_id}"
            ),
        );
        Ok(json!({ "instanceId": instance_id, "versionId": new_version_id }))
    }

    /// 清理叠加层（卸载）：删除 versions/<overlayVersionId>/，并按 overlay.json 记录删除
    /// 该叠加层写进 mods/ 的 jar；原版本目录一个字节不动，用户手动放进 mods/ 的 jar 不动。
    /// 文档未定义卸载命令，作为核心内部能力提供给后续命令与测试使用。
    pub fn remove_overlay_version(root: &Path, overlay_version_id: &str) -> Result<(), ApiError> {
        if !overlay_version_id.contains("-OptiFine_")
            && !overlay_version_id.contains("-LiteLoader_")
        {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "只允许移除叠加层生成的版本目录",
            ));
        }
        if let Some(meta) = read_overlay_meta(root, overlay_version_id) {
            remove_recorded_mods_jar(root, &meta);
        }
        let dir = root.join("versions").join(overlay_version_id);
        if dir.is_dir() {
            fs::remove_dir_all(&dir).map_err(|e| {
                ApiError::new(ErrorCode::DiskFull, format!("移除叠加层目录失败：{e}"))
            })?;
        }
        Ok(())
    }
}

/// 目录守卫：未 commit 时 Drop 删除临时目录（取消/失败不留半成品）。
struct DirGuard {
    path: PathBuf,
    committed: bool,
}

impl DirGuard {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            committed: false,
        }
    }
    fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for DirGuard {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// 从版本目录沿 inheritsFrom 追到最底层，返回基础 MC 版本号。
pub fn base_mc_version(root: &Path, version_id: &str) -> String {
    let mut cur = version_id.to_string();
    for _ in 0..16 {
        let path = root
            .join("versions")
            .join(&cur)
            .join(format!("{cur}.json"));
        let Ok(text) = fs::read_to_string(&path) else { break };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { break };
        let parent = v
            .get("inheritsFrom")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if parent.is_empty() {
            break;
        }
        cur = parent;
    }
    cur
}

/// 从合并后的版本 JSON 判断 loaderType 与已装加载器版本。
pub fn loader_of_merged(merged: &Value, version_id: &str) -> (String, String) {
    let main_class = merged.get("mainClass").and_then(|v| v.as_str()).unwrap_or("");
    let libs: Vec<String> = merged
        .get("libraries")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|l| l.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let loader = detect_loader(main_class, version_id, &libs);
    let mut ver = detect_loader_version(&loader, version_id);
    if ver.is_empty() {
        // 兜底：从 libraries 里取加载器库版本（如 net.minecraftforge:forge:1.20.1-47.3.0）。
        for name in &libs {
            let parts: Vec<&str> = name.split(':').collect();
            if parts.len() >= 3 && parts[1].contains(loader.as_str()) {
                ver = parts[2].split('-').last().unwrap_or("").to_string();
                break;
            }
        }
    }
    (loader, ver)
}

/// 读版本目录 JSON（未合并），返回 (mainClass, libraries 名称数组)。
pub fn read_version_raw(root: &Path, version_id: &str) -> Option<Value> {
    let p = root
        .join("versions")
        .join(version_id)
        .join(format!("{version_id}.json"));
    let text = fs::read_to_string(p).ok()?;
    serde_json::from_str(&text).ok()
}

// 本模块测试依赖 POSIX shell 脚本模拟 java，Windows runner 上不编译这些用例。
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::authorize::{DirAuthorizer, DirMode, DirPurpose};
    use crate::install::{sha1_hex, VersionInfo};
    use crate::instance::CreateParams;
    use crate::java::JavaService;
    use crate::task::TaskEvent;
    use crate::testutil::TestDir;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    const CONCURRENCY: usize = 4;

    type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;

    struct FakeServer {
        addr: String,
        files: Files,
        hits: Arc<Mutex<Vec<String>>>,
    }

    impl FakeServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap().to_string();
            let files: Files = Arc::new(Mutex::new(HashMap::new()));
            let files2 = files.clone();
            let hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
            let hits2 = hits.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let files = files2.clone();
                    let hits = hits2.clone();
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        let path = path.split('?').next().unwrap_or("/");
                        let path = path.trim_start_matches('/');
                        hits.lock().unwrap().push(path.to_string());
                        let body = files.lock().unwrap().get(path).cloned();
                        let (status, data) = match body {
                            Some(d) => ("200 OK", d),
                            None => ("404 Not Found", b"not found".to_vec()),
                        };
                        let head = format!(
                            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(&data);
                    });
                }
            });
            Self { addr, files, hits }
        }
        fn base(&self) -> String {
            format!("http://{}", self.addr)
        }
        fn hits(&self) -> Vec<String> {
            self.hits.lock().unwrap().clone()
        }
        fn put(&self, path: &str, data: &[u8]) {
            self.files
                .lock()
                .unwrap()
                .insert(path.trim_start_matches('/').to_string(), data.to_vec());
        }
    }

    fn body(n: usize, seed: u8) -> Vec<u8> {
        (0..n)
            .map(|i| (i as u8).wrapping_mul(37).wrapping_add(seed))
            .collect()
    }

    fn publish_mini_version(server: &FakeServer, id: &str) -> Value {
        let base = server.base();
        let client = body(2000, 1);
        server.put("/files/client.jar", &client);
        let lib = body(1000, 2);
        server.put("/libs/g/a/1.0/a-1.0.jar", &lib);
        let a1 = body(300, 3);
        let h1 = sha1_hex(&a1);
        server.put(&format!("/assets/{}/{}", &h1[..2], h1), &a1);
        let index = serde_json::to_vec(&json!({
            "objects": { "a.txt": {"hash": h1, "size": a1.len()} }
        }))
        .unwrap();
        server.put("/indexes/mini.json", &index);
        let vj = json!({
            "id": id,
            "type": "release",
            "mainClass": "net.minecraft.client.Main",
            "minecraftArguments": "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory}",
            "javaVersion": {"majorVersion": 21},
            "downloads": {"client": {
                "url": format!("{base}/files/client.jar"),
                "sha1": sha1_hex(&client),
                "size": client.len(),
            }},
            "libraries": [{
                "name": "g:a:1.0",
                "downloads": {"artifact": {
                    "path": "g/a/1.0/a-1.0.jar",
                    "url": format!("{base}/libs/g/a/1.0/a-1.0.jar"),
                    "sha1": sha1_hex(&lib),
                    "size": lib.len(),
                }}
            }],
            "assetIndex": {
                "id": "mini",
                "url": format!("{base}/indexes/mini.json"),
                "sha1": sha1_hex(&index),
                "size": index.len(),
            }
        });
        let bytes = serde_json::to_vec(&vj).unwrap();
        server.put(&format!("/versions/{id}.json"), &bytes);
        json!({
            "id": id,
            "type": "release",
            "url": format!("{base}/versions/{id}.json"),
            "sha1": sha1_hex(&bytes),
            "releaseTime": "2020-01-01T00:00:00+00:00",
        })
    }

    fn publish_manifest(server: &FakeServer, entries: Vec<Value>) {
        let manifest = serde_json::to_vec(&json!({ "versions": entries })).unwrap();
        server.put("/manifest.json", &manifest);
    }

    /// 假 java：forge 安装器模式（写一个版本目录）或失败模式。
    fn fake_installer_java(dir: &Path, fail: bool, version_id: &str, mc: &str) -> PathBuf {
        let path = dir.join("fake-java");
        let script = if fail {
            "#!/bin/sh\necho boom >&2\nexit 3\n".to_string()
        } else {
            format!(
                "#!/bin/sh\nroot=\"\"\nprev=\"\"\nfor a in \"$@\"; do\n  if [ \"$prev\" = \"--installClient\" ]; then root=\"$a\"; fi\n  prev=\"$a\"\ndone\nmkdir -p \"$root/versions/{vid}\"\nprintf '{{\"id\":\"{vid}\",\"inheritsFrom\":\"{mc}\",\"mainClass\":\"net.minecraftforge.bootstrap.ForgeBootstrap\",\"libraries\":[]}}' > \"$root/versions/{vid}/{vid}.json\"\nexit 0\n",
                vid = version_id,
                mc = mc
            )
        };
        fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    struct H {
        _cfg: TestDir,
        _cache: TestDir,
        _data: TestDir,
        _log: TestDir,
        root: TestDir,
        instances: Arc<InstanceManager>,
        installer: VersionInstaller,
        loaders: LoaderService,
        launcher: Launcher,
        tasks: TaskManager,
        rx: mpsc::Receiver<TaskEvent>,
        instance_id: String,
    }

    fn harness(server: &FakeServer, fake_java: Option<PathBuf>) -> H {
        let base = server.base();
        let cfg = TestDir::new("ld-cfg");
        let cache = TestDir::new("ld-cache");
        let data = TestDir::new("ld-data");
        let log = TestDir::new("ld-log");
        let root = TestDir::new("ld-root");
        let logs = Arc::new(Logs::init(log.path().to_path_buf()).unwrap());
        let versions = Arc::new(VersionListService::new(
            cache.path().to_path_buf(),
            format!("{base}/manifest.json"),
        ));
        let engine = DownloadEngine::official_only(CONCURRENCY).allow_host("127.0.0.1");
        let installer = VersionInstaller::new(engine.clone(), versions.clone(), logs.clone())
            .with_assets_base(&format!("{base}/assets"));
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
        let loaders = LoaderService::new(engine, installer.clone(), versions, logs.clone())
            .with_upstreams(
                &format!("{base}/fabric"),
                &format!("{base}/quilt"),
                &format!("{base}/forge-maven"),
                &format!("{base}/forge-promotions.json"),
                &format!("{base}/neoforge-maven"),
                &format!("{base}/neoforge-versions.json"),
                &format!("{base}/optifine/downloads"),
                &format!("{base}/optifine/mirror.json"),
            )
            .with_java_lookup(move |_| fake_java.clone());
        let instances = Arc::new(InstanceManager::load(cfg.path().to_path_buf()).unwrap());
        let authorizer = DirAuthorizer::new();
        let dir_id = authorizer
            .pick(DirPurpose::GameRoot, DirMode::ReadWrite, root.path())
            .unwrap()
            .dir_id;
        let instance_id = instances
            .create(
                &authorizer,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "t".into(),
                    dir_id,
                    storage_mode: "shared".into(),
                    version_id: None,
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap();
        let tasks = TaskManager::new();
        let (tx, rx) = mpsc::channel();
        tasks.set_emitter(move |evt| {
            let _ = tx.send(evt.clone());
        });
        H {
            _cfg: cfg,
            _cache: cache,
            _data: data,
            _log: log,
            root,
            instances,
            installer,
            loaders,
            launcher,
            tasks,
            rx,
            instance_id,
        }
    }

    fn wait_done(rx: &mpsc::Receiver<TaskEvent>, id: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(TaskEvent::Done(d)) if d.task_id == id => return d.result,
                Ok(TaskEvent::Error(e)) if e.task_id == id => {
                    panic!("task:error: {} {}", e.code, e.message)
                }
                Ok(_) => continue,
                Err(_) if Instant::now() > deadline => panic!("等待 task:done 超时"),
                Err(_) => continue,
            }
        }
    }

    fn wait_error(rx: &mpsc::Receiver<TaskEvent>, id: &str) -> (String, String) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(TaskEvent::Error(e)) if e.task_id == id => return (e.code, e.message),
                Ok(TaskEvent::Done(_)) => panic!("期望 task:error，却收到 task:done"),
                Ok(_) => continue,
                Err(_) if Instant::now() > deadline => panic!("等待 task:error 超时"),
                Err(_) => continue,
            }
        }
    }

    fn wait_cancelled(rx: &mpsc::Receiver<TaskEvent>, id: &str) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(TaskEvent::Cancelled(c)) if c.task_id == id => return,
                Ok(_) => continue,
                Err(_) if Instant::now() > deadline => panic!("等待 task:cancelled 超时"),
                Err(_) => continue,
            }
        }
    }

    fn dir_entries(p: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(p)
            .map(|it| {
                it.flatten()
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    fn tree_hashes(dir: &Path) -> Vec<(String, String)> {
        let mut out = Vec::new();
        fn walk(base: &Path, cur: &Path, out: &mut Vec<(String, String)>) {
            let Ok(it) = fs::read_dir(cur) else { return };
            for e in it.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(base, &p, out);
                } else if let Ok(bytes) = fs::read(&p) {
                    let rel = p.strip_prefix(base).unwrap().to_string_lossy().to_string();
                    out.push((rel, sha1_hex(&bytes)));
                }
            }
        }
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    #[test]
    fn parse_optifine_page_uses_href_verbatim_and_flags_preview_and_forge() {
        let html = r#"
          <tr><td>1.21.4</td><td><a href="adloadx?f=OptiFine_1.21.4_HD_U_J3.jar&x=8d83">Download</a></td><td>Forge 54.1.0</td></tr>
          <tr><td>1.21.4 preview</td><td><a href="https://optifine.net/adloadx?f=OptiFine_1.21.4_HD_U_J4_pre1.jar&x=aaaa">Download</a></td></tr>
        "#;
        let entries = parse_optifine_page(html, "https://optifine.net");
        assert_eq!(entries.len(), 2);
        let j3 = entries.iter().find(|e| e.version == "HD_U_J3").unwrap();
        assert_eq!(j3.overlay_id, "optifine:1.21.4:HD_U_J3");
        assert!(j3.download_url.contains("&x=8d83"), "href 必须整串保留 x= 凭据");
        assert_eq!(j3.channel, "release");
        assert_eq!(j3.forge_version.as_deref(), Some("54.1.0"));
        let pre = entries.iter().find(|e| e.version == "HD_U_J4_pre1").unwrap();
        assert_eq!(pre.channel, "preview");
        assert!(pre.download_url.starts_with("https://optifine.net/adloadx"));
    }

    #[test]
    fn list_overlays_offline_falls_back_to_builtin_static() {
        let server = FakeServer::start();
        let h = harness(&server, None);
        let out = h.loaders.list_overlays("optifine", "1.21.4", None, None).unwrap();
        assert!(!out.parse_ok);
        assert!(!out.overlays.is_empty());
        assert_eq!(out.overlays[0].source, "builtin_static");
        assert_eq!(out.overlays[0].overlay_id, "optifine:1.21.4:HD_U_J3");

        let ll = h.loaders.list_overlays("liteloader", "1.12.2", None, None).unwrap();
        assert!(!ll.parse_ok);
        assert_eq!(ll.overlays[0].source, "builtin_static");
        assert_eq!(ll.overlays[0].overlay_id, "liteloader:1.12.2:1.12.2");
        let none = h.loaders.list_overlays("liteloader", "1.21.4", None, None).unwrap();
        assert!(none.overlays.is_empty());
    }

    #[test]
    fn list_overlays_optifine_realtime_parse_ok() {
        let server = FakeServer::start();
        server.put(
            "/optifine/downloads",
            br#"<a href="adloadx?f=OptiFine_1.21.4_HD_U_J3.jar&x=8d83">Download</a><span>Forge 54.1.0</span>"#,
        );
        let h = harness(&server, None);
        let out = h.loaders.list_overlays("optifine", "1.21.4", None, None).unwrap();
        assert!(out.parse_ok);
        assert_eq!(out.overlays[0].source, "optifine_site");
        assert_eq!(out.overlays[0].channel, "release");
    }

    #[test]
    fn install_fabric_writes_profile_and_is_idempotent() {
        let server = FakeServer::start();
        let entry = publish_mini_version(&server, "1.21.4");
        publish_manifest(&server, vec![entry]);
        let base = server.base();
        server.put(
            "/fabric/versions/loader/1.21.4",
            br#"[{"loader":{"version":"0.16.9","stable":true}}]"#,
        );
        let loader_lib = body(700, 9);
        server.put("/fabric/fabric-loader.jar", &loader_lib);
        let profile = json!({
            "id": "fabric-loader-0.16.9-1.21.4",
            "inheritsFrom": "1.21.4",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{
                "name": "net.fabricmc:fabric-loader:0.16.9",
                "downloads": {"artifact": {
                    "path": "net/fabricmc/fabric-loader/0.16.9/fabric-loader-0.16.9.jar",
                    "url": format!("{base}/fabric/fabric-loader.jar"),
                    "sha1": sha1_hex(&loader_lib),
                    "size": loader_lib.len(),
                }}
            }]
        });
        server.put(
            "/fabric/versions/loader/1.21.4/0.16.9/profile/json",
            &serde_json::to_vec(&profile).unwrap(),
        );
        let h = harness(&server, None);
        let info = VersionInfo {
            version_id: "1.21.4".into(),
            loader_type: "fabric".into(),
            loader_version: String::new(),
        };
        let task = h
            .loaders
            .install_version(&h.instances, &h.launcher, &h.tasks, &h.instance_id, &info)
            .unwrap();
        let done = wait_done(&h.rx, &task);
        assert_eq!(done["versionId"], "fabric-loader-0.16.9-1.21.4");
        let rec = h.instances.find(&h.instance_id).unwrap();
        assert_eq!(rec.loader_type, "fabric");
        assert_eq!(rec.version_id, "fabric-loader-0.16.9-1.21.4");
        // 再装一次：幂等，不产生第二个目录。
        let task2 = h
            .loaders
            .install_version(&h.instances, &h.launcher, &h.tasks, &h.instance_id, &info)
            .unwrap();
        wait_done(&h.rx, &task2);
        let dirs: Vec<String> = dir_entries(&h.root.path().join("versions"))
            .into_iter()
            .filter(|d| d.starts_with("fabric-loader"))
            .collect();
        assert_eq!(dirs, vec!["fabric-loader-0.16.9-1.21.4".to_string()]);
    }

    #[test]
    fn install_forge_success_and_failure_rolls_back() {
        let server = FakeServer::start();
        let entry = publish_mini_version(&server, "1.20.1");
        publish_manifest(&server, vec![entry]);
        let installer_bytes = b"fake-installer-jar".to_vec();
        server.put(
            "/forge-maven/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar",
            &installer_bytes,
        );
        server.put(
            "/forge-maven/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar.sha1",
            format!("{}  forge-installer.jar", sha1_hex(&installer_bytes)).as_bytes(),
        );
        let tmp = TestDir::new("ld-java");
        let ok_java = fake_installer_java(&tmp.path(), false, "1.20.1-forge-47.3.0", "1.20.1");
        let h = harness(&server, Some(ok_java));
        let info = VersionInfo {
            version_id: "1.20.1".into(),
            loader_type: "forge".into(),
            loader_version: "47.3.0".into(),
        };
        let task = h
            .loaders
            .install_version(&h.instances, &h.launcher, &h.tasks, &h.instance_id, &info)
            .unwrap();
        let done = wait_done(&h.rx, &task);
        assert_eq!(done["versionId"], "1.20.1-forge-47.3.0");
        assert_eq!(h.instances.find(&h.instance_id).unwrap().loader_type, "forge");
        // 防静默降级：本次安装必须真实请求过官方 maven 的 installer 与 .sha1
        let hits = server.hits();
        assert!(
            hits.iter().any(|p| p.ends_with("forge-1.20.1-47.3.0-installer.jar")),
            "必须真实请求过 Forge installer：{hits:?}"
        );
        assert!(
            hits.iter().any(|p| p.ends_with("forge-1.20.1-47.3.0-installer.jar.sha1")),
            "必须真实请求过 installer 的 .sha1：{hits:?}"
        );

        // 失败回滚：fake java 退出 3 → 本次新建的版本目录被清掉。
        let h2 = harness(&server, Some(fake_installer_java(&tmp.path(), true, "", "")));
        let task2 = h2
            .loaders
            .install_version(&h2.instances, &h2.launcher, &h2.tasks, &h2.instance_id, &info)
            .unwrap();
        let (code, _) = wait_error(&h2.rx, &task2);
        assert_eq!(code, "DOWNLOAD_FAILED");
        let left: Vec<String> = dir_entries(&h2.root.path().join("versions"))
            .into_iter()
            .filter(|d| d.contains("forge") || d.starts_with(".loader-tmp"))
            .collect();
        assert!(left.is_empty(), "失败回滚不完整：{left:?}");
    }

    #[test]
    fn install_neoforge_rejects_mc_before_1_20_1() {
        let server = FakeServer::start();
        let h = harness(&server, None);
        let info = VersionInfo {
            version_id: "1.19.4".into(),
            loader_type: "neoforge".into(),
            loader_version: String::new(),
        };
        let err = h
            .loaders
            .install_version(&h.instances, &h.launcher, &h.tasks, &h.instance_id, &info)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::LoaderUnsupported);
        assert!(err.message.contains("1.20.1"));
    }

    fn optifine_page_for(server: &FakeServer, mc: &str, ver: &str, forge: Option<&str>) {
        let base = server.base();
        let href = format!("{base}/optifine/dl?f=OptiFine_{mc}_{ver}.jar&x=8d83");
        let forge_html = forge.map(|f| format!("<span>Forge {f}</span>")).unwrap_or_default();
        let html = format!(r#"<a href="{href}">Download</a>{forge_html}"#);
        server.put("/optifine/downloads", html.as_bytes());
        server.put("/optifine/dl", &body(900, 5));
    }

    #[test]
    fn install_overlay_creates_version_and_original_untouched() {
        let server = FakeServer::start();
        let entry = publish_mini_version(&server, "1.21.4");
        publish_manifest(&server, vec![entry]);
        optifine_page_for(&server, "1.21.4", "HD_U_J3", None);
        let h = harness(&server, None);
        // 先装原版
        let task = h
            .installer
            .install_version(
                &h.instances,
                &h.launcher,
                &h.tasks,
                &h.instance_id,
                &VersionInfo {
                    version_id: "1.21.4".into(),
                    loader_type: "vanilla".into(),
                    loader_version: String::new(),
                },
            )
            .unwrap();
        wait_done(&h.rx, &task);
        let orig_dir = h.root.path().join("versions").join("1.21.4");
        let before = tree_hashes(&orig_dir);

        let list = h.loaders.list_overlays("optifine", "1.21.4", None, None).unwrap();
        assert!(list.parse_ok);
        let ov_id = list.overlays[0].overlay_id.clone();
        let out = h
            .loaders
            .install_overlay(&h.instances, &h.launcher, &h.tasks, &h.instance_id, "optifine", &ov_id)
            .unwrap();
        assert_eq!(out.version_id, "1.21.4-OptiFine_HD_U_J3");
        let done = wait_done(&h.rx, &out.task_id);
        assert_eq!(done["versionId"], "1.21.4-OptiFine_HD_U_J3");
        let new_dir = h.root.path().join("versions").join(&out.version_id);
        assert!(new_dir.join("1.21.4-OptiFine_HD_U_J3.jar").is_file());
        let vj: Value =
            serde_json::from_str(&fs::read_to_string(new_dir.join("1.21.4-OptiFine_HD_U_J3.json")).unwrap())
                .unwrap();
        assert_eq!(vj["inheritsFrom"], "1.21.4");
        // 安装叠加层不改用户当前选择（1.3.1 (e)）
        assert_eq!(h.instances.find(&h.instance_id).unwrap().version_id, "1.21.4");
        assert_eq!(tree_hashes(&orig_dir), before, "原版本目录必须一个字节不动");
        // 卸载叠加层：只删叠加层目录，原版本仍不动。
        LoaderService::remove_overlay_version(&h.root.path(), &out.version_id).unwrap();
        assert!(!new_dir.exists());
        assert_eq!(tree_hashes(&orig_dir), before);
    }

    fn craft_version(root: &Path, id: &str, json: Value) {
        let d = root.join("versions").join(id);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(format!("{id}.json")), serde_json::to_vec(&json).unwrap()).unwrap();
    }

    #[test]
    fn install_overlay_forge_mismatch_rejected_with_both_versions() {
        let server = FakeServer::start();
        optifine_page_for(&server, "1.20.1", "HD_U_I6", Some("47.1.0"));
        let h = harness(&server, None);
        craft_version(
            &h.root.path(),
            "1.20.1",
            json!({"id": "1.20.1", "type": "release", "mainClass": "net.minecraft.client.Main"}),
        );
        craft_version(
            &h.root.path(),
            "1.20.1-forge-47.3.0",
            json!({
                "id": "1.20.1-forge-47.3.0",
                "inheritsFrom": "1.20.1",
                "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
                "libraries": [{"name": "net.minecraftforge:forge:1.20.1-47.3.0"}]
            }),
        );
        h.instances
            .set_version_with_loader(&h.instance_id, "1.20.1-forge-47.3.0", Some("forge"))
            .unwrap();
        let list = h.loaders.list_overlays("optifine", "1.20.1", None, None).unwrap();
        let ov_id = list.overlays[0].overlay_id.clone();
        let err = h
            .loaders
            .install_overlay(&h.instances, &h.launcher, &h.tasks, &h.instance_id, "optifine", &ov_id)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::LoaderUnsupported);
        assert!(err.message.contains("47.1.0"), "message 需含配套版本：{}", err.message);
        assert!(err.message.contains("47.3.0"), "message 需含已装版本：{}", err.message);
    }

    #[test]
    fn install_overlay_on_fabric_rejected_and_kind_mismatch_invalid() {
        let server = FakeServer::start();
        optifine_page_for(&server, "1.21.4", "HD_U_J3", None);
        let h = harness(&server, None);
        craft_version(
            &h.root.path(),
            "1.21.4",
            json!({"id": "1.21.4", "type": "release", "mainClass": "net.minecraft.client.Main"}),
        );
        craft_version(
            &h.root.path(),
            "fabric-loader-0.16.9-1.21.4",
            json!({
                "id": "fabric-loader-0.16.9-1.21.4",
                "inheritsFrom": "1.21.4",
                "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.9"}]
            }),
        );
        h.instances
            .set_version_with_loader(&h.instance_id, "fabric-loader-0.16.9-1.21.4", Some("fabric"))
            .unwrap();
        let list = h.loaders.list_overlays("optifine", "1.21.4", None, None).unwrap();
        let ov_id = list.overlays[0].overlay_id.clone();
        let err = h
            .loaders
            .install_overlay(&h.instances, &h.launcher, &h.tasks, &h.instance_id, "optifine", &ov_id)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::LoaderUnsupported);
        let err2 = h
            .loaders
            .install_overlay(
                &h.instances,
                &h.launcher,
                &h.tasks,
                &h.instance_id,
                "optifine",
                "liteloader:1.21.4:1.21.4",
            )
            .unwrap_err();
        assert_eq!(err2.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn install_overlay_cancel_leaves_no_residual() {
        let server = FakeServer::start();
        let base = server.base();
        // 慢速下载：指向一个每次写 512 字节、间隔 20ms 的慢路由不可行（fake server 为一次性响应），
        // 改为让响应体足够大（2MB）并在任务启动后立即取消，断言不留下 tmp/叠加层目录。
        let big = vec![0x5au8; 2 * 1024 * 1024];
        let href = format!("{base}/optifine/slow?f=OptiFine_1.21.4_HD_U_J9.jar&x=abcd");
        let html = format!(r#"<a href="{href}">Download</a>"#);
        server.put("/optifine/downloads", html.as_bytes());
        server.put("/optifine/slow", &big);
        let h = harness(&server, None);
        craft_version(
            &h.root.path(),
            "1.21.4",
            json!({"id": "1.21.4", "type": "release", "mainClass": "net.minecraft.client.Main"}),
        );
        h.instances.set_version(&h.instance_id, "1.21.4").unwrap();
        let list = h.loaders.list_overlays("optifine", "1.21.4", None, None).unwrap();
        let ov_id = list.overlays[0].overlay_id.clone();
        let out = h
            .loaders
            .install_overlay(&h.instances, &h.launcher, &h.tasks, &h.instance_id, "optifine", &ov_id)
            .unwrap();
        // 立即取消（下载尚未完成）；即使已完成，也不允许留下半成品目录。
        let _ = h.tasks.cancel(&out.task_id, true);
        wait_cancelled(&h.rx, &out.task_id);
        let versions = dir_entries(&h.root.path().join("versions"));
        assert!(
            versions.iter().all(|d| !d.contains("OptiFine") && !d.starts_with(".tmp-overlay")),
            "取消后仍有残留：{versions:?}"
        );
    }

    #[test]
    fn install_overlay_on_forge_puts_optifine_only_in_mods() {
        let server = FakeServer::start();
        optifine_page_for(&server, "1.20.1", "HD_U_I6", Some("47.3.0"));
        let h = harness(&server, None);
        craft_version(
            &h.root.path(),
            "1.20.1",
            json!({"id": "1.20.1", "type": "release", "mainClass": "net.minecraft.client.Main"}),
        );
        craft_version(
            &h.root.path(),
            "1.20.1-forge-47.3.0",
            json!({
                "id": "1.20.1-forge-47.3.0",
                "inheritsFrom": "1.20.1",
                "mainClass": "net.minecraftforge.bootstrap.ForgeBootstrap",
                "libraries": []
            }),
        );
        // 目标版本主 jar（模拟 Forge 版本目录里的主 jar）
        let forge_jar = h.root.path().join("versions/1.20.1-forge-47.3.0/1.20.1-forge-47.3.0.jar");
        fs::write(&forge_jar, b"forge-main-jar-bytes").unwrap();
        h.instances
            .set_version_with_loader(&h.instance_id, "1.20.1-forge-47.3.0", Some("forge"))
            .unwrap();

        let list = h.loaders.list_overlays("optifine", "1.20.1", None, None).unwrap();
        let ov_id = list.overlays[0].overlay_id.clone();
        let out = h
            .loaders
            .install_overlay(&h.instances, &h.launcher, &h.tasks, &h.instance_id, "optifine", &ov_id)
            .unwrap();
        wait_done(&h.rx, &out.task_id);
        let new_dir = h.root.path().join("versions").join(&out.version_id);
        // 1) OptiFine jar 只在 mods/，不在版本主 jar 位置
        let mods_jar = h.root.path().join("mods").join("OptiFine_1.20.1_HD_U_I6.jar");
        assert!(mods_jar.is_file(), "OptiFine 应复制到 mods/");
        assert_eq!(fs::read(&mods_jar).unwrap(), body(900, 5));
        let main_jar = new_dir.join(format!("{}.jar", out.version_id));
        assert_eq!(
            fs::read(&main_jar).unwrap(),
            b"forge-main-jar-bytes",
            "Forge 目标下版本主 jar 必须是目标版本主 jar，而不是 OptiFine jar"
        );
        // 2) 版本 JSON 只有 inheritsFrom + 空 libraries，不含 tweaker / -Dfml 参数
        let vj_text = fs::read_to_string(new_dir.join(format!("{}.json", out.version_id))).unwrap();
        let vj: Value = serde_json::from_str(&vj_text).unwrap();
        assert_eq!(vj["inheritsFrom"], "1.20.1-forge-47.3.0");
        assert_eq!(vj["libraries"], json!([]));
        assert!(!vj_text.to_ascii_lowercase().contains("tweak"), "不应声明 OptiFine tweaker");
        assert!(!vj_text.to_ascii_lowercase().contains("fml"), "不应追加 -Dfml 参数");
    }

    #[test]
    fn optifine_parsed_url_keeps_full_x_credential() {
        // 内层 URL 百分号编码一次：解码后 &x= 完整，不能被 & 截断或二次编码
        let html_encoded = r#"<a href="http://adfoc.us/serve/?id=123&url=http%3A%2F%2Foptifine.net%2Fadloadx%3Ff%3DOptiFine_1.21.4_HD_U_J3.jar%26x%3D8d83ab">Download</a>"#;
        let e1 = parse_optifine_page(html_encoded, "http://optifine.net");
        assert_eq!(e1.len(), 1);
        assert_eq!(
            e1[0].download_url,
            "http://optifine.net/adloadx?f=OptiFine_1.21.4_HD_U_J3.jar&x=8d83ab"
        );
        let x = e1[0]
            .download_url
            .split_once("x=")
            .map(|(_, v)| v)
            .unwrap_or("");
        assert_eq!(x, "8d83ab", "x 凭据必须非空且完整：{}", e1[0].download_url);

        // 原文未编码形式同样整串保留
        let html_raw = r#"<a href="http://adfoc.us/serve/?id=1&url=http://optifine.net/adloadx?f=OptiFine_1.21.4_HD_U_J3.jar&x=8d83ab">Download</a>"#;
        let e2 = parse_optifine_page(html_raw, "http://optifine.net");
        assert_eq!(e2.len(), 1);
        assert_eq!(
            e2[0].download_url,
            "http://optifine.net/adloadx?f=OptiFine_1.21.4_HD_U_J3.jar&x=8d83ab"
        );
        assert!(e2[0].download_url.ends_with("&x=8d83ab"));
    }

    #[test]
    fn forge_optifine_reinstall_replaces_old_mods_jar_and_uninstall_cleans_recorded_only() {
        let server = FakeServer::start();
        let base = server.base();
        let html = format!(
            r#"<a href="{base}/optifine/dl?f=OptiFine_1.20.1_HD_U_I6.jar&x=1111">Download</a><span>Forge 47.3.0</span>
<a href="{base}/optifine/dl?f=OptiFine_1.20.1_HD_U_J3.jar&x=2222">Download</a><span>Forge 47.3.0</span>"#
        );
        server.put("/optifine/downloads", html.as_bytes());
        server.put("/optifine/dl", &body(900, 5));
        let h = harness(&server, None);
        craft_version(
            &h.root.path(),
            "1.20.1",
            json!({"id": "1.20.1", "type": "release", "mainClass": "net.minecraft.client.Main"}),
        );
        craft_version(
            &h.root.path(),
            "1.20.1-forge-47.3.0",
            json!({
                "id": "1.20.1-forge-47.3.0",
                "inheritsFrom": "1.20.1",
                "mainClass": "net.minecraftforge.bootstrap.ForgeBootstrap",
                "libraries": []
            }),
        );
        let forge_jar = h.root.path().join("versions/1.20.1-forge-47.3.0/1.20.1-forge-47.3.0.jar");
        fs::write(&forge_jar, b"forge-main-jar-bytes").unwrap();
        h.instances
            .set_version_with_loader(&h.instance_id, "1.20.1-forge-47.3.0", Some("forge"))
            .unwrap();

        // 用户手动放进 mods/ 的 jar，任何清理都不能动它
        let mods_dir = h.root.path().join("mods");
        fs::create_dir_all(&mods_dir).unwrap();
        let user_jar = mods_dir.join("UserMod.jar");
        fs::write(&user_jar, b"user-mod").unwrap();

        let list = h.loaders.list_overlays("optifine", "1.20.1", None, None).unwrap();
        let id_i6 = list
            .overlays
            .iter()
            .find(|o| o.overlay_id.contains("HD_U_I6"))
            .expect("缺少 I6 叠加层")
            .overlay_id
            .clone();
        let id_j3 = list
            .overlays
            .iter()
            .find(|o| o.overlay_id.contains("HD_U_J3"))
            .expect("缺少 J3 叠加层")
            .overlay_id
            .clone();

        // 先装 I6
        let out1 = h
            .loaders
            .install_overlay(&h.instances, &h.launcher, &h.tasks, &h.instance_id, "optifine", &id_i6)
            .unwrap();
        wait_done(&h.rx, &out1.task_id);
        assert!(mods_dir.join("OptiFine_1.20.1_HD_U_I6.jar").is_file());
        assert!(user_jar.is_file());

        // 再装 J3：旧 I6 jar 必须被清掉，mods/ 只剩一个 OptiFine jar
        let out2 = h
            .loaders
            .install_overlay(&h.instances, &h.launcher, &h.tasks, &h.instance_id, "optifine", &id_j3)
            .unwrap();
        wait_done(&h.rx, &out2.task_id);
        let optifine_jars: Vec<String> = fs::read_dir(&mods_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with("OptiFine_"))
            .collect();
        assert_eq!(
            optifine_jars.len(),
            1,
            "换版本后 mods/ 只应有一个 OptiFine jar：{optifine_jars:?}"
        );
        assert!(mods_dir.join("OptiFine_1.20.1_HD_U_J3.jar").is_file());
        assert!(!mods_dir.join("OptiFine_1.20.1_HD_U_I6.jar").exists());
        assert!(user_jar.is_file(), "用户手动放置的 jar 不应被清理");

        // 卸载叠加层：只删记录过的 jar，用户 jar 保留，版本目录删除
        LoaderService::remove_overlay_version(&h.root.path(), &out2.version_id).unwrap();
        assert!(!mods_dir.join("OptiFine_1.20.1_HD_U_J3.jar").exists());
        assert!(user_jar.is_file(), "卸载不应删除用户手动放置的 jar");
        assert!(!h.root.path().join("versions").join(&out2.version_id).exists());
    }

    fn find_java_ge(min: i32) -> Option<PathBuf> {
        let mut cands: Vec<PathBuf> = Vec::new();
        if let Ok(home) = std::env::var("JAVA_HOME") {
            cands.push(PathBuf::from(home).join("bin").join(java_bin()));
        }
        if let Ok(path) = std::env::var("PATH") {
            for d in std::env::split_paths(&path) {
                cands.push(d.join(java_bin()));
            }
        }
        for exe in cands {
            if let Some(info) = probe_java(&exe) {
                if info.major >= min {
                    return Some(exe);
                }
            }
        }
        None
    }

    fn mask_x(url: &str) -> String {
        if let Some(i) = url.find("x=") {
            format!("{}x=***", &url[..i])
        } else {
            url.to_string()
        }
    }

    #[test]
    #[ignore = "真实网络：拉取 meta.fabricmc.net 1.21.4 profile 并校验解析"]
    fn real_fabric_profile() {
        let engine = DownloadEngine::official_only(CONCURRENCY);
        let ctl = TaskCtl::detached();
        let bytes = engine
            .fetch_bytes("https://meta.fabricmc.net/v2/versions/loader/1.21.4", &ctl)
            .expect("拉取 Fabric loader 列表失败");
        let arr: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
        let chosen = arr
            .iter()
            .find(|x| x.pointer("/loader/stable").and_then(|v| v.as_bool()).unwrap_or(false))
            .or_else(|| arr.first())
            .expect("Fabric loader 列表为空");
        let lv = chosen
            .pointer("/loader/version")
            .and_then(|v| v.as_str())
            .unwrap()
            .to_string();
        let url = format!("https://meta.fabricmc.net/v2/versions/loader/1.21.4/{lv}/profile/json");
        let pb = engine.fetch_bytes(&url, &ctl).expect("拉取 Fabric profile 失败");
        let mut profile: Value = serde_json::from_slice(&pb).unwrap();
        // 真实 profile 中部分库缺 sha1：按实现路径从 maven .sha1 sidecar 补齐
        let before_missing = profile["libraries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l.get("sha1").and_then(|v| v.as_str()).unwrap_or("").is_empty())
            .count();
        fill_missing_hashes_from_maven(&engine, &mut profile, &ctl)
            .expect("从 maven .sha1 sidecar 补哈希失败");
        println!("[real-fabric] 真实 profile 中缺 sha1 的库数量={before_missing}（已从 maven .sha1 补齐）");
        let main_class = profile["mainClass"].as_str().unwrap_or("");
        let libs = profile["libraries"].as_array().expect("libraries 应为数组");
        assert!(!main_class.is_empty(), "真实 Fabric profile 缺少 mainClass");
        assert!(!libs.is_empty(), "真实 Fabric profile 缺少 libraries");
        println!(
            "[real-fabric] loader={lv} id={} mainClass={main_class} libraries={}",
            profile["id"], libs.len()
        );
        let first_keys: Vec<String> = libs[0]
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        println!("[real-fabric] 第一条 library 字段：{first_keys:?}（假清单假设 downloads.artifact，真实无 downloads）");
        println!(
            "[real-fabric] arguments={}",
            profile.get("arguments").map(|v| v.to_string()).unwrap_or_default()
        );
        // 用真实 profile 走 plan_core_jobs：每个 library 都必须生成带哈希的任务
        let merged = json!({
            "id": profile["id"],
            "libraries": profile["libraries"],
            "downloads": {}
        });
        let (jobs, _) = crate::install::plan_core_jobs(
            std::path::Path::new("/tmp/real-fabric-plan"),
            profile["id"].as_str().unwrap_or("fabric"),
            &merged,
        )
        .unwrap();
        assert!(!jobs.is_empty());
        for j in &jobs {
            assert!(
                !j.hashes.is_empty(),
                "真实 Fabric library 缺哈希，会被规则 6 拒绝：{}",
                j.url
            );
        }
        println!("[real-fabric] plan_core_jobs 生成 {} 个任务，全部带哈希", jobs.len());
    }

    #[test]
    #[ignore = "真实网络：抓取 optifine.net/downloads 并校验解析"]
    fn real_optifine_page() {
        let engine = DownloadEngine::official_only(CONCURRENCY);
        let ctl = TaskCtl::detached();
        let bytes = engine
            .fetch_bytes("https://optifine.net/downloads", &ctl)
            .expect("抓取 OptiFine 下载页失败");
        let html = String::from_utf8_lossy(&bytes);
        let entries = parse_optifine_page(&html, "https://optifine.net");
        println!("[real-optifine] 页面字节={} 解析条目={}", bytes.len(), entries.len());
        assert!(entries.len() >= 5, "解析条目过少：{}", entries.len());
        assert!(entries.iter().any(|e| e.channel == "release"), "应有 release 条目");
        assert!(entries.iter().any(|e| e.channel == "preview"), "应有 preview 条目");
        let with_x = entries
            .iter()
            .find(|e| e.download_url.contains("&x="))
            .expect("应存在带 &x= 的链接");
        assert!(
            with_x.download_url.starts_with("http"),
            "下载地址应为完整 URL：{}",
            mask_x(&with_x.download_url)
        );
        assert!(
            entries.iter().any(|e| e.mc_version == "1.21.4"),
            "真实页面应含 1.21.4"
        );
        println!(
            "[real-optifine] 样例（x 已打码）：{}",
            mask_x(&with_x.download_url)
        );
    }

    #[test]
    #[ignore = "真实网络：下载 1.20.1 Forge installer 并跑完整安装（几十 MB，几分钟）"]
    fn real_forge_installer() {
        let engine = DownloadEngine::official_only(CONCURRENCY);
        let ctl = TaskCtl::detached();
        let java = find_java_ge(17).expect("需要本机 Java 17+ 才能运行 Forge installer");
        println!("[real-forge] 使用 Java：{}", java.display());
        let url = "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar";
        let sha1_text = String::from_utf8_lossy(
            &engine
                .fetch_bytes(&format!("{url}.sha1"), &ctl)
                .expect("拉取 Forge installer .sha1 失败"),
        )
        .to_string();
        let sha1 = sha1_text
            .split_whitespace()
            .next()
            .expect("sha1 为空")
            .to_string();
        let root = TestDir::new("real-forge");
        let installer = root.path().join("installer.jar");
        engine
            .download_file(
                url,
                &installer,
                &[ExpectedHash {
                    alg: HashAlg::Sha1,
                    hex: sha1,
                }],
                None,
                &ctl,
            )
            .expect("下载 Forge installer 失败");
        fs::write(root.path().join("launcher_profiles.json"), r#"{"profiles":{}}"#).unwrap();
        let versions_dir = root.path().join("versions");
        fs::create_dir_all(&versions_dir).unwrap();
        let before = list_dirs(&versions_dir);
        run_installer_child(&java, &installer, &root.path(), &ctl).expect("Forge installer 执行失败");
        let after = list_dirs(&versions_dir);
        let new_dirs: Vec<String> = after.into_iter().filter(|d| !before.contains(d)).collect();
        assert!(!new_dirs.is_empty(), "installer 未生成版本目录");
        let vid = &new_dirs[0];
        let vj_path = versions_dir.join(vid).join(format!("{vid}.json"));
        let vj: Value = serde_json::from_slice(&fs::read(&vj_path).expect("版本 JSON 缺失"))
            .expect("版本 JSON 不可解析");
        assert_eq!(vj["inheritsFrom"], "1.20.1");
        let libs = vj["libraries"].as_array().expect("libraries 缺失");
        assert!(!libs.is_empty());
        let mut missing = 0;
        for lib in libs {
            if let Some(path) = lib.pointer("/downloads/artifact/path").and_then(|v| v.as_str()) {
                if !root.path().join("libraries").join(path).is_file() {
                    missing += 1;
                }
            }
        }
        println!(
            "[real-forge] 生成版本目录={} mainClass={} libraries={} 缺失库文件={}",
            vid, vj["mainClass"], libs.len(), missing
        );
        assert_eq!(missing, 0, "installer 声明的 libraries 有文件未落盘");
    }
}



