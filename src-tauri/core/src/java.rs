//! Java 运行时（2.12 / 1.3.1 launcher/list_java_runtimes 与 launcher/install_java）。
//!
//! - 供给方固定 Eclipse Adoptium（Temurin）：列表走 assets 接口、二进制走其 package.link；
//! - runtimeId 为构建标识（temurin-<major>-<arch>-<build>），是落盘目录名 <data>/java/<runtimeId>/；
//!   javaId 是登记后签发的 36 位 UUID 句柄，与 runtimeId 不是同一串，由本模块维护映射；
//! - list_java_runtimes 只收 major ∈ {8,11,17,21,25}，返回版本号/架构/下载地址/是否已装，
//!   已装条目带 javaId；带 24 小时缓存，断网降级读缓存并标记 source=local_cache；
//! - install_java 走长任务（task 事件推进、可取消），下载 → sha256 校验（比对 Adoptium
//!   提供的 checksum）→ 解压 → 执行 java -version 验证 → 登记 javaId；幂等：同 runtimeId
//!   已装且验证通过直接返回既有 javaId，不重下、不产生第二个目录；取消后清理半成品目录。

use crate::error::{ApiError, ErrorCode};
use crate::instance::probe_java;
use crate::task::{Phase, TaskManager};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

/// Adoptium 默认根（镜像/候选列表属下载引擎，M2 起接 4.7.2）。
pub const DEFAULT_ADOPTIUM_URL: &str = "https://api.adoptium.net";
/// 支持的 Java 主版本（1.3.1：8 / 11 / 17 / 21 / 25）。
pub const JAVA_MAJORS: [i32; 5] = [8, 11, 17, 21, 25];
/// 缓存文件名（<cache>/java_runtimes.json）。
pub const JAVA_RUNTIMES_CACHE_FILE: &str = "java_runtimes.json";
/// 登记文件名（<config>/java.json）。
pub const JAVA_REGISTRY_FILE: &str = "java.json";
/// 缓存 TTL：24 小时。
pub const JAVA_RUNTIMES_TTL: Duration = Duration::from_secs(24 * 60 * 60);

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeAsset {
    runtime_id: String,
    major: i32,
    arch: String,
    version: String,
    download_url: String,
    sha256: String,
    size_bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JavaRuntimeOut {
    pub runtime_id: String,
    pub major: i32,
    pub vendor: String,
    pub arch: String,
    pub version: String,
    pub download_url: String,
    pub sha256: String,
    pub size_bytes: i64,
    pub is_installed: bool,
    pub java_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListJavaRuntimesOut {
    pub runtimes: Vec<JavaRuntimeOut>,
    /// adoptium（本次实时拉取）| local_cache（读缓存/降级）。
    pub source: String,
    /// 缓存写盘时间（毫秒）；实时拉取为 0。
    pub cached_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JavaRecord {
    java_id: String,
    runtime_id: String,
    major: i32,
    vendor: String,
    arch: String,
    version: String,
}

/// javaId 解析结果（自管 Java 运行时）。
#[derive(Debug, Clone)]
pub struct ResolvedJava {
    pub java_id: String,
    pub runtime_id: String,
    pub exe: PathBuf,
    pub major: i32,
    pub vendor: String,
    pub arch: String,
    pub version: String,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct JavaRegistryFile {
    #[serde(default)]
    runtimes: Vec<JavaRecord>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheFile {
    #[serde(rename = "cachedAt")]
    cached_at: i64,
    runtimes: Vec<RuntimeAsset>,
}

/// Java 运行时服务：列表 + 安装 + 登记。
#[derive(Clone)]
pub struct JavaService {
    registry_path: PathBuf,
    cache_path: PathBuf,
    java_dir: PathBuf,
    base_url: String,
    agent: ureq::Agent,
    dl_agent: ureq::Agent,
    registry: Arc<Mutex<Vec<JavaRecord>>>,
}

impl JavaService {
    pub fn new(config_dir: PathBuf, cache_dir: PathBuf, data_dir: PathBuf, base_url: String) -> std::io::Result<Self> {
        let registry_path = config_dir.join(JAVA_REGISTRY_FILE);
        let registry = match fs::read_to_string(&registry_path) {
            Ok(text) => serde_json::from_str::<JavaRegistryFile>(&text)
                .map(|r| r.runtimes)
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        let mut b1 = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(LIST_TIMEOUT)
            .user_agent("Mozilla/5.0 LauncherDev/1.0");
        let mut b2 = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(DOWNLOAD_TIMEOUT)
            .user_agent("Mozilla/5.0 LauncherDev/1.0");
        if let Some(p) = crate::downloader::proxy_for_url(&base_url) {
            b1 = b1.proxy(p.clone());
            b2 = b2.proxy(p);
        }
        let agent = b1.build();
        let dl_agent = b2.build();
        Ok(Self {
            registry_path,
            cache_path: cache_dir.join(JAVA_RUNTIMES_CACHE_FILE),
            java_dir: data_dir.join("java"),
            base_url,
            agent,
            dl_agent,
            registry: Arc::new(Mutex::new(registry)),
        })
    }

    /// launcher/list_java_runtimes：五个 major 全列，缓存/降级同 list_available_versions 口径。
    pub fn list_runtimes(&self) -> Result<ListJavaRuntimesOut, ApiError> {
        let cached = self.read_cache();
        let (assets, source, cached_at) = if let Some((cached_at, assets)) = cached.as_ref() {
            if now_ms() - cached_at < JAVA_RUNTIMES_TTL.as_millis() as i64 {
                (assets.clone(), "local_cache", *cached_at)
            } else {
                match self.fetch_all() {
                    Ok(fresh) => {
                        self.write_cache(now_ms(), &fresh)?;
                        (fresh, "adoptium", 0)
                    }
                    Err(_) => (assets.clone(), "local_cache", *cached_at),
                }
            }
        } else {
            match self.fetch_all() {
                Ok(fresh) => {
                    self.write_cache(now_ms(), &fresh)?;
                    (fresh, "adoptium", 0)
                }
                Err(e) => return Err(e),
            }
        };
        let registry = self.registry.lock().map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "Java 登记状态不可用")
        })?;
        let runtimes = assets
            .into_iter()
            .map(|a| {
                let rec = registry.iter().find(|r| r.runtime_id == a.runtime_id);
                let is_installed = rec.is_some() && self.runtime_dir(&a.runtime_id).is_dir();
                JavaRuntimeOut {
                    runtime_id: a.runtime_id,
                    major: a.major,
                    vendor: "temurin".to_string(),
                    arch: a.arch,
                    version: a.version,
                    download_url: a.download_url,
                    sha256: a.sha256,
                    size_bytes: a.size_bytes,
                    is_installed,
                    java_id: rec.map(|r| r.java_id.clone()),
                }
            })
            .collect();
        Ok(ListJavaRuntimesOut {
            runtimes,
            source: source.to_string(),
            cached_at,
        })
    }

    /// 解析 javaId → 自管 Java 可执行文件（launch_game / check_java 用）。
    ///
    /// javaId → runtimeId 映射持久化在 <config>/java.json，应用重启后由 `JavaService::new`
    /// 重新装载，因此重启后仍可反查到 <data>/java/<runtimeId>/bin/java。
    pub fn resolve_java(&self, java_id: &str) -> Result<ResolvedJava, ApiError> {
        if !crate::task::TaskManager::validate_task_id(java_id) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "javaId 格式非法（应为 36 位 UUID 句柄）",
            ));
        }
        let rec = self
            .registry
            .lock()
            .map_err(|_| ApiError::new(ErrorCode::InvalidArgument, "Java 登记状态不可用"))?
            .iter()
            .find(|r| r.java_id == java_id)
            .cloned()
            .ok_or_else(|| {
                ApiError::new(ErrorCode::JavaNotAuthorized, "javaId 非本应用签发或已失效")
            })?;
        let exe = self.runtime_dir(&rec.runtime_id).join("bin").join(java_bin());
        if !exe.is_file() {
            return Err(ApiError::new(
                ErrorCode::JavaNotFound,
                "该 javaId 对应的 Java 已被移除或不可用",
            ));
        }
        Ok(ResolvedJava {
            java_id: rec.java_id,
            runtime_id: rec.runtime_id,
            exe,
            major: rec.major,
            vendor: rec.vendor,
            arch: rec.arch,
            version: rec.version,
        })
    }

    /// launcher/install_java：返回 taskId，任务体执行 下载→校验→解压→验证→登记。
    pub fn install(&self, runtime_id: &str, tasks: &TaskManager) -> Result<String, ApiError> {
        validate_runtime_id(runtime_id)?;
        let svc = self.clone();
        let rid = runtime_id.to_string();
        Ok(tasks.spawn(true, move |ctl| {
            svc.run_install(&rid, &ctl)
        }))
    }

    fn run_install(&self, runtime_id: &str, ctl: &crate::task::TaskCtl) -> Result<serde_json::Value, ApiError> {
        let asset = self.resolve_runtime(runtime_id)?;

        // 幂等：同 runtimeId 已登记且目录在、java -version 仍能跑通 → 直接返回既有 javaId。
        if let Some(rec) = self.registry.lock().ok().and_then(|g| {
            g.iter().find(|r| r.runtime_id == runtime_id).cloned()
        }) {
            let dir = self.runtime_dir(runtime_id);
            if let Some(java) = probe_java(&dir.join("bin").join(java_bin())) {
                if java.major == asset.major {
                    return Ok(serde_json::json!({
                        "javaId": rec.java_id,
                        "major": rec.major,
                        "vendor": rec.vendor,
                        "arch": rec.arch,
                    }));
                }
            }
        }

        let final_dir = self.runtime_dir(runtime_id);
        let tmp = self
            .java_dir
            .join(format!(".tmp-{runtime_id}-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&tmp).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("临时目录创建失败：{e}"))
        })?;
        let mut guard = TempGuard::new(tmp.clone());

        let archive = tmp.join("archive");
        self.download(&asset, &archive, ctl)?;

        let extract_dir = tmp.join("extract");
        fs::create_dir_all(&extract_dir).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("解压目录创建失败：{e}"))
        })?;
        let bytes = fs::read(&archive).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("读取下载产物失败：{e}"))
        })?;
        extract_archive(&bytes, &extract_dir)?;

        // 真实 Adoptium 包解压出单层顶层目录（如 jdk8u514-b01-jre/ 或 jdk-21...-jre/），
        // 定位 bin/java 所在的运行时根后再验证与提交。
        let runtime_root = locate_runtime_root(&extract_dir);

        // 执行一次 java -version 验证，主版本必须与 runtimeId 一致，通过后才登记。
        let exe = runtime_root.join("bin").join(java_bin());
        let probed = probe_java(&exe).ok_or_else(|| {
            ApiError::new(ErrorCode::DownloadFailed, "解压产物无法运行 java -version")
        })?;
        if probed.major != asset.major {
            return Err(ApiError::new(
                ErrorCode::DownloadFailed,
                format!("Java 主版本不符：期望 {}，实际 {}", asset.major, probed.major),
            ));
        }

        // 提交：运行时根 → <data>/java/<runtimeId>/，清理下载产物（archive 仍留在 tmp 内）。
        fs::rename(&runtime_root, &final_dir).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("提交运行目录失败：{e}"))
        })?;
        let _ = fs::remove_dir_all(&tmp);
        guard.commit();
        let java_id = self.register(JavaRecord {
            java_id: Uuid::new_v4().to_string(),
            runtime_id: runtime_id.to_string(),
            major: asset.major,
            vendor: probed.vendor.clone(),
            arch: probed.arch.clone(),
            version: asset.version.clone(),
        })?;
        Ok(serde_json::json!({
            "javaId": java_id,
            "major": asset.major,
            "vendor": probed.vendor,
            "arch": probed.arch,
        }))
    }

    fn download(&self, asset: &RuntimeAsset, dest: &Path, ctl: &crate::task::TaskCtl) -> Result<(), ApiError> {
        let resp = self.dl_agent.get(&asset.download_url).call().map_err(|e| match e {
            ureq::Error::Status(code, _) => {
                ApiError::new(ErrorCode::DownloadFailed, format!("下载失败：HTTP {code}"))
            }
            _ => ApiError::new(ErrorCode::DownloadFailed, "下载失败：连接失败或超时"),
        })?;
        let total = resp
            .header("Content-Length")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let mut reader = resp.into_reader();
        let mut file = File::create(dest)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("写盘失败：{e}")))?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut done: u64 = 0;
        loop {
            ctl.checkpoint()?;
            let n = reader
                .read(&mut buf)
                .map_err(|e| ApiError::new(ErrorCode::DownloadFailed, format!("读取失败：{e}")))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])
                .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("写盘失败：{e}")))?;
            hasher.update(&buf[..n]);
            done += n as u64;
            ctl.progress(Phase::Download, done, total.max(done), 0);
        }
        file.flush()
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("写盘失败：{e}")))?;
        let digest = hasher.finalize();
        let hex = digest.iter().map(|b| format!("{:02x}", b)).collect::<String>();
        if hex != asset.sha256 {
            return Err(ApiError::new(
                ErrorCode::HashMismatch,
                format!("下载产物 sha256 不符：期望 {}，实际 {}", asset.sha256, hex),
            ));
        }
        Ok(())
    }

    fn resolve_runtime(&self, runtime_id: &str) -> Result<RuntimeAsset, ApiError> {
        // 先查缓存（不联网），命中直接返回。
        if let Some((_, assets)) = self.read_cache() {
            if let Some(a) = assets.iter().find(|a| a.runtime_id == runtime_id) {
                return Ok(a.clone());
            }
        }
        let major = runtime_major(runtime_id)?;
        let assets = self.fetch_assets(major)?;
        assets
            .into_iter()
            .find(|a| a.runtime_id == runtime_id)
            .ok_or_else(|| ApiError::new(ErrorCode::InvalidArgument, "runtimeId 无对应构建"))
    }

    fn fetch_all(&self) -> Result<Vec<RuntimeAsset>, ApiError> {
        let mut all = Vec::new();
        for major in JAVA_MAJORS {
            all.extend(self.fetch_assets(major)?);
        }
        Ok(all)
    }

    fn fetch_assets(&self, major: i32) -> Result<Vec<RuntimeAsset>, ApiError> {
        let url = format!(
            "{}/v3/assets/feature_releases/{major}/ga?image_type=jre&os={}&architecture={}&vendor=eclipse&page=0&page_size=1",
            self.base_url,
            current_os(),
            current_arch()
        );
        let resp = self.agent.get(&url).call().map_err(|e| match e {
            ureq::Error::Status(429, _) => {
                ApiError::new(ErrorCode::RateLimited, "Adoptium 清单源限流（429）")
            }
            ureq::Error::Status(code, _) => ApiError::new(
                ErrorCode::ProviderUnavailable,
                format!("Adoptium 返回异常状态：{code}"),
            ),
            _ => ApiError::new(ErrorCode::NetworkTimeout, "Adoptium 清单拉取失败：连接失败或超时"),
        })?;
        let body: serde_json::Value = resp.into_json().map_err(|e| {
            ApiError::new(ErrorCode::ProviderUnavailable, format!("Adoptium 响应解析失败：{e}"))
        })?;
        parse_assets(&body)
    }

    fn runtime_dir(&self, runtime_id: &str) -> PathBuf {
        self.java_dir.join(runtime_id)
    }

    fn register(&self, record: JavaRecord) -> Result<String, ApiError> {
        let java_id = record.java_id.clone();
        {
            let mut guard = self.registry.lock().map_err(|_| {
                ApiError::new(ErrorCode::InvalidArgument, "Java 登记状态不可用")
            })?;
            guard.retain(|r| r.runtime_id != record.runtime_id);
            guard.push(record);
        }
        self.save_registry()?;
        Ok(java_id)
    }

    fn save_registry(&self) -> Result<(), ApiError> {
        let guard = self.registry.lock().map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "Java 登记状态不可用")
        })?;
        let file = JavaRegistryFile {
            runtimes: guard.clone(),
        };
        let text = serde_json::to_string_pretty(&file)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("Java 登记序列化失败：{e}")))?;
        fs::write(&self.registry_path, text)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("Java 登记写盘失败：{e}")))
    }

    fn read_cache(&self) -> Option<(i64, Vec<RuntimeAsset>)> {
        let text = fs::read_to_string(&self.cache_path).ok()?;
        let parsed: CacheFile = serde_json::from_str(&text).ok()?;
        Some((parsed.cached_at, parsed.runtimes))
    }

    fn write_cache(&self, cached_at: i64, runtimes: &[RuntimeAsset]) -> Result<(), ApiError> {
        let file = CacheFile {
            cached_at,
            runtimes: runtimes.to_vec(),
        };
        let text = serde_json::to_string(&file)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("清单缓存序列化失败：{e}")))?;
        fs::write(&self.cache_path, text)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("清单缓存写盘失败：{e}")))
    }
}

/// 下载/解压过程中的临时目录守卫：任务取消或失败时删除半成品。
struct TempGuard {
    path: PathBuf,
    committed: bool,
}

impl TempGuard {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            committed: false,
        }
    }
    fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn current_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    }
}

fn current_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x64"
    }
}

pub(crate) fn java_bin() -> &'static str {
    if cfg!(windows) {
        "java.exe"
    } else {
        "java"
    }
}

/// 校验 runtimeId 形态：temurin-<major>-<arch>-<build>，major ∈ 五档。
fn validate_runtime_id(id: &str) -> Result<(), ApiError> {
    let parts: Vec<&str> = id.split('-').collect();
    let ok = parts.len() == 4
        && parts[0] == "temurin"
        && JAVA_MAJORS.iter().any(|m| m.to_string() == parts[1])
        && (parts[2] == "x64" || parts[2] == "aarch64")
        && !parts[3].is_empty();
    if !ok {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "runtimeId 形态非法（应为 temurin-<major>-<arch>-<build>）",
        ));
    }
    Ok(())
}

fn runtime_major(id: &str) -> Result<i32, ApiError> {
    let parts: Vec<&str> = id.split('-').collect();
    parts
        .get(1)
        .and_then(|m| m.parse::<i32>().ok())
        .ok_or_else(|| ApiError::new(ErrorCode::InvalidArgument, "runtimeId 形态非法"))
}

/// 解析 Adoptium assets 数组 → RuntimeAsset 列表（只取 image_type=jre 的首个构建）。
fn parse_assets(body: &serde_json::Value) -> Result<Vec<RuntimeAsset>, ApiError> {
    let arr = body.as_array().ok_or_else(|| {
        ApiError::new(ErrorCode::ProviderUnavailable, "Adoptium 响应不是数组")
    })?;
    let mut out = Vec::new();
    for release in arr {
        // 真实 Adoptium v3 响应：版本信息在 version_data（含 major / semver），
        // 二进制在 binaries[]（单个对象为 binary）。两种形态都兼容。
        let vobj = release
            .get("version")
            .filter(|v| !v.is_null())
            .or_else(|| release.get("version_data"));
        let major = vobj
            .and_then(|v| v.get("major"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        let semver = vobj
            .and_then(|v| v.get("semver"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let bin = release
            .get("binary")
            .filter(|v| !v.is_null())
            .or_else(|| {
                release
                    .get("binaries")
                    .and_then(|b| b.as_array())
                    .and_then(|a| a.first())
            });
        let Some(bin) = bin else { continue };
        let arch = bin.get("architecture").and_then(|v| v.as_str()).unwrap_or("");
        let link = bin
            .pointer("/package/link")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let checksum = bin
            .pointer("/package/checksum")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let size = bin
            .pointer("/package/size")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if link.is_empty() || checksum.is_empty() || semver.is_empty() {
            continue;
        }
        out.push(RuntimeAsset {
            runtime_id: format!("temurin-{}-{}-{}", major, arch, semver.replace('+', ".")),
            major,
            arch: arch.to_string(),
            version: semver.to_string(),
            download_url: link.to_string(),
            sha256: checksum.to_string(),
            size_bytes: size,
        });
    }
    Ok(out)
}

/// 定位解压后的 Java 运行时根目录：优先 <dir>/bin/java，否则找单层子目录里的 bin/java。
fn locate_runtime_root(extract_dir: &Path) -> PathBuf {
    let bin = java_bin();
    if extract_dir.join("bin").join(bin).is_file() {
        return extract_dir.to_path_buf();
    }
    if let Ok(entries) = fs::read_dir(extract_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() && p.join("bin").join(bin).is_file() {
                return p;
            }
        }
    }
    extract_dir.to_path_buf()
}

/// 解压 Adoptium 产物：.tar.gz（gzip 魔数）或 .zip（PK 魔数）。
fn extract_archive(bytes: &[u8], dest: &Path) -> Result<(), ApiError> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let gz = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
        let mut ar = tar::Archive::new(gz);
        ar.unpack(dest)
            .map_err(|e| ApiError::new(ErrorCode::DownloadFailed, format!("解压失败：{e}")))?;
    } else if bytes.starts_with(b"PK") {
        let mut za = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|e| ApiError::new(ErrorCode::DownloadFailed, format!("解压失败：{e}")))?;
        za.extract(dest)
            .map_err(|e| ApiError::new(ErrorCode::DownloadFailed, format!("解压失败：{e}")))?;
    } else {
        return Err(ApiError::new(
            ErrorCode::DownloadFailed,
            "未知压缩格式，无法解压",
        ));
    }
    Ok(())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// 本模块测试依赖 POSIX shell 脚本模拟 java，Windows runner 上不编译这些用例。
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::task::{TaskEvent, TaskManager};
    use crate::testutil::TestDir;
    use std::sync::mpsc;

    fn sha256_hex(data: &[u8]) -> String {
        Sha256::digest(data)
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect()
    }

    /// 构造一个含 bin/java 假脚本的 .tar.gz（可执行，脚本 echo 出指定 major 的 version）。
    fn make_java_tarball(major: i32) -> Vec<u8> {
        let script = format!(
            "#!/bin/sh\necho 'openjdk version \"{major}.0.0\" 2024-01-01' >&2\necho 'OpenJDK Runtime Environment Temurin-{major}+0' >&2\n"
        );
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        {
            let mut tb = tar::Builder::new(&mut enc);
            let mut dir = tar::Header::new_gnu();
            dir.set_size(0);
            dir.set_mode(0o755);
            dir.set_entry_type(tar::EntryType::Directory);
            dir.set_path("bin").unwrap();
            dir.set_cksum();
            tb.append(&dir, std::io::empty()).unwrap();

            let mut f = tar::Header::new_gnu();
            f.set_size(script.len() as u64);
            f.set_mode(0o755);
            f.set_entry_type(tar::EntryType::Regular);
            f.set_path("bin/java").unwrap();
            f.set_cksum();
            tb.append(&f, std::io::Cursor::new(script.as_bytes())).unwrap();
            tb.finish().unwrap();
        }
        enc.finish().unwrap()
    }

    /// 假 Adoptium 服务：/assets/<major> 返回该 major 的清单，/binary/<major> 返回 tar.gz，
    /// /slow/<major> 慢速流式返回同一 tar.gz（供取消测试）。
    struct FakeAdoptium {
        addr: String,
        tarballs: std::collections::HashMap<i32, Vec<u8>>,
    }

    impl FakeAdoptium {
        fn start() -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let mut tarballs = std::collections::HashMap::new();
            for m in JAVA_MAJORS {
                tarballs.insert(m, make_java_tarball(m));
            }
            let addr_str = format!("http://{addr}");
            let tb = tarballs.clone();
            let base = addr_str.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut s) = stream else { break };
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf);
                    let req = String::from_utf8_lossy(&buf);
                    let line = req.lines().next().unwrap_or("");
                    // GET /v3/assets/feature_releases/21/ga → 清单；GET /binary/21 → tar.gz；GET /slow/21 → 慢速 tar.gz
                    if line.contains("/assets/") {
                        let major: i32 = line
                            .split("feature_releases/")
                            .nth(1)
                            .and_then(|s| s.split('/').next())
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(21);
                        let bytes = tb.get(&major).cloned().unwrap_or_default();
                        let json = format!(
                            r#"[{{"release_name":"jdk-{major}.0.0+0","version":{{"major":{major},"semver":"{major}.0.0+0"}},"binary":{{"architecture":"x64","os":"linux","image_type":"jre","package":{{"name":"x.tar.gz","link":"{base}/binary/{major}","checksum":"{}","size":{}}}}}}}]"#,
                            sha256_hex(&bytes),
                            bytes.len()
                        );
                        let _ = s.write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                json.len(),
                                json
                            )
                            .as_bytes(),
                        );
                    } else if line.contains("/slow/") {
                        // 慢速流式返回一大块字节（供取消测试在下载中途取消）。
                        let bytes = vec![0x5a_u8; 200 * 1024];
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            bytes.len()
                        );
                        let _ = s.write_all(head.as_bytes());
                        for chunk in bytes.chunks(512) {
                            let _ = s.write_all(chunk);
                            let _ = s.flush();
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    } else if line.contains("/binary/") {
                        let major: i32 = line
                            .split("/binary/")
                            .nth(1)
                            .and_then(|s| s.split_whitespace().next())
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(21);
                        let bytes = tb.get(&major).cloned().unwrap_or_default();
                        let _ = s.write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                bytes.len()
                            )
                            .as_bytes(),
                        );
                        let _ = s.write_all(&bytes);
                    }
                }
            });
            Self { addr: addr_str, tarballs }
        }

        fn runtime_id(&self, major: i32) -> String {
            format!("temurin-{}-x64-{}.0.0.0", major, major)
        }
    }

    fn service(fake: &FakeAdoptium, cfg: &TestDir, cache: &TestDir, data: &TestDir) -> JavaService {
        JavaService::new(
            cfg.path(),
            cache.path(),
            data.path(),
            fake.addr.clone(),
        )
        .unwrap()
    }

    fn manager_with_channel() -> (TaskManager, mpsc::Receiver<TaskEvent>) {
        let mgr = TaskManager::new();
        let (tx, rx) = mpsc::channel();
        mgr.set_emitter(move |evt| {
            let _ = tx.send(evt.clone());
        });
        (mgr, rx)
    }

    fn recv_done(rx: &mpsc::Receiver<TaskEvent>, id: &str) -> serde_json::Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(TaskEvent::Done(d)) if d.task_id == id => return d.result,
                Ok(TaskEvent::Error(e)) if e.task_id == id => {
                    panic!("task:error: {} {}", e.code, e.message)
                }
                Ok(_) => continue,
                Err(_) if std::time::Instant::now() > deadline => {
                    panic!("等待 task:done 超时")
                }
                Err(_) => continue,
            }
        }
    }

    fn recv_cancelled(rx: &mpsc::Receiver<TaskEvent>, id: &str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(TaskEvent::Cancelled(c)) if c.task_id == id => return,
                Ok(_) => continue,
                Err(_) if std::time::Instant::now() > deadline => panic!("等待 task:cancelled 超时"),
                Err(_) => continue,
            }
        }
    }

    fn java_dir_entries(data: &TestDir) -> Vec<String> {
        let d = data.path().join("java");
        if !d.is_dir() {
            return Vec::new();
        }
        fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().to_string()))
            .collect()
    }

    #[test]
    fn list_returns_five_majors_and_caches() {
        let fake = FakeAdoptium::start();
        let cfg = TestDir::new("java-list-cfg");
        let cache = TestDir::new("java-list-cache");
        let data = TestDir::new("java-list-data");
        let svc = service(&fake, &cfg, &cache, &data);

        let out = svc.list_runtimes().unwrap();
        assert_eq!(out.source, "adoptium");
        assert_eq!(out.cached_at, 0);
        assert_eq!(out.runtimes.len(), 5, "应返回 8/11/17/21/25 五档");
        for m in JAVA_MAJORS {
            let r = out.runtimes.iter().find(|r| r.major == m).unwrap();
            assert_eq!(r.vendor, "temurin");
            assert_eq!(r.arch, "x64");
            assert!(!r.download_url.is_empty());
            assert!(!r.sha256.is_empty());
            assert!(!r.is_installed);
            assert!(r.java_id.is_none());
        }
        // 二次调用命中缓存并标记来源
        let out2 = svc.list_runtimes().unwrap();
        assert_eq!(out2.source, "local_cache");
        assert!(out2.cached_at > 0);
        assert_eq!(out2.runtimes.len(), 5);
    }

    #[test]
    fn list_offline_falls_back_to_cache() {
        let fake = FakeAdoptium::start();
        let cfg = TestDir::new("java-offline-cfg");
        let cache = TestDir::new("java-offline-cache");
        let data = TestDir::new("java-offline-data");
        let svc = service(&fake, &cfg, &cache, &data);
        assert_eq!(svc.list_runtimes().unwrap().source, "adoptium");

        // 断网：换一个没有服务的地址，同一缓存目录 → 降级读缓存并标记 local_cache。
        let offline = JavaService::new(
            cfg.path(),
            cache.path(),
            data.path(),
            format!("http://127.0.0.1:{}", dead_port()),
        )
        .unwrap();
        let out = offline.list_runtimes().unwrap();
        assert_eq!(out.source, "local_cache");
        assert_eq!(out.runtimes.len(), 5);
    }

    #[test]
    fn install_21_succeeds_and_registers_java_id() {
        let fake = FakeAdoptium::start();
        let cfg = TestDir::new("java-install-cfg");
        let cache = TestDir::new("java-install-cache");
        let data = TestDir::new("java-install-data");
        let svc = service(&fake, &cfg, &cache, &data);
        let (mgr, rx) = manager_with_channel();

        let rid = fake.runtime_id(21);
        let task_id = svc.install(&rid, &mgr).unwrap();
        let result = recv_done(&rx, &task_id);
        let java_id = result["javaId"].as_str().unwrap();
        assert_eq!(result["major"], 21);
        assert_eq!(result["vendor"], "temurin");
        assert!(!java_id.is_empty());

        // 落盘目录存在，且 java -version 能跑通
        let dir = data.path().join("java").join(&rid);
        assert!(dir.join("bin/java").is_file());
        let probed = probe_java(&dir.join("bin/java")).unwrap();
        assert_eq!(probed.major, 21);

        // 登记后 list 显示已装并带 javaId
        let list = svc.list_runtimes().unwrap();
        let entry = list.runtimes.iter().find(|r| r.major == 21).unwrap();
        assert!(entry.is_installed);
        assert_eq!(entry.java_id.as_deref(), Some(java_id));
    }

    #[test]
    fn reinstall_same_runtime_is_idempotent_and_single_dir() {
        let fake = FakeAdoptium::start();
        let cfg = TestDir::new("java-re-cfg");
        let cache = TestDir::new("java-re-cache");
        let data = TestDir::new("java-re-data");
        let svc = service(&fake, &cfg, &cache, &data);
        let (mgr, rx) = manager_with_channel();

        let rid = fake.runtime_id(21);
        let first_id = svc.install(&rid, &mgr).unwrap();
        let r1 = recv_done(&rx, &first_id);
        let java_id_1 = r1["javaId"].as_str().unwrap().to_string();

        let second_id = svc.install(&rid, &mgr).unwrap();
        let r2 = recv_done(&rx, &second_id);
        assert_eq!(r2["javaId"].as_str().unwrap(), java_id_1);

        // 只产生一个目录，无 .tmp 残留
        let entries = java_dir_entries(&data);
        assert_eq!(entries.len(), 1, "同版本不应产生第二个目录：{entries:?}");
        assert_eq!(entries[0], rid);
    }

    #[test]
    fn java_id_mapping_persists_across_restart() {
        let fake = FakeAdoptium::start();
        let cfg = TestDir::new("java-restart-cfg");
        let cache = TestDir::new("java-restart-cache");
        let data = TestDir::new("java-restart-data");
        let svc = service(&fake, &cfg, &cache, &data);
        let (mgr, rx) = manager_with_channel();

        let rid = fake.runtime_id(21);
        let task_id = svc.install(&rid, &mgr).unwrap();
        let java_id = recv_done(&rx, &task_id)["javaId"].as_str().unwrap().to_string();

        // 模拟应用重启：同一 config/cache/data 目录重新构造 JavaService（内存登记表清空，只从磁盘装载）。
        let restarted = service(&fake, &cfg, &cache, &data);
        let resolved = restarted.resolve_java(&java_id).unwrap();
        assert_eq!(resolved.runtime_id, rid);
        assert_eq!(resolved.major, 21);
        assert_eq!(resolved.exe, data.path().join("java").join(&rid).join("bin/java"));

        // 重启后 list 仍显示已装并带同一 javaId。
        let list = restarted.list_runtimes().unwrap();
        let entry = list.runtimes.iter().find(|r| r.major == 21).unwrap();
        assert!(entry.is_installed);
        assert_eq!(entry.java_id.as_deref(), Some(java_id.as_str()));

        // 未知 javaId（格式合法但未签发）→ JAVA_NOT_AUTHORIZED；格式非法 → INVALID_ARGUMENT。
        let unknown = Uuid::new_v4().to_string();
        assert_eq!(
            restarted.resolve_java(&unknown).unwrap_err().code,
            ErrorCode::JavaNotAuthorized
        );
        assert_eq!(
            restarted.resolve_java("temurin-21-x64-21.0.0.0").unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn cancel_install_leaves_no_residual() {
        let fake = FakeAdoptium::start();
        let cfg = TestDir::new("java-cancel-cfg");
        let cache = TestDir::new("java-cancel-cache");
        let data = TestDir::new("java-cancel-data");
        let svc = service(&fake, &cfg, &cache, &data);

        // 写入缓存，把 21 的下载地址指向 /slow/21（慢速大字节流）以便取消时仍处于下载中。
        let slow_body = vec![0x5a_u8; 200 * 1024];
        let asset = RuntimeAsset {
            runtime_id: fake.runtime_id(21),
            major: 21,
            arch: "x64".into(),
            version: "21.0.0+0".into(),
            download_url: format!("{}/slow/21", fake.addr),
            sha256: sha256_hex(&slow_body),
            size_bytes: slow_body.len() as i64,
        };
        let cache_file = CacheFile {
            cached_at: now_ms(),
            runtimes: vec![asset],
        };
        fs::write(
            cache.path().join(JAVA_RUNTIMES_CACHE_FILE),
            serde_json::to_string(&cache_file).unwrap(),
        )
        .unwrap();

        let (mgr, rx) = manager_with_channel();
        let rid = fake.runtime_id(21);
        let task_id = svc.install(&rid, &mgr).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        mgr.cancel(&task_id, true).unwrap();
        recv_cancelled(&rx, &task_id);
        // 等任务线程收尾
        std::thread::sleep(Duration::from_millis(300));

        let entries = java_dir_entries(&data);
        assert!(
            entries.is_empty(),
            "取消后 java 目录应无残留：{entries:?}"
        );
    }

    #[test]
    fn concurrent_install_two_majors_do_not_collide() {
        let fake = FakeAdoptium::start();
        let cfg = TestDir::new("java-conc-cfg");
        let cache = TestDir::new("java-conc-cache");
        let data = TestDir::new("java-conc-data");
        let svc = service(&fake, &cfg, &cache, &data);
        let (mgr, rx) = manager_with_channel();

        let rid17 = fake.runtime_id(17);
        let rid21 = fake.runtime_id(21);
        let t17 = svc.install(&rid17, &mgr).unwrap();
        let t21 = svc.install(&rid21, &mgr).unwrap();

        // 两个任务并发完成，Done 事件先后不定，按 taskId 收集到两个为止。
        let mut results: std::collections::HashMap<String, serde_json::Value> =
            std::collections::HashMap::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while results.len() < 2 {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(TaskEvent::Done(d)) if d.task_id == t17 || d.task_id == t21 => {
                    results.insert(d.task_id, d.result);
                }
                Ok(TaskEvent::Error(e)) if e.task_id == t17 || e.task_id == t21 => {
                    panic!("task:error: {} {}", e.code, e.message);
                }
                Ok(_) => {}
                Err(_) if std::time::Instant::now() > deadline => {
                    panic!("等待两个 task:done 超时，已收到 {:?}", results.keys().collect::<Vec<_>>())
                }
                Err(_) => {}
            }
        }
        let r17 = &results[&t17];
        let r21 = &results[&t21];
        assert_eq!(r17["major"], 17);
        assert_eq!(r21["major"], 21);

        let mut entries = java_dir_entries(&data);
        entries.sort();
        let mut expect = vec![rid17, rid21];
        expect.sort();
        assert_eq!(entries, expect, "两个 major 各占一个目录，互不踩踏");
    }

    #[test]
    fn malformed_runtime_id_is_invalid_argument() {
        let fake = FakeAdoptium::start();
        let cfg = TestDir::new("java-bad-cfg");
        let cache = TestDir::new("java-bad-cache");
        let data = TestDir::new("java-bad-data");
        let svc = service(&fake, &cfg, &cache, &data);
        let (mgr, _rx) = manager_with_channel();
        assert_eq!(svc.install("temurin-7-x64-7.0.0.0", &mgr).unwrap_err().code, ErrorCode::InvalidArgument);
        assert_eq!(svc.install("garbage", &mgr).unwrap_err().code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn parse_assets_accepts_real_adoptium_shape() {
        // 真实 api.adoptium.net/v3/assets/feature_releases 响应：version_data + binaries[]
        let body = serde_json::json!([{
            "release_name": "jdk8u514-b01",
            "version_data": {
                "major": 8,
                "semver": "8.0.514+1",
                "openjdk_version": "1.8.0_514-b01"
            },
            "binaries": [{
                "architecture": "x64",
                "image_type": "jre",
                "package": {
                    "checksum": "b3e38dc60261a548fe83d297bf6faf7880f1b84f7d48e5741f3c6f3c3021cd4d",
                    "link": "https://github.com/adoptium/temurin8-binaries/releases/download/jdk8u514-b01/OpenJDK8U-jre_x64_linux_hotspot_8u514b01.tar.gz",
                    "size": 41870390
                }
            }]
        }]);
        let assets = parse_assets(&body).unwrap();
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].major, 8);
        assert_eq!(assets[0].arch, "x64");
        assert_eq!(assets[0].version, "8.0.514+1");
        assert_eq!(assets[0].runtime_id, "temurin-8-x64-8.0.514.1");
        assert_eq!(assets[0].size_bytes, 41870390);
        assert!(assets[0].sha256.starts_with("b3e38dc6"));
    }

    fn dead_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }
}
