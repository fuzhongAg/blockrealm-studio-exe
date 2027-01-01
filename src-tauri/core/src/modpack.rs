//! 整合包安装（M13–M16）：Modrinth .mrpack 解析、安装、CurseForge 检测拒绝。
//!
//! 依据：Modrinth 官方 .mrpack 格式文档 + 开工四真实样本取证（Fresh Smooth / Fabulously Optimized）。
//! - ZIP 安全校验复用 archive::validate_zip_safe（拒 ..、绝对路径、盘符、NUL、符号链接，
//!   条目数 20,000 / 单文件 512MB / 总量 2GB）；
//! - files[] 必须同时有 sha1 + sha512，缺任一即 HASH_MISMATCH；下载复用 downloader.rs；
//! - overrides → client-overrides 分层应用，剥目录前缀；客户端安装绝不应用 server-overrides；
//! - dependencies 未知 key 忽略并记录；多加载器声明拒绝；
//! - 取消/失败统一回滚：新实例删本次创建内容并注销；现有实例只回滚本次新增/恢复覆盖备份。

use crate::archive;
use crate::authorize::{DirAuthorizer, FileAuthorizer, FileHandle, FilePurpose};
use crate::downloader::{host_of, DownloadEngine, ExpectedHash, HashAlg};
use crate::error::{ApiError, ErrorCode};
use crate::install::VersionInstaller;
use crate::instance::{CreateParams, InstanceManager, InstanceRecord};
use crate::launch::Launcher;
use crate::loaders::LoaderService;
use crate::logs::{LogType, Logs};
use crate::task::{Phase, TaskCtl, TaskManager};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// 实例目录下的来源元数据落点：<实例目录>/.blockrealm/modpack.json。
pub const MODPACK_META_DIR: &str = ".blockrealm";
pub const MODPACK_META_FILE: &str = "modpack.json";
pub const MODRINTH_INDEX_FILE: &str = "modrinth.index.json";
pub const CURSEFORGE_MANIFEST_FILE: &str = "manifest.json";

const OVERRIDES_PREFIX: &str = "overrides/";
const CLIENT_OVERRIDES_PREFIX: &str = "client-overrides/";
/// modrinth.index.json 单文件大小上限（防异常清单占内存）。
const MAX_INDEX_BYTES: u64 = 16 * 1024 * 1024;
/// dependency 中已登记的加载器 key。
const LOADER_DEP_KEYS: [(&str, &str); 4] = [
    ("fabric-loader", "fabric"),
    ("quilt-loader", "quilt"),
    ("forge", "forge"),
    ("neoforge", "neoforge"),
];

// ============================== 出参 / 入参 ==============================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedFileOut {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectOut {
    pub file_name: String,
    pub name: String,
    pub version_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub format_version: i64,
    pub game: String,
    pub minecraft_version: String,
    pub loader_type: String,
    pub loader_version: String,
    pub unknown_dependencies: Vec<String>,
    pub files_count: usize,
    pub install_files_count: usize,
    pub download_bytes: u64,
    pub overrides_count: usize,
    pub client_overrides_count: usize,
    pub skipped_files: Vec<SkippedFileOut>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallOut {
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptOut {
    pub url: String,
    pub host: String,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedFileOut {
    pub path: String,
    pub attempts: Vec<AttemptOut>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModpackMetaFile {
    pub source: String,
    pub name: String,
    pub version_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub file_name: String,
    pub instance_id: String,
    pub minecraft_version: String,
    pub loader_type: String,
    pub loader_version: String,
    pub installed_at: i64,
    pub files_count: usize,
    pub installed_files_count: usize,
    pub skipped_files: Vec<SkippedFileOut>,
    pub overrides_count: usize,
    pub overrides_applied: usize,
    pub client_overrides_count: usize,
    pub client_overrides_applied: usize,
    pub failed_files: Vec<FailedFileOut>,
    pub skipped_existing: Vec<String>,
    pub unknown_dependencies: Vec<String>,
}

// ============================== 入参 ==============================

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectParams {
    pub file_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallParams {
    pub file_id: String,
    /// "new" | "existing"
    pub target_mode: String,
    #[serde(default)]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub dir_id: Option<String>,
    #[serde(default)]
    pub storage_mode: Option<String>,
    #[serde(default)]
    pub instance_name: Option<String>,
}

// ============================== 解析结果 ==============================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackFile {
    /// 规范化后的相对路径（`\` 已归一为 `/`）。
    path: String,
    sha1: String,
    sha512: String,
    downloads: Vec<String>,
    file_size: u64,
}

#[derive(Debug, Clone)]
struct ParsedPack {
    file_path: PathBuf,
    file_name: String,
    name: String,
    version_id: String,
    summary: Option<String>,
    format_version: i64,
    game: String,
    minecraft_version: String,
    loader_type: String,
    loader_version: String,
    unknown_dependencies: Vec<String>,
    files_total: usize,
    files: Vec<PackFile>,
    skipped_files: Vec<SkippedFileOut>,
    download_bytes: u64,
    overrides_count: usize,
    client_overrides_count: usize,
    overrides_bytes: u64,
    client_overrides_bytes: u64,
}

impl ParsedPack {
    fn progress_total(&self) -> u64 {
        let mut total: u64 = 0;
        for f in &self.files {
            total = total.saturating_add(weight(f.file_size));
        }
        total = total.saturating_add(self.overrides_bytes);
        total = total.saturating_add(self.client_overrides_bytes);
        total.max(1)
    }
}

fn weight(size: u64) -> u64 {
    size.max(1)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn invalid(msg: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::InvalidArgument, msg)
}

fn disk_err(what: &str, e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::DiskFull, format!("{what}：{e}"))
}

fn validate_simple_version(value: &str, field: &str) -> Result<String, ApiError> {
    let v = value.trim();
    if v.is_empty()
        || !v
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
    {
        return Err(invalid(format!("dependencies.{field} 取值非法：{value}")));
    }
    Ok(v.to_string())
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn zip_entry_name_normalized(name: &str) -> String {
    let mut s = name.replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    s
}

fn open_zip(path: &Path) -> Result<zip::ZipArchive<File>, ApiError> {
    let f = File::open(path)
        .map_err(|e| invalid(format!("整合包不可读：{e}")))?;
    zip::ZipArchive::new(f)
        .map_err(|_| invalid("整合包已损坏或不是 zip 格式"))
}

/// 解析并校验 .mrpack / 普通 zip：供 inspect 与 install 共用（错误在写盘前暴露）。
fn parse_pack(file: &FileHandle) -> Result<ParsedPack, ApiError> {
    let lower_name = file.name.to_ascii_lowercase();
    if !lower_name.ends_with(".mrpack") && !lower_name.ends_with(".zip") {
        return Err(invalid(format!(
            "不支持的整合包文件：{}（仅支持 .mrpack，或用于 CurseForge 检测的 .zip）",
            file.name
        )));
    }
    // 先做整包 ZIP 安全校验（条目数、单文件、总量、路径穿越、符号链接）。
    archive::validate_zip_safe(&file.path)?;

    let mut zip = open_zip(&file.path)?;
    let mut index_entry: Option<(usize, u64)> = None;
    let mut has_cf_manifest = false;
    let mut overrides_count = 0usize;
    let mut client_overrides_count = 0usize;
    let mut overrides_bytes: u64 = 0;
    let mut client_overrides_bytes: u64 = 0;
    for i in 0..zip.len() {
        let entry = zip
            .by_index_raw(i)
            .map_err(|_| invalid("整合包目录不可读"))?;
        let name = zip_entry_name_normalized(entry.name());
        if name == MODRINTH_INDEX_FILE {
            index_entry = Some((i, entry.size()));
        } else if name == CURSEFORGE_MANIFEST_FILE {
            has_cf_manifest = true;
        }
        if name.ends_with('/') {
            continue;
        }
        if let Some(_rel) = name.strip_prefix(OVERRIDES_PREFIX) {
            overrides_count += 1;
            overrides_bytes = overrides_bytes.saturating_add(weight(entry.size()));
        } else if let Some(_rel) = name.strip_prefix(CLIENT_OVERRIDES_PREFIX) {
            client_overrides_count += 1;
            client_overrides_bytes = client_overrides_bytes.saturating_add(weight(entry.size()));
        }
    }
    let Some((index_idx, index_size)) = index_entry else {
        if has_cf_manifest {
            return Err(invalid(
                "该压缩包是 CurseForge 整合包（含 manifest.json，缺少 modrinth.index.json），当前版本仅支持 Modrinth .mrpack；请在 CurseForge 客户端安装，或解压后手动导入模组与配置",
            ));
        }
        return Err(invalid(
            "压缩包内未找到 modrinth.index.json，不是有效的整合包（既不是 Modrinth .mrpack，也不是 CurseForge 整合包）",
        ));
    };
    if index_size > MAX_INDEX_BYTES {
        return Err(invalid("modrinth.index.json 过大（超过 16MB），拒绝解析"));
    }
    let mut raw = String::new();
    {
        use std::io::Read;
        let mut entry = zip
            .by_index(index_idx)
            .map_err(|_| invalid("modrinth.index.json 不可读"))?;
        entry
            .read_to_string(&mut raw)
            .map_err(|e| invalid(format!("modrinth.index.json 不是 UTF-8 文本：{e}")))?;
    }
    let val: Value = serde_json::from_str(&raw)
        .map_err(|e| invalid(format!("modrinth.index.json JSON 解析失败：{e}")))?;
    let obj = val
        .as_object()
        .ok_or_else(|| invalid("modrinth.index.json 顶层必须是对象"))?;

    let format_version = obj
        .get("formatVersion")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| invalid("modrinth.index.json 缺少 formatVersion 或类型非法"))?;
    if format_version != 1 {
        return Err(invalid(format!(
            "不支持的整合包 formatVersion：{format_version}（当前仅支持 1）"
        )));
    }
    let game = obj
        .get("game")
        .and_then(|v| v.as_str())
        .ok_or_else(|| invalid("modrinth.index.json 缺少 game"))?;
    if game != "minecraft" {
        return Err(invalid(format!(
            "不支持的整合包 game 取值：{game}（当前仅支持 minecraft）"
        )));
    }
    let name = obj
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            file.name
                .rsplit_once('.')
                .map(|(stem, _)| stem.to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "整合包".to_string())
        });
    let version_id = obj
        .get("versionId")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let summary = obj
        .get("summary")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    // dependencies：官方已登记 5 个 key，未知 key 忽略并记录（不崩）。
    let deps = obj
        .get("dependencies")
        .and_then(|v| v.as_object())
        .ok_or_else(|| invalid("modrinth.index.json 缺少 dependencies 对象"))?;
    let mut unknown_dependencies: Vec<String> = Vec::new();
    let mut minecraft_version: Option<String> = None;
    let mut loader_present: Vec<(&'static str, String, &'static str)> = Vec::new();
    for (k, v) in deps {
        let known_loader = LOADER_DEP_KEYS.iter().find(|(key, _)| *key == k.as_str());
        if k == "minecraft" {
            let s = v
                .as_str()
                .ok_or_else(|| invalid("dependencies.minecraft 必须是字符串"))?;
            minecraft_version = Some(validate_simple_version(s, "minecraft")?);
        } else if let Some((key, loader_type)) = known_loader {
            if !loader_present.is_empty() {
                let other = loader_present.iter().map(|(k, _, _)| *k).collect::<Vec<_>>().join(" 与 ");
                return Err(invalid(format!(
                    "整合包同时声明了多个加载器：{other} 与 {key}（无法确定用哪一个，拒绝自动猜测）"
                )));
            }
            let s = v
                .as_str()
                .ok_or_else(|| invalid(format!("dependencies.{key} 必须是字符串")))?;
            let ver = validate_simple_version(s, key)?;
            loader_present.push((key, ver, *loader_type));
        } else {
            unknown_dependencies.push(k.clone());
        }
    }
    let minecraft_version = minecraft_version
        .ok_or_else(|| invalid("dependencies 缺少 minecraft 版本声明"))?;
    if loader_present.len() > 1 {
        let names: Vec<&str> = loader_present.iter().map(|(k, _, _)| *k).collect();
        return Err(invalid(format!(
            "整合包同时声明了多个加载器：{}（无法确定用哪一个，拒绝自动猜测）",
            names.join(" 与 ")
        )));
    }
    let (loader_type, loader_version) = match loader_present.pop() {
        Some((_, ver, lt)) => (lt.to_string(), ver),
        None => ("vanilla".to_string(), String::new()),
    };

    // files[]：逐条校验 path / hashes / downloads / env / fileSize。
    let files_val = obj
        .get("files")
        .and_then(|v| v.as_array())
        .ok_or_else(|| invalid("modrinth.index.json 缺少 files 数组"))?;
    let files_total = files_val.len();
    let mut files: Vec<PackFile> = Vec::new();
    let mut skipped_files: Vec<SkippedFileOut> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut download_bytes: u64 = 0;
    for (idx, item) in files_val.iter().enumerate() {
        let fobj = item
            .as_object()
            .ok_or_else(|| invalid(format!("files[{idx}] 必须是对象")))?;
        let raw_path = fobj
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| invalid(format!("files[{idx}] 缺少 path")))?;
        let rel = archive::safe_rel_path(raw_path)
            .map_err(|e| invalid(format!("files[{idx}] path 非法（{raw_path}）：{}", e.message)))?;
        let normalized_path = rel.to_string_lossy().replace('\\', "/");
        if !seen_paths.insert(normalized_path.clone()) {
            return Err(invalid(format!(
                "files[] 存在重复 path：{normalized_path}"
            )));
        }

        let hashes = fobj
            .get("hashes")
            .and_then(|v| v.as_object())
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::HashMismatch,
                    format!("files[{idx}]（{normalized_path}）缺少 hashes 对象"),
                )
            })?;
        let sha1 = hashes
            .get("sha1")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let sha512 = hashes
            .get("sha512")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !is_hex(sha1, 40) || !is_hex(sha512, 128) {
            return Err(ApiError::new(
                ErrorCode::HashMismatch,
                format!(
                    "files[{idx}]（{normalized_path}）缺少合法 sha1/sha512（官方要求两者必须同时存在，拒绝放行）"
                ),
            ));
        }

        let downloads_val = fobj
            .get("downloads")
            .and_then(|v| v.as_array())
            .ok_or_else(|| invalid(format!("files[{idx}]（{normalized_path}）缺少 downloads 数组")))?;
        let mut downloads: Vec<String> = Vec::new();
        for u in downloads_val {
            let url = u
                .as_str()
                .ok_or_else(|| invalid(format!("files[{idx}] downloads 元素必须是字符串")))?;
            if url.chars().any(|c| c.is_whitespace()) {
                return Err(invalid(format!(
                    "files[{idx}]（{normalized_path}）下载地址含未编码空白：{url}"
                )));
            }
            let lower = url.to_ascii_lowercase();
            if !(lower.starts_with("http://") || lower.starts_with("https://")) {
                return Err(invalid(format!(
                    "files[{idx}]（{normalized_path}）下载地址协议非法（仅允许 http/https）：{url}"
                )));
            }
            downloads.push(url.to_string());
        }
        if downloads.is_empty() {
            return Err(invalid(format!(
                "files[{idx}]（{normalized_path}）downloads 为空"
            )));
        }

        let file_size = match fobj.get("fileSize") {
            None | Some(Value::Null) => 0u64,
            Some(v) => v.as_u64().ok_or_else(|| {
                invalid(format!(
                    "files[{idx}]（{normalized_path}）fileSize 非法（应为非负整数）"
                ))
            })?,
        };

        // env：可选；缺省按两端都要。客户端只看 env.client。
        let mut client_env: Option<String> = None;
        if let Some(env_val) = fobj.get("env") {
            if !env_val.is_null() {
                let env_obj = env_val.as_object().ok_or_else(|| {
                    invalid(format!("files[{idx}]（{normalized_path}）env 必须是对象"))
                })?;
                for side in ["client", "server"] {
                    if let Some(v) = env_obj.get(side) {
                        let s = v.as_str().ok_or_else(|| {
                            invalid(format!(
                                "files[{idx}]（{normalized_path}）env.{side} 必须是字符串"
                            ))
                        })?;
                        if !matches!(s, "required" | "optional" | "unsupported") {
                            return Err(invalid(format!(
                                "files[{idx}]（{normalized_path}）env.{side} 取值非法：{s}（应为 required | optional | unsupported）"
                            )));
                        }
                        if side == "client" {
                            client_env = Some(s.to_string());
                        }
                    }
                }
            }
        }
        if client_env.as_deref() == Some("unsupported") {
            skipped_files.push(SkippedFileOut {
                path: normalized_path.clone(),
                reason: "env.client=unsupported（客户端跳过）".to_string(),
            });
            continue;
        }
        download_bytes = download_bytes.saturating_add(file_size);
        files.push(PackFile {
            path: normalized_path,
            sha1: sha1.to_ascii_lowercase(),
            sha512: sha512.to_ascii_lowercase(),
            downloads,
            file_size,
        });
    }

    Ok(ParsedPack {
        file_path: file.path.clone(),
        file_name: file.name.clone(),
        name,
        version_id,
        summary,
        format_version,
        game: game.to_string(),
        minecraft_version,
        loader_type,
        loader_version,
        unknown_dependencies,
        files_total,
        files,
        skipped_files,
        download_bytes,
        overrides_count,
        client_overrides_count,
        overrides_bytes,
        client_overrides_bytes,
    })
}

// ============================== 服务 ==============================

#[derive(Clone)]
pub struct ModpackService {
    engine: DownloadEngine,
    instances: Arc<InstanceManager>,
    installer: VersionInstaller,
    loaders: LoaderService,
    launcher: Launcher,
    logs: Arc<Logs>,
    tasks: TaskManager,
    file_auth: Arc<FileAuthorizer>,
    busy: Arc<Mutex<HashSet<String>>>,
}

impl ModpackService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        engine: DownloadEngine,
        instances: Arc<InstanceManager>,
        installer: VersionInstaller,
        loaders: LoaderService,
        launcher: Launcher,
        logs: Arc<Logs>,
        tasks: TaskManager,
        file_auth: Arc<FileAuthorizer>,
    ) -> Self {
        Self {
            engine,
            instances,
            installer,
            loaders,
            launcher,
            logs,
            tasks,
            file_auth,
            busy: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    fn resolve_file(&self, file_id: &str) -> Result<FileHandle, ApiError> {
        match self.file_auth.get(file_id, FilePurpose::ImportMrpack) {
            Ok(h) => Ok(h),
            Err(first) => match self.file_auth.get(file_id, FilePurpose::ImportResource) {
                Ok(h) => {
                    let lower = h.name.to_ascii_lowercase();
                    if !lower.ends_with(".zip") {
                        return Err(invalid(
                            "该 fileId 指向的不是整合包文件（请选择 .mrpack 或 .zip）",
                        ));
                    }
                    Ok(h)
                }
                Err(_) => Err(first),
            },
        }
    }

    /// modpack/inspect：解析并返回预览信息，不写盘。
    pub fn inspect(&self, params: &InspectParams) -> Result<InspectOut, ApiError> {
        let handle = self.resolve_file(&params.file_id)?;
        let pack = parse_pack(&handle)?;
        Ok(InspectOut {
            file_name: pack.file_name.clone(),
            name: pack.name.clone(),
            version_id: pack.version_id.clone(),
            summary: pack.summary.clone(),
            format_version: pack.format_version,
            game: pack.game.clone(),
            minecraft_version: pack.minecraft_version.clone(),
            loader_type: pack.loader_type.clone(),
            loader_version: pack.loader_version.clone(),
            unknown_dependencies: pack.unknown_dependencies.clone(),
            files_count: pack.files_total,
            install_files_count: pack.files.len(),
            download_bytes: pack.download_bytes,
            overrides_count: pack.overrides_count,
            client_overrides_count: pack.client_overrides_count,
            skipped_files: pack.skipped_files.clone(),
        })
    }

    /// modpack/install：解析校验 → 新建/复用实例 → 返回 taskId。
    /// 解析与安全校验在创建实例/写盘之前完成（恶意 path 在此阶段拒绝）。
    pub fn install(
        &self,
        authorizer: &DirAuthorizer,
        params: &InstallParams,
    ) -> Result<InstallOut, ApiError> {
        let handle = self.resolve_file(&params.file_id)?;
        let pack = parse_pack(&handle)?;

        let mode = params.target_mode.as_str();
        if mode != "new" && mode != "existing" {
            return Err(invalid(format!(
                "targetMode 取值非法：{}（应为 new | existing）",
                params.target_mode
            )));
        }

        let mut created_instance = false;
        let mut root_existed_before = false;
        let mut versions_dir_existed_before = false;
        let mut prev_record: Option<InstanceRecord> = None;
        let instance_id: String;
        let instance_name: String;
        let root: PathBuf;

        if mode == "new" {
            let dir_id = params
                .dir_id
                .as_deref()
                .ok_or_else(|| invalid("targetMode=new 时必须提供 dirId"))?;
            let storage_mode = params
                .storage_mode
                .as_deref()
                .ok_or_else(|| invalid("targetMode=new 时必须提供 storageMode（shared | isolated）"))?;
            if !matches!(storage_mode, "shared" | "isolated") {
                return Err(invalid(format!(
                    "storageMode 取值非法：{storage_mode}（应为 shared | isolated）"
                )));
            }
            let handle_dir = authorizer.get(dir_id)?;
            let expected = if storage_mode == "shared" {
                crate::authorize::DirPurpose::GameRoot
            } else {
                crate::authorize::DirPurpose::InstanceDir
            };
            if handle_dir.purpose != expected {
                return Err(ApiError::new(
                    ErrorCode::DirNotAuthorized,
                    format!(
                        "dirId 用途与 storageMode 不符：{storage_mode} 需要 {} 用途的句柄",
                        expected.as_str()
                    ),
                ));
            }
            if handle_dir.mode != crate::authorize::DirMode::ReadWrite {
                return Err(ApiError::new(
                    ErrorCode::DirNotAuthorized,
                    "该 dirId 为只读句柄，不能用于创建实例",
                ));
            }
            root = handle_dir.path.clone();
            root_existed_before = root.exists();
            versions_dir_existed_before = root.join("versions").exists();
            if root.exists() && !root.is_dir() {
                return Err(ApiError::new(
                    ErrorCode::InstancePathInvalid,
                    "目标路径不是目录",
                ));
            }
            let base_name = params
                .instance_name
                .as_deref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| pack.name.clone());
            let base_name = if base_name.trim().is_empty() {
                "整合包".to_string()
            } else {
                base_name.trim().to_string()
            };
            let unique_name = self.unique_instance_name(&base_name)?;
            let create_params = CreateParams {
                instance_type: "client".to_string(),
                name: unique_name.clone(),
                dir_id: dir_id.to_string(),
                storage_mode: storage_mode.to_string(),
                version_id: None,
                loader_type: None,
                loader_version: None,
            };
            instance_id = self.instances.create(authorizer, &create_params)?;
            created_instance = true;
            instance_name = unique_name;
        } else {
            let iid = params
                .instance_id
                .as_deref()
                .ok_or_else(|| invalid("targetMode=existing 时必须提供 instanceId"))?;
            let record = self.instances.find(iid)?;
            if record.instance_type != "client" {
                return Err(invalid(
                    "整合包安装当前仅支持客户端实例（server 实例暂不支持）",
                ));
            }
            if self.launcher.is_running(iid)
                || self.installer.is_busy(iid)
                || self.is_busy(iid)
            {
                return Err(ApiError::new(
                    ErrorCode::InstanceBusy,
                    "实例正在运行或有安装任务进行中，无法安装整合包",
                ));
            }
            if !record.version_id.is_empty() && record.version_id != pack.minecraft_version {
                return Err(invalid(format!(
                    "整合包需要 Minecraft {}，当前实例版本为 {}；不做跨版本合并，请改用新实例或匹配版本的实例",
                    pack.minecraft_version, record.version_id
                )));
            }
            if record.loader_type != "vanilla" && record.loader_type != pack.loader_type {
                return Err(invalid(format!(
                    "整合包需要加载器 {}，当前实例加载器为 {}；不做跨加载器合并",
                    pack.loader_type, record.loader_type
                )));
            }
            if !record.version_id.is_empty()
                && record.loader_type != "vanilla"
                && record.loader_type != pack.loader_type
            {
                return Err(invalid("实例加载器与整合包声明不一致，拒绝安装"));
            }
            root = PathBuf::from(&record.dir_path);
            instance_id = iid.to_string();
            instance_name = record.name.clone();
            prev_record = Some(record);
        }

        if !self.mark_busy(&instance_id) {
            if created_instance {
                let _ = self.instances.unregister(&instance_id);
                if !root_existed_before {
                    let _ = fs::remove_dir_all(&root);
                }
            }
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "该实例已有整合包安装任务进行中",
            ));
        }
        if !self.installer.try_mark_busy(&instance_id) {
            self.unmark_busy(&instance_id);
            if created_instance {
                let _ = self.instances.unregister(&instance_id);
                if !root_existed_before {
                    let _ = fs::remove_dir_all(&root);
                }
            }
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "该实例已有安装任务进行中",
            ));
        }

        let svc = self.clone();
        let iid = instance_id.clone();
        let job = InstallJob {
            pack,
            instance_id: instance_id.clone(),
            instance_name,
            root,
            created_instance,
            root_existed_before,
            versions_dir_existed_before,
            prev_record,
            existing_mode: mode == "existing",
        };
        let task_id = self.tasks.spawn(true, move |ctl| {
            let res = svc.run_install(job, &ctl);
            svc.installer.unmark_busy(&iid);
            svc.unmark_busy(&iid);
            res
        });
        Ok(InstallOut { task_id })
    }

    fn is_busy(&self, instance_id: &str) -> bool {
        self.busy
            .lock()
            .map(|g| g.contains(instance_id))
            .unwrap_or(false)
    }

    fn mark_busy(&self, instance_id: &str) -> bool {
        match self.busy.lock() {
            Ok(mut g) => g.insert(instance_id.to_string()),
            Err(_) => false,
        }
    }

    fn unmark_busy(&self, instance_id: &str) {
        if let Ok(mut g) = self.busy.lock() {
            g.remove(instance_id);
        }
    }

    fn unique_instance_name(&self, base: &str) -> Result<String, ApiError> {
        let existing = self.instances.list()?;
        let names: HashSet<&str> = existing
            .iter()
            .filter(|i| i.instance_type == "client")
            .map(|i| i.name.as_str())
            .collect();
        if !names.contains(base) {
            return Ok(base.to_string());
        }
        let mut n = 2usize;
        loop {
            let candidate = format!("{base}_{n}");
            if !names.contains(candidate.as_str()) {
                return Ok(candidate);
            }
            n += 1;
            if n > 999 {
                return Err(invalid("同名实例过多，无法生成唯一名称"));
            }
        }
    }
}

struct InstallJob {
    pack: ParsedPack,
    instance_id: String,
    instance_name: String,
    root: PathBuf,
    created_instance: bool,
    root_existed_before: bool,
    versions_dir_existed_before: bool,
    prev_record: Option<InstanceRecord>,
    #[allow(dead_code)]
    existing_mode: bool,
}

// ============================== 进度台账 ==============================

/// 单任务统一字节口径：total 固定，done 只增不减、clamp 到 total。
struct ProgressTracker<'a> {
    ctl: &'a TaskCtl,
    total: u64,
    done: u64,
    phase: Phase,
    started: Instant,
    last_emit: Instant,
}

impl<'a> ProgressTracker<'a> {
    fn new(ctl: &'a TaskCtl, total: u64) -> Self {
        let now = Instant::now();
        Self {
            ctl,
            total: total.max(1),
            done: 0,
            phase: Phase::Install,
            started: now,
            last_emit: now,
        }
    }

    fn set_phase(&mut self, phase: Phase, force: bool) {
        if self.phase != phase || force {
            self.phase = phase;
            self.emit();
        }
    }

    fn add(&mut self, amount: u64) {
        self.done = self.done.saturating_add(amount).min(self.total);
        self.emit();
    }

    fn emit(&mut self) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.started).as_secs_f64();
        let speed = if elapsed > 0.05 {
            (self.done as f64 / elapsed) as u64
        } else {
            0
        };
        self.last_emit = now;
        self.ctl.progress(self.phase, self.done, self.total, speed);
    }

    fn finish(&mut self) {
        self.phase = Phase::Install;
        self.done = self.total;
        self.emit();
    }
}

// ============================== 回滚器 ==============================

struct Overwrite {
    target: PathBuf,
    backup: PathBuf,
    restored: bool,
}

struct Rollback {
    root: PathBuf,
    existing_paths: HashSet<PathBuf>,
    backup_dir: PathBuf,
    backup_dir_created: bool,
    created_files: Vec<PathBuf>,
    created_dirs: Vec<PathBuf>,
    overwrites: Vec<Overwrite>,
    written_files: HashSet<String>,
    overwritten_existing: Vec<String>,
}

fn collect_tree_paths(root: &Path, out: &mut HashSet<PathBuf>) {
    let Ok(rd) = fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        out.insert(path.clone());
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            collect_tree_paths(&path, out);
        }
    }
}

impl Rollback {
    fn new(root: &Path) -> Self {
        let mut existing_paths = HashSet::new();
        collect_tree_paths(root, &mut existing_paths);
        Self {
            root: root.to_path_buf(),
            existing_paths,
            backup_dir: root
                .join(MODPACK_META_DIR)
                .join(format!(".tmp-backup-{}", Uuid::new_v4().simple())),
            backup_dir_created: false,
            created_files: Vec::new(),
            created_dirs: Vec::new(),
            overwrites: Vec::new(),
            written_files: HashSet::new(),
            overwritten_existing: Vec::new(),
        }
    }

    fn ensure_dir_tracked(&mut self, dir: &Path) -> Result<(), ApiError> {
        if dir.exists() {
            if dir.is_dir() {
                return Ok(());
            }
            return Err(invalid(format!("目标路径不是目录：{}", dir.display())));
        }
        if let Some(parent) = dir.parent() {
            self.ensure_dir_tracked(parent)?;
        }
        fs::create_dir(dir).map_err(|e| disk_err("创建目录失败", e))?;
        self.created_dirs.push(dir.to_path_buf());
        Ok(())
    }

    fn ensure_backup_dir(&mut self) -> Result<(), ApiError> {
        if !self.backup_dir_created {
            let meta_dir = self.root.join(MODPACK_META_DIR);
            self.ensure_dir_tracked(&meta_dir)?;
            let parent = self.backup_dir.clone();
            fs::create_dir_all(&parent).map_err(|e| disk_err("创建备份目录失败", e))?;
            self.backup_dir_created = true;
        }
        Ok(())
    }

    /// 把已存在目标移动到备份区并登记；返回 overwrite 下标。
    fn backup_target(&mut self, rel: &str, target: &Path) -> Result<usize, ApiError> {
        self.ensure_backup_dir()?;
        let backup = self.backup_dir.join(rel.replace('\\', "/"));
        if let Some(parent) = backup.parent() {
            fs::create_dir_all(parent).map_err(|e| disk_err("创建备份子目录失败", e))?;
        }
        if backup.exists() {
            let _ = fs::remove_file(&backup);
        }
        fs::rename(target, &backup).map_err(|e| disk_err("备份既有文件失败", e))?;
        self.overwrites.push(Overwrite {
            target: target.to_path_buf(),
            backup,
            restored: false,
        });
        Ok(self.overwrites.len() - 1)
    }

    fn restore_overwrite(&mut self, idx: usize) -> Result<(), ApiError> {
        if idx >= self.overwrites.len() || self.overwrites[idx].restored {
            return Ok(());
        }
        let target = self.overwrites[idx].target.clone();
        let backup = self.overwrites[idx].backup.clone();
        if target.exists() {
            let meta = fs::symlink_metadata(&target).map_err(|e| disk_err("检查目标失败", e))?;
            if meta.is_dir() {
                fs::remove_dir_all(&target).map_err(|e| disk_err("移除本次写入目录失败", e))?;
            } else {
                let _ = fs::remove_file(&target);
            }
        }
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if backup.exists() {
            fs::rename(&backup, &target).map_err(|e| disk_err("恢复备份文件失败", e))?;
        }
        self.overwrites[idx].restored = true;
        Ok(())
    }

    fn record_new_file(&mut self, target: &Path) {
        if !self.created_files.iter().any(|p| p == target) {
            self.created_files.push(target.to_path_buf());
        }
    }

    fn rollback_all(&mut self) {
        // 1) 逆序恢复被覆盖的原有文件
        for idx in (0..self.overwrites.len()).rev() {
            let _ = self.restore_overwrite(idx);
        }
        // 2) 删除本次新建的文件
        for f in self.created_files.iter().rev() {
            let _ = fs::remove_file(f);
        }
        // 3) 先清掉备份目录（它位于 .blockrealm 内，必须先删才能删空父目录）
        if self.backup_dir_created {
            let _ = fs::remove_dir_all(&self.backup_dir);
        }
        // 4) 删除本次新建的空目录（逆序，先深后浅）
        for d in self.created_dirs.iter().rev() {
            let _ = fs::remove_dir(d);
        }
        // 5) 清掉本轮安装器/加载器新写入、但未登记在 create 列表里的路径
        //    （如 libraries/、assets/、versions/、.part 残留）；既有路径一律保留。
        let mut current = HashSet::new();
        collect_tree_paths(&self.root, &mut current);
        let mut fresh: Vec<PathBuf> = current
            .difference(&self.existing_paths)
            .cloned()
            .collect();
        fresh.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for p in fresh {
            if p.is_dir() {
                let _ = fs::remove_dir(&p);
            } else {
                let _ = fs::remove_file(&p);
            }
        }
    }

    fn cleanup_backup_on_success(&mut self) {
        if self.backup_dir_created {
            let _ = fs::remove_dir_all(&self.backup_dir);
            self.backup_dir_created = false;
        }
    }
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

fn hash_matches_existing(path: &Path, file: &PackFile) -> bool {
    if !path.is_file() {
        return false;
    }
    let sha1 = crate::downloader::hash_file(path, HashAlg::Sha1).unwrap_or_default();
    if !sha1.eq_ignore_ascii_case(&file.sha1) {
        return false;
    }
    let sha512 = crate::downloader::hash_file(path, HashAlg::Sha512).unwrap_or_default();
    sha512.eq_ignore_ascii_case(&file.sha512)
}

fn copy_entry_to_file<R: std::io::Read>(entry: &mut R, dest: &Path) -> Result<(), ApiError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| disk_err("创建覆盖层目录失败", e))?;
    }
    let mut out = File::create(dest).map_err(|e| disk_err("写入覆盖层文件失败", e))?;
    io::copy(entry, &mut out).map_err(|e| disk_err("写入覆盖层文件失败", e))?;
    Ok(())
}

impl ModpackService {
    fn run_install(&self, job: InstallJob, ctl: &TaskCtl) -> Result<Value, ApiError> {
        let mut tracker = ProgressTracker::new(ctl, job.pack.progress_total());
        tracker.set_phase(Phase::Install, true);

        let versions_dir = job.root.join("versions");
        let versions_before = list_dirs(&versions_dir);
        let mut rb = Rollback::new(&job.root);
        let result = self.run_install_inner(&job, ctl, &mut tracker, &mut rb);
        match result {
            Ok(out) => {
                rb.cleanup_backup_on_success();
                Ok(out)
            }
            Err(e) => {
                self.logs.write(
                    LogType::App,
                    &format!(
                        "整合包安装失败/取消，开始回滚：instance={} code={} message={}",
                        job.instance_id,
                        e.code.as_str(),
                        e.message
                    ),
                );
                rb.rollback_all();
                // 清理本次安装新建的版本目录（仅新建的）
                for d in list_dirs(&versions_dir) {
                    if !versions_before.contains(&d) && !d.starts_with(".tmp-") {
                        let _ = fs::remove_dir_all(versions_dir.join(&d));
                    }
                }
                if let Some(prev) = &job.prev_record {
                    let _ = self
                        .instances
                        .set_version_with_loader(&job.instance_id, &prev.version_id, Some(&prev.loader_type));
                }
                if job.created_instance {
                    if !job.versions_dir_existed_before {
                        let vd = job.root.join("versions");
                        if fs::read_dir(&vd).map(|mut it| it.next().is_none()).unwrap_or(false) {
                            let _ = fs::remove_dir(&vd);
                        }
                    }
                    if !job.root_existed_before {
                        let _ = fs::remove_dir_all(&job.root);
                    }
                    let _ = self.instances.unregister(&job.instance_id);
                }
                Err(e)
            }
        }
    }

    fn run_install_inner(
        &self,
        job: &InstallJob,
        ctl: &TaskCtl,
        tracker: &mut ProgressTracker,
        rb: &mut Rollback,
    ) -> Result<Value, ApiError> {
        let pack = &job.pack;
        let quiet = ctl.quiet();

        // ---------- 阶段 1：Minecraft 版本 + 加载器（复用现有 versions / loaders 模块） ----------
        ctl.checkpoint()?;
        let mut need_mc = true;
        let mut need_loader = pack.loader_type != "vanilla";
        let mut existing_record: Option<InstanceRecord> = None;
        if let Some(prev) = &job.prev_record {
            let same_version = prev.version_id == pack.minecraft_version;
            if same_version {
                need_mc = false;
            }
            if same_version && prev.loader_type == pack.loader_type {
                need_loader = false;
            }
            existing_record = Some(prev.clone());
        }
        if need_mc {
            ctl.checkpoint()?;
            self.installer.install_into(
                &self.instances,
                &job.root,
                &job.instance_id,
                &pack.minecraft_version,
                None,
                &quiet,
            )?;
        }
        if need_loader {
            ctl.checkpoint()?;
            let rec = self.instances.find(&job.instance_id).map_err(|_| {
                ApiError::new(
                    ErrorCode::InstancePathInvalid,
                    "整合包安装目标实例登记丢失",
                )
            })?;
            self.loaders.install_into(
                &self.instances,
                &rec,
                &job.instance_id,
                &pack.minecraft_version,
                &pack.loader_type,
                &pack.loader_version,
                &quiet,
            )?;
        }
        let _ = existing_record;
        ctl.checkpoint()?;

        // ---------- 阶段 2：files[] 下载并双哈希校验 ----------
        tracker.set_phase(Phase::Download, true);
        let mut installed_files = 0usize;
        let mut failed_files: Vec<FailedFileOut> = Vec::new();
        for file in &pack.files {
            ctl.checkpoint()?;
            let rel = archive::safe_rel_path(&file.path)?;
            let rel_norm = rel.to_string_lossy().replace('\\', "/");
            let dest = job.root.join(&rel);
            if let Some(parent) = dest.parent() {
                rb.ensure_dir_tracked(parent)?;
            }
            // 已存在且双哈希一致 → 跳过下载，视为成功。
            if dest.is_file() && hash_matches_existing(&dest, file) {
                installed_files += 1;
                tracker.add(weight(file.file_size));
                continue;
            }
            let existed_before = dest.exists() || fs::symlink_metadata(&dest).is_ok();
            let mut overwrite_idx: Option<usize> = None;
            let mut created_new = false;
            if existed_before {
                if rb.written_files.contains(&rel_norm) {
                    // 本次安装刚写入（例如重复路径已被拒绝，此处防御）
                } else {
                    let idx = rb.backup_target(&rel_norm, &dest)?;
                    overwrite_idx = Some(idx);
                    if !rb.overwritten_existing.iter().any(|p| p == &rel_norm) {
                        rb.overwritten_existing.push(rel_norm.clone());
                    }
                }
            } else {
                created_new = true;
            }

            let hashes = vec![
                ExpectedHash {
                    alg: HashAlg::Sha1,
                    hex: file.sha1.clone(),
                },
                ExpectedHash {
                    alg: HashAlg::Sha512,
                    hex: file.sha512.clone(),
                },
            ];
            let size_opt = if file.file_size > 0 {
                Some(file.file_size)
            } else {
                None
            };
            let mut attempts: Vec<AttemptOut> = Vec::new();
            let mut ok = false;
            for url in &file.downloads {
                ctl.checkpoint()?;
                match crate::downloader::retry_transient(&quiet, 2, || {
                    self.engine.download_file(url, &dest, &hashes, size_opt, &quiet)
                }) {
                    Ok(()) => {
                        ok = true;
                        break;
                    }
                    Err(e) => {
                        if e.code == ErrorCode::TaskCancelled {
                            return Err(e);
                        }
                        // 磁盘不足按致命错误处理（规则 3：不换源）
                        if e.code == ErrorCode::DiskFull {
                            return Err(e);
                        }
                        attempts.push(AttemptOut {
                            url: url.clone(),
                            host: host_of(url),
                            code: e.code.as_str().to_string(),
                            message: e.message.clone(),
                            detail: e.detail.clone(),
                        });
                    }
                }
            }
            if ok {
                if created_new {
                    rb.record_new_file(&dest);
                }
                rb.written_files.insert(rel_norm);
                installed_files += 1;
            } else {
                // 单文件所有源失败：不拖死整包，汇总失败清单；恢复原文件（若有）
                if let Some(idx) = overwrite_idx {
                    rb.restore_overwrite(idx)?;
                } else if dest.exists() {
                    let _ = fs::remove_file(&dest);
                }
                self.logs.write(
                    LogType::App,
                    &format!(
                        "整合包文件下载失败：path={} 源数={} 错误={}",
                        file.path,
                        attempts.len(),
                        attempts
                            .iter()
                            .map(|a| format!("{}:{}:{}", a.host, a.code, a.message))
                            .collect::<Vec<_>>()
                            .join(" | ")
                    ),
                );
                failed_files.push(FailedFileOut {
                    path: file.path.clone(),
                    attempts,
                });
            }
            tracker.add(weight(file.file_size));
        }

        // ---------- 阶段 3：overrides → client-overrides 解压落位（剥前缀） ----------
        tracker.set_phase(Phase::Extract, true);
        let mut overrides_applied = 0usize;
        let mut client_overrides_applied = 0usize;
        let mut skipped_existing: Vec<String> = Vec::new();
        for (layer_idx, (prefix, is_client)) in [
            (OVERRIDES_PREFIX, false),
            (CLIENT_OVERRIDES_PREFIX, true),
        ]
        .into_iter()
        .enumerate()
        {
            let _ = layer_idx;
            let mut zip = open_zip(&pack.file_path)?;
            let mut indices: Vec<(usize, String, u64)> = Vec::new();
            for i in 0..zip.len() {
                let entry = zip
                    .by_index_raw(i)
                    .map_err(|_| invalid("整合包目录不可读"))?;
                let name = zip_entry_name_normalized(entry.name());
                if !name.starts_with(prefix) || name.ends_with('/') {
                    continue;
                }
                let rel_raw = &name[prefix.len()..];
                indices.push((i, rel_raw.to_string(), entry.size()));
            }
            for (i, rel_raw, size) in indices {
                ctl.checkpoint()?;
                let rel = archive::safe_rel_path(&rel_raw)
                    .map_err(|e| invalid(format!("覆盖层路径非法（{rel_raw}）：{}", e.message)))?;
                let rel_norm = rel.to_string_lossy().replace('\\', "/");
                let dest = job.root.join(&rel);
                if let Some(parent) = dest.parent() {
                    rb.ensure_dir_tracked(parent)?;
                }
                let protected = rel_norm == "options.txt" || rel_norm.starts_with("saves/");
                let dest_exists = dest.exists() || fs::symlink_metadata(&dest).is_ok();
                if dest_exists && !rb.written_files.contains(&rel_norm) {
                    if protected {
                        if !skipped_existing.iter().any(|p| p == &rel_norm) {
                            skipped_existing.push(rel_norm.clone());
                        }
                        tracker.add(weight(size));
                        continue;
                    }
                    let idx = rb.backup_target(&rel_norm, &dest)?;
                    if !rb.overwritten_existing.iter().any(|p| p == &rel_norm) {
                        rb.overwritten_existing.push(rel_norm.clone());
                    }
                    let mut entry = zip
                        .by_index(i)
                        .map_err(|_| invalid("覆盖层条目不可读"))?;
                    copy_entry_to_file(&mut entry, &dest)?;
                    let _ = idx;
                } else {
                    let was_written = rb.written_files.contains(&rel_norm);
                    let mut entry = zip
                        .by_index(i)
                        .map_err(|_| invalid("覆盖层条目不可读"))?;
                    copy_entry_to_file(&mut entry, &dest)?;
                    if !was_written && !dest_exists {
                        rb.record_new_file(&dest);
                    }
                }
                rb.written_files.insert(rel_norm);
                if is_client {
                    client_overrides_applied += 1;
                } else {
                    overrides_applied += 1;
                }
                tracker.add(weight(size));
            }
        }

        // ---------- 阶段 4：写来源元数据 ----------
        tracker.set_phase(Phase::Install, true);
        ctl.checkpoint()?;
        let effective = self.instances.find(&job.instance_id)?;
        let metadata = ModpackMetaFile {
            source: "modrinth".to_string(),
            name: pack.name.clone(),
            version_id: pack.version_id.clone(),
            summary: pack.summary.clone(),
            file_name: pack.file_name.clone(),
            instance_id: job.instance_id.clone(),
            minecraft_version: pack.minecraft_version.clone(),
            loader_type: pack.loader_type.clone(),
            loader_version: pack.loader_version.clone(),
            installed_at: now_ms(),
            files_count: pack.files_total,
            installed_files_count: installed_files,
            skipped_files: pack.skipped_files.clone(),
            overrides_count: pack.overrides_count,
            overrides_applied,
            client_overrides_count: pack.client_overrides_count,
            client_overrides_applied,
            failed_files: failed_files.clone(),
            skipped_existing: skipped_existing.clone(),
            unknown_dependencies: pack.unknown_dependencies.clone(),
        };
        let meta_dir = job.root.join(MODPACK_META_DIR);
        rb.ensure_dir_tracked(&meta_dir)?;
        let meta_path = meta_dir.join(MODPACK_META_FILE);
        let meta_rel = format!("{MODPACK_META_DIR}/{MODPACK_META_FILE}");
        let meta_existed = meta_path.exists();
        if meta_existed && !rb.written_files.contains(&meta_rel) {
            let _ = rb.backup_target(&meta_rel, &meta_path)?;
        }
        let meta_text = serde_json::to_string_pretty(&metadata)
            .map_err(|e| disk_err("整合包元数据序列化失败", e))?;
        fs::write(&meta_path, meta_text).map_err(|e| disk_err("整合包元数据写盘失败", e))?;
        if !meta_existed {
            rb.record_new_file(&meta_path);
        }
        rb.written_files.insert(meta_rel);
        tracker.finish();

        self.logs.write(
            LogType::App,
            &format!(
                "整合包安装完成：instance={} name={} versionId={} files={}/{} failed={} overrides={} clientOverrides={}",
                job.instance_id,
                pack.name,
                pack.version_id,
                installed_files,
                pack.files_total,
                failed_files.len(),
                overrides_applied,
                client_overrides_applied
            ),
        );

        let result = json!({
            "instanceId": job.instance_id,
            "instanceName": job.instance_name,
            "versionId": effective.version_id,
            "minecraftVersion": pack.minecraft_version,
            "loaderType": effective.loader_type,
            "loaderVersion": pack.loader_version,
            "filesCount": pack.files_total,
            "installedFilesCount": installed_files,
            "skippedFiles": pack.skipped_files,
            "failedFiles": failed_files,
            "overridesCount": pack.overrides_count,
            "overridesApplied": overrides_applied,
            "clientOverridesCount": pack.client_overrides_count,
            "clientOverridesApplied": client_overrides_applied,
            "skippedExisting": skipped_existing,
            "overwrittenExisting": rb.overwritten_existing,
            "unknownDependencies": pack.unknown_dependencies,
            "metadataFile": format!("{MODPACK_META_DIR}/{MODPACK_META_FILE}"),
        });
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorize::{DirMode, DirPurpose};
    use crate::downloader::{DownloadSource, Sha1Compat};
    use crate::java::JavaService;
    use crate::task::TaskEvent;
    use crate::testutil::TestDir;
    use crate::versions::VersionListService;
    use serde_json::json;
    use sha2::{Digest, Sha512};
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use zip::write::SimpleFileOptions;

    // ---------- 假 HTTP 服务（可设置延迟/状态） ----------

    #[derive(Clone)]
    struct Resp {
        status: u16,
        body: Vec<u8>,
        delay_ms: u64,
    }

    struct FakeServer {
        base: String,
        resps: Arc<Mutex<HashMap<String, Resp>>>,
    }

    impl FakeServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let resps: Arc<Mutex<HashMap<String, Resp>>> = Arc::new(Mutex::new(HashMap::new()));
            let resps2 = resps.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { break };
                    let resps = resps2.clone();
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
                        let resp = resps
                            .lock()
                            .unwrap()
                            .get(path.trim_start_matches('/'))
                            .cloned()
                            .unwrap_or(Resp {
                                status: 404,
                                body: b"not found".to_vec(),
                                delay_ms: 0,
                            });
                        if resp.delay_ms > 0 {
                            std::thread::sleep(std::time::Duration::from_millis(resp.delay_ms));
                        }
                        let mut head = format!(
                            "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            resp.status,
                            resp.body.len()
                        );
                        head.push_str("");
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(&resp.body);
                    });
                }
            });
            Self {
                base: format!("http://{addr}"),
                resps,
            }
        }

        fn put(&self, path: &str, body: &[u8]) {
            self.resps.lock().unwrap().insert(
                path.trim_start_matches('/').to_string(),
                Resp {
                    status: 200,
                    body: body.to_vec(),
                    delay_ms: 0,
                },
            );
        }

        fn put_slow(&self, path: &str, body: &[u8], delay_ms: u64) {
            self.resps.lock().unwrap().insert(
                path.trim_start_matches('/').to_string(),
                Resp {
                    status: 200,
                    body: body.to_vec(),
                    delay_ms,
                },
            );
        }

        fn put_status(&self, path: &str, status: u16) {
            self.resps.lock().unwrap().insert(
                path.trim_start_matches('/').to_string(),
                Resp {
                    status,
                    body: b"err".to_vec(),
                    delay_ms: 0,
                },
            );
        }
    }

    // ---------- 构造工具 ----------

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

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let f = File::create(path).unwrap();
        let mut w = zip::ZipWriter::new(f);
        let opts = SimpleFileOptions::default();
        for (name, data) in entries {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }

    fn write_pack(path: &Path, index: &Value, extra: &[(&str, &[u8])]) {
        let f = File::create(path).unwrap();
        let mut w = zip::ZipWriter::new(f);
        let opts = SimpleFileOptions::default();
        w.start_file(MODRINTH_INDEX_FILE, opts).unwrap();
        w.write_all(&serde_json::to_vec(index).unwrap()).unwrap();
        for (name, data) in extra {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }

    fn base_index(name: &str) -> Value {
        json!({
            "formatVersion": 1,
            "game": "minecraft",
            "versionId": "1.0.0",
            "name": name,
            "summary": "test pack",
            "dependencies": { "minecraft": "1.20.1" },
            "files": []
        })
    }

    fn file_entry(
        server: &FakeServer,
        path: &str,
        data: &[u8],
        url_path: &str,
        env_client: Option<&str>,
    ) -> Value {
        server.put(url_path, data);
        let mut v = json!({
            "path": path,
            "hashes": { "sha1": sha1_hex(data), "sha512": sha512_hex(data) },
            "downloads": [format!("{}{}", server.base, url_path)],
            "fileSize": data.len()
        });
        if let Some(c) = env_client {
            v["env"] = json!({ "client": c, "server": "required" });
        }
        v
    }

    struct Env {
        _dir: TestDir,
        base: PathBuf,
        root: PathBuf,
        service: ModpackService,
        auth: DirAuthorizer,
        file_auth: Arc<FileAuthorizer>,
        tasks: TaskManager,
        instances: Arc<InstanceManager>,
        server: FakeServer,
        rx: mpsc::Receiver<TaskEvent>,
    }

    fn build_env() -> Env {
        let dir = TestDir::new("modpack-env");
        let base = dir.path();
        let config = base.join("config");
        let log = base.join("log");
        let cache = base.join("cache");
        let data = base.join("data");
        let root = base.join("root");
        for d in [&config, &log, &cache, &data, &root] {
            fs::create_dir_all(d).unwrap();
        }
        let logs = Arc::new(Logs::init(log).unwrap());
        let instances = Arc::new(InstanceManager::load(config.clone()).unwrap());
        let java = Arc::new(
            JavaService::new(config.clone(), cache.clone(), data.clone(), "http://127.0.0.1:9/".to_string())
                .unwrap(),
        );
        let server = FakeServer::start();
        let version_json = serde_json::to_vec(&json!({
            "id": "1.20.1",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "libraries": [],
            "arguments": { "game": [], "jvm": [] }
        }))
        .unwrap();
        server.put("/versions/1.20.1.json", &version_json);
        server.put(
            "/manifest.json",
            &serde_json::to_vec(&json!({
                "versions": [{
                    "id": "1.20.1",
                    "type": "release",
                    "url": format!("{}/versions/1.20.1.json", server.base),
                    "sha1": sha1_hex(&version_json),
                    "releaseTime": "2023-06-12T00:00:00+00:00"
                }]
            }))
            .unwrap(),
        );
        let versions = Arc::new(VersionListService::new(
            cache.clone(),
            format!("{}/manifest.json", server.base),
        ));
        let engine = DownloadEngine::new(
            vec![DownloadSource::official()],
            4,
            vec!["127.0.0.1".to_string()],
        );
        let installer = VersionInstaller::new(engine.clone(), versions.clone(), logs.clone());
        let loaders = LoaderService::new(engine.clone(), installer.clone(), versions.clone(), logs.clone());
        let launcher = Launcher::new(java, logs.clone(), installer.clone());
        let tasks = TaskManager::new();
        let (tx, rx) = mpsc::channel();
        tasks.set_emitter(move |e| {
            let _ = tx.send(e.clone());
        });
        let file_auth = Arc::new(FileAuthorizer::new());
        let service = ModpackService::new(
            engine,
            instances.clone(),
            installer,
            loaders,
            launcher,
            logs,
            tasks.clone(),
            file_auth.clone(),
        );
        Env {
            _dir: dir,
            root,
            base,
            service,
            auth: DirAuthorizer::new(),
            file_auth,
            tasks,
            instances,
            server,
            rx,
        }
    }

    fn sign_pack(env: &Env, name: &str, bytes: &[u8]) -> PathBuf {
        let p = env.base.join(name);
        fs::write(&p, bytes).unwrap();
        p
    }

    fn collect_task(
        rx: &mpsc::Receiver<TaskEvent>,
        task_id: &str,
    ) -> (Vec<crate::task::TaskProgressPayload>, Value) {
        let deadline = Instant::now() + std::time::Duration::from_secs(15);
        let mut progress = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "等待任务完成超时");
            let evt = rx.recv_timeout(left).expect("等待任务事件超时");
            match evt {
                TaskEvent::Progress(p) if p.task_id == task_id => progress.push(p),
                TaskEvent::Done(d) if d.task_id == task_id => return (progress, d.result),
                TaskEvent::Error(e) if e.task_id == task_id => {
                    panic!("任务失败：{} {}", e.code, e.message)
                }
                TaskEvent::Cancelled(c) if c.task_id == task_id => {
                    panic!("任务被意外取消：{}", c.reason)
                }
                _ => {}
            }
        }
    }

    fn wait_until<F: Fn() -> bool>(f: F) {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while Instant::now() < deadline {
            if f() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        panic!("等待状态超时");
    }

    fn assert_monotonic(progress: &[crate::task::TaskProgressPayload]) {
        let mut last_done = 0u64;
        let mut last_total: Option<u64> = None;
        for p in progress {
            assert!(p.done >= last_done, "done 倒退：{} < {}", p.done, last_done);
            if let Some(t) = last_total {
                assert_eq!(p.total, t, "total 在任务中变化");
            } else {
                last_total = Some(p.total);
            }
            assert!(p.done <= p.total, "done 超过 total");
            last_done = p.done;
        }
    }

    // ---------- 测试 ----------

    #[test]
    fn inspect_parses_real_style_pack_and_unknown_deps() {
        let env = build_env();
        let mut idx = base_index("Sample Pack");
        idx["dependencies"] = json!({
            "minecraft": "1.20.1",
            "fabric-loader": "0.16.10",
            "fabric-api": "0.92.2",
            "some-future-key": { "nested": true }
        });
        let data = b"jar-bytes-a";
        idx["files"] = json!([
            file_entry(&env.server, "mods/a.jar", data, "/blob/a.jar", None),
            file_entry(&env.server, "mods/server-only.jar", b"srv", "/blob/srv.jar", Some("unsupported")),
        ]);
        let pack = env.base.join("sample.mrpack");
        write_pack(
            &pack,
            &idx,
            &[
                ("overrides/config/x.cfg", b"base"),
                ("client-overrides/config/x.cfg", b"client"),
                ("server-overrides/config/x.cfg", b"server"),
                ("overrides/mods/bare.jar", b"bare"),
            ],
        );
        let handle = env
            .file_auth
            .pick(FilePurpose::ImportMrpack, pack.clone())
            .unwrap();
        let out = env.service.inspect(&InspectParams { file_id: handle.id }).unwrap();
        assert_eq!(out.name, "Sample Pack");
        assert_eq!(out.minecraft_version, "1.20.1");
        assert_eq!(out.loader_type, "fabric");
        assert_eq!(out.loader_version, "0.16.10");
        assert_eq!(out.files_count, 2);
        assert_eq!(out.install_files_count, 1);
        assert_eq!(out.overrides_count, 2);
        assert_eq!(out.client_overrides_count, 1);
        assert_eq!(out.skipped_files.len(), 1);
        assert_eq!(out.skipped_files[0].path, "mods/server-only.jar");
        assert!(out.unknown_dependencies.contains(&"fabric-api".to_string()));
        assert!(out.unknown_dependencies.contains(&"some-future-key".to_string()));
        assert_eq!(out.download_bytes, data.len() as u64);
    }

    #[test]
    fn rejects_malicious_paths_before_any_write() {
        let env = build_env();
        let dir_id = env
            .auth
            .pick(DirPurpose::InstanceDir, DirMode::ReadWrite, env.root.clone())
            .unwrap()
            .dir_id;
        for (i, bad_path) in ["../evil.jar", "C:/evil.jar", "/abs/evil.jar", "mods\\..\\evil.jar", "mods/./ok.jar"].iter().enumerate() {
            let mut idx = base_index("Evil");
            idx["files"] = json!([{
                "path": bad_path,
                "hashes": { "sha1": "0".repeat(40), "sha512": "0".repeat(128) },
                "downloads": ["https://example.invalid/x.jar"],
                "fileSize": 1
            }]);
            let pack = env.base.join(format!("evil-{i}.mrpack"));
            write_pack(&pack, &idx, &[]);
            let handle = env.file_auth.pick(FilePurpose::ImportMrpack, pack).unwrap();
            let res = env.service.inspect(&InspectParams { file_id: handle.id });
            if *bad_path == "mods/./ok.jar" {
                assert!(res.is_ok());
                println!("[evidence#8] path={bad_path} -> 允许（规范化后仍在实例目录内）");
                continue;
            }
            let err = res.unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidArgument, "path={bad_path}");
            assert!(err.message.contains("path 非法"), "message={}", err.message);
            println!(
                "[evidence#8] path={bad_path} -> code={} message={}",
                err.code.as_str(),
                err.message
            );
        }
        // 恶意包在 install 同步阶段被拒：不得创建实例或写盘
        let mut idx = base_index("Evil Install");
        idx["files"] = json!([{
            "path": "../evil.jar",
            "hashes": { "sha1": "0".repeat(40), "sha512": "0".repeat(128) },
            "downloads": ["https://example.invalid/x.jar"],
            "fileSize": 1
        }]);
        let pack = env.base.join("evil-install.mrpack");
        write_pack(&pack, &idx, &[]);
        let handle = env.file_auth.pick(FilePurpose::ImportMrpack, pack).unwrap();
        let err = env
            .service
            .install(
                &env.auth,
                &InstallParams {
                    file_id: handle.id,
                    target_mode: "new".to_string(),
                    instance_id: None,
                    dir_id: Some(dir_id),
                    storage_mode: Some("isolated".to_string()),
                    instance_name: None,
                },
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert!(env.instances.list().unwrap().is_empty());
        assert_eq!(fs::read_dir(&env.root).unwrap().count(), 0);
        println!(
            "[evidence#8] install ../evil.jar -> code={} message={}；实例数={} 根目录条目数={}",
            err.code.as_str(),
            err.message,
            env.instances.list().unwrap().len(),
            fs::read_dir(&env.root).unwrap().count()
        );
    }

    #[test]
    fn missing_sha512_or_sha1_is_hash_mismatch() {
        let env = build_env();
        let mut idx = base_index("No Hash");
        idx["files"] = json!([{
            "path": "mods/a.jar",
            "hashes": { "sha1": "0".repeat(40) },
            "downloads": ["https://example.invalid/a.jar"],
            "fileSize": 1
        }]);
        let pack = env.base.join("nohash.mrpack");
        write_pack(&pack, &idx, &[]);
        let handle = env.file_auth.pick(FilePurpose::ImportMrpack, pack).unwrap();
        let err = env
            .service
            .inspect(&InspectParams { file_id: handle.id })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::HashMismatch);
        assert!(err.message.contains("mods/a.jar"));
        assert!(err.message.contains("sha1/sha512"));
    }

    #[test]
    fn multiple_loaders_rejected_with_names() {
        let env = build_env();
        let mut idx = base_index("Two Loaders");
        idx["dependencies"] = json!({
            "minecraft": "1.20.1",
            "fabric-loader": "0.16.10",
            "forge": "47.3.0"
        });
        let pack = env.base.join("two-loaders.mrpack");
        write_pack(&pack, &idx, &[]);
        let handle = env.file_auth.pick(FilePurpose::ImportMrpack, pack).unwrap();
        let err = env
            .service
            .inspect(&InspectParams { file_id: handle.id })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert!(err.message.contains("forge"));
        assert!(err.message.contains("fabric-loader"));
    }

    #[test]
    fn curseforge_and_plain_zip_are_rejected_with_actionable_messages() {
        let env = build_env();
        let cf = env.base.join("cf-pack.zip");
        make_zip(
            &cf,
            &[
                ("manifest.json", br#"{"minecraft":{"version":"1.20.1"},"files":[]}"#),
                ("overrides/config/x.cfg", b"x"),
            ],
        );
        let h1 = env.file_auth.pick(FilePurpose::ImportResource, cf).unwrap();
        let e1 = env
            .service
            .inspect(&InspectParams { file_id: h1.id })
            .unwrap_err();
        assert_eq!(e1.code, ErrorCode::InvalidArgument);
        assert!(e1.message.contains("CurseForge"));
        assert!(e1.message.contains("manifest.json"));
        assert!(e1.message.contains("modrinth.index.json"));
        println!(
            "[evidence#7] CurseForge zip -> code={} message={}",
            e1.code.as_str(),
            e1.message
        );

        let plain = env.base.join("plain.zip");
        make_zip(&plain, &[("readme.txt", b"hello")]);
        let h2 = env.file_auth.pick(FilePurpose::ImportResource, plain).unwrap();
        let e2 = env
            .service
            .inspect(&InspectParams { file_id: h2.id })
            .unwrap_err();
        assert_eq!(e2.code, ErrorCode::InvalidArgument);
        assert!(e2.message.contains("modrinth.index.json"));
        println!(
            "[evidence#7] 普通 zip -> code={} message={}",
            e2.code.as_str(),
            e2.message
        );
    }

    #[test]
    fn install_new_instance_layers_overrides_skips_unsupported_and_records_meta() {
        let env = build_env();
        let mut idx = base_index("Flow Pack");
        idx["files"] = json!([
            file_entry(&env.server, "mods/a.jar", b"AAAA", "/blob/a.jar", None),
            file_entry(&env.server, "mods/optional.jar", b"OPT", "/blob/opt.jar", Some("optional")),
            file_entry(&env.server, "mods/client-skip.jar", b"SKIP", "/blob/skip.jar", Some("unsupported")),
            file_entry(&env.server, "mods/default-env.jar", b"DEF", "/blob/def.jar", None),
        ]);
        let pack_path = env.base.join("flow.mrpack");
        write_pack(
            &pack_path,
            &idx,
            &[
                ("overrides/config/x.cfg", b"base"),
                ("overrides/options.txt", b"pack-options"),
                ("overrides/mods/bare.jar", b"BARE"),
                ("client-overrides/config/x.cfg", b"client"),
                ("client-overrides/options.txt", b"client-options"),
                ("server-overrides/config/x.cfg", b"server"),
                ("server-overrides/config/server-only.cfg", b"srv"),
            ],
        );
        let handle = env.file_auth.pick(FilePurpose::ImportMrpack, pack_path).unwrap();
        let dir_id = env
            .auth
            .pick(DirPurpose::InstanceDir, DirMode::ReadWrite, env.root.clone())
            .unwrap()
            .dir_id;
        let out = env
            .service
            .install(
                &env.auth,
                &InstallParams {
                    file_id: handle.id,
                    target_mode: "new".to_string(),
                    instance_id: None,
                    dir_id: Some(dir_id),
                    storage_mode: Some("isolated".to_string()),
                    instance_name: None,
                },
            )
            .unwrap();
        let (progress, result) = collect_task(&env.rx, &out.task_id);
        assert_monotonic(&progress);
        assert!(!progress.is_empty());
        let last = progress.last().unwrap();
        assert_eq!(last.done, last.total);
        assert!(progress.iter().any(|p| p.done == 0));

        // 落位校验：前缀被剥掉；overrides → client-overrides 分层；server-overrides 不应用
        assert_eq!(fs::read(env.root.join("config/x.cfg")).unwrap(), b"client");
        assert_eq!(fs::read(env.root.join("options.txt")).unwrap(), b"client-options");
        assert_eq!(fs::read(env.root.join("mods/a.jar")).unwrap(), b"AAAA");
        assert_eq!(fs::read(env.root.join("mods/optional.jar")).unwrap(), b"OPT");
        assert_eq!(fs::read(env.root.join("mods/default-env.jar")).unwrap(), b"DEF");
        assert_eq!(fs::read(env.root.join("mods/bare.jar")).unwrap(), b"BARE");
        assert!(!env.root.join("mods/client-skip.jar").exists());
        assert!(!env.root.join("config/server-only.cfg").exists());
        assert!(!env.root.join("overrides").exists());
        assert!(!env.root.join("client-overrides").exists());
        assert!(!env.root.join("server-overrides").exists());

        // 结果与元数据
        assert_eq!(result["skippedFiles"].as_array().unwrap().len(), 1);
        assert_eq!(result["skippedFiles"][0]["path"], "mods/client-skip.jar");
        assert_eq!(result["failedFiles"].as_array().unwrap().len(), 0);
        assert_eq!(result["clientOverridesApplied"], 2);
        assert_eq!(result["overridesApplied"], 3);
        let meta_path = env.root.join(".blockrealm/modpack.json");
        assert!(meta_path.is_file());
        let meta: ModpackMetaFile =
            serde_json::from_slice(&fs::read(&meta_path).unwrap()).unwrap();
        assert_eq!(meta.name, "Flow Pack");
        assert_eq!(meta.version_id, "1.0.0");
        assert_eq!(meta.files_count, 4);
        assert!(meta.installed_at > 0);
        assert_eq!(meta.overrides_count, 3);
        assert!(meta.failed_files.is_empty());
        assert_eq!(meta.skipped_files.len(), 1);
        let list = env.instances.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Flow Pack");
        assert_eq!(list[0].version_id, "1.20.1");
        assert_eq!(list[0].loader_type, "vanilla");

        fn tree(root: &Path, dir: &Path, out: &mut Vec<String>) {
            let mut entries: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let p = e.path();
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                if p.is_dir() {
                    out.push(format!("{rel}/"));
                    tree(root, &p, out);
                } else {
                    let body = fs::read(&p).unwrap_or_default();
                    out.push(format!("{rel} = {}", String::from_utf8_lossy(&body)));
                }
            }
        }
        let mut t = Vec::new();
        tree(&env.root, &env.root, &mut t);
        println!("[evidence#2] 安装后目录树（overrides→client-overrides，剥前缀；server-overrides 不应用）：");
        for line in &t {
            println!("[evidence#2]   {line}");
        }
        println!("[evidence#3] skippedFiles={}", result["skippedFiles"]);
        println!("[evidence#3] 元数据={}", serde_json::to_string(&meta).unwrap());
    }

    #[test]
    fn single_file_failure_is_collected_with_sources_and_metadata() {
        let env = build_env();
        let mut idx = base_index("Partial Fail");
        let good = file_entry(&env.server, "mods/good.jar", b"GOOD", "/blob/good.jar", None);
        let bad = json!({
            "path": "mods/bad.jar",
            "hashes": { "sha1": "1".repeat(40), "sha512": "2".repeat(128) },
            "downloads": [
                format!("{}/missing-1.jar", env.server.base),
                format!("{}/missing-2.jar", env.server.base)
            ],
            "fileSize": 123
        });
        idx["files"] = json!([good, bad]);
        let pack_path = env.base.join("partial.mrpack");
        write_pack(&pack_path, &idx, &[]);
        let handle = env.file_auth.pick(FilePurpose::ImportMrpack, pack_path).unwrap();
        let dir_id = env
            .auth
            .pick(DirPurpose::InstanceDir, DirMode::ReadWrite, env.root.clone())
            .unwrap()
            .dir_id;
        let out = env
            .service
            .install(
                &env.auth,
                &InstallParams {
                    file_id: handle.id,
                    target_mode: "new".to_string(),
                    instance_id: None,
                    dir_id: Some(dir_id),
                    storage_mode: Some("isolated".to_string()),
                    instance_name: None,
                },
            )
            .unwrap();
        let (_progress, result) = collect_task(&env.rx, &out.task_id);
        assert_eq!(result["installedFilesCount"], 1);
        assert!(env.root.join("mods/good.jar").is_file());
        assert!(!env.root.join("mods/bad.jar").exists());
        let failed = result["failedFiles"].as_array().unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0]["path"], "mods/bad.jar");
        let attempts = failed[0]["attempts"].as_array().unwrap();
        assert_eq!(attempts.len(), 2);
        assert!(attempts[0]["url"].as_str().unwrap().contains("missing-1.jar"));
        assert!(attempts[1]["url"].as_str().unwrap().contains("missing-2.jar"));
        assert!(!attempts[0]["code"].as_str().unwrap().is_empty());
        assert!(!attempts[0]["message"].as_str().unwrap().is_empty());
        let meta: ModpackMetaFile = serde_json::from_slice(
            &fs::read(env.root.join(".blockrealm/modpack.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(meta.failed_files.len(), 1);
        assert_eq!(meta.failed_files[0].path, "mods/bad.jar");
        assert_eq!(meta.failed_files[0].attempts.len(), 2);
        println!("[evidence#9] failedFiles={}", result["failedFiles"]);
    }

    #[test]
    fn existing_instance_protects_user_files_and_rejects_version_mismatch() {
        let env = build_env();
        // 预置 1.19.4 实例，尝试装 1.20.1 包 → 拒绝
        let vdir = env.root.join("versions/1.19.4");
        fs::create_dir_all(&vdir).unwrap();
        fs::write(vdir.join("1.19.4.json"), b"{}").unwrap();
        let dir_id = env
            .auth
            .pick(DirPurpose::InstanceDir, DirMode::ReadWrite, env.root.clone())
            .unwrap()
            .dir_id;
        let iid = env
            .instances
            .create(
                &env.auth,
                &CreateParams {
                    instance_type: "client".to_string(),
                    name: "Old".to_string(),
                    dir_id: dir_id.clone(),
                    storage_mode: "isolated".to_string(),
                    version_id: Some("1.19.4".to_string()),
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap();
        let mut idx = base_index("Mismatch");
        idx["files"] = json!([]);
        let pack = env.base.join("mismatch.mrpack");
        write_pack(&pack, &idx, &[]);
        let handle = env.file_auth.pick(FilePurpose::ImportMrpack, pack).unwrap();
        let err = env
            .service
            .install(
                &env.auth,
                &InstallParams {
                    file_id: handle.id.clone(),
                    target_mode: "existing".to_string(),
                    instance_id: Some(iid.clone()),
                    dir_id: None,
                    storage_mode: None,
                    instance_name: None,
                },
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert!(err.message.contains("1.20.1"));
        assert!(err.message.contains("1.19.4"));

        env.instances.delete(&iid).unwrap();
        // 匹配版本实例（独立根目录）：保护 saves/options.txt，覆盖普通配置
        let root2 = env.base.join("root-match");
        fs::create_dir_all(root2.join("versions/1.20.1")).unwrap();
        fs::write(root2.join("versions/1.20.1/1.20.1.json"), b"{}").unwrap();
        let dir_id2 = env
            .auth
            .pick(DirPurpose::InstanceDir, DirMode::ReadWrite, root2.clone())
            .unwrap()
            .dir_id;
        let iid2 = env
            .instances
            .create(
                &env.auth,
                &CreateParams {
                    instance_type: "client".to_string(),
                    name: "Matched".to_string(),
                    dir_id: dir_id2,
                    storage_mode: "isolated".to_string(),
                    version_id: Some("1.20.1".to_string()),
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap();
        fs::create_dir_all(root2.join("saves/world")).unwrap();
        fs::write(root2.join("saves/world/level.dat"), b"USERLEVEL").unwrap();
        fs::create_dir_all(root2.join("config")).unwrap();
        fs::write(root2.join("options.txt"), b"USEROPTIONS").unwrap();
        fs::write(root2.join("config/existing.cfg"), b"USERCFG").unwrap();
        let mut idx2 = base_index("Existing");
        idx2["files"] = json!([
            file_entry(&env.server, "mods/add.jar", b"ADD", "/blob/add.jar", None)
        ]);
        let pack2 = env.base.join("existing.mrpack");
        write_pack(
            &pack2,
            &idx2,
            &[
                ("overrides/options.txt", b"PACKOPTIONS"),
                ("overrides/saves/world/level.dat", b"PACKLEVEL"),
                ("overrides/config/existing.cfg", b"PACKCFG"),
                ("overrides/config/new.cfg", b"NEWCFG"),
            ],
        );
        let h2 = env.file_auth.pick(FilePurpose::ImportMrpack, pack2).unwrap();
        let out = env
            .service
            .install(
                &env.auth,
                &InstallParams {
                    file_id: h2.id,
                    target_mode: "existing".to_string(),
                    instance_id: Some(iid2.clone()),
                    dir_id: None,
                    storage_mode: None,
                    instance_name: None,
                },
            )
            .unwrap();
        let (_p, result) = collect_task(&env.rx, &out.task_id);
        assert_eq!(fs::read(root2.join("saves/world/level.dat")).unwrap(), b"USERLEVEL");
        assert_eq!(fs::read(root2.join("options.txt")).unwrap(), b"USEROPTIONS");
        assert_eq!(fs::read(root2.join("config/existing.cfg")).unwrap(), b"PACKCFG");
        assert_eq!(fs::read(root2.join("config/new.cfg")).unwrap(), b"NEWCFG");
        assert_eq!(fs::read(root2.join("mods/add.jar")).unwrap(), b"ADD");
        let skipped = result["skippedExisting"].as_array().unwrap();
        assert!(skipped.iter().any(|v| v == "options.txt"));
        assert!(skipped.iter().any(|v| v == "saves/world/level.dat"));
        // 不删用户原文件
        assert!(root2.join("saves/world/level.dat").is_file());
    }

    #[test]
    fn duplicate_pack_name_gets_suffix_and_does_not_overwrite() {
        let env = build_env();
        let mut idx = base_index("Dup Pack");
        idx["files"] = json!([
            file_entry(&env.server, "mods/a.jar", b"A1", "/blob/a.jar", None)
        ]);
        let pack = env.base.join("dup.mrpack");
        write_pack(&pack, &idx, &[]);
        let handle = env.file_auth.pick(FilePurpose::ImportMrpack, pack).unwrap();
        let d1 = env
            .auth
            .pick(DirPurpose::InstanceDir, DirMode::ReadWrite, env.root.clone())
            .unwrap()
            .dir_id;
        let out1 = env
            .service
            .install(
                &env.auth,
                &InstallParams {
                    file_id: handle.id.clone(),
                    target_mode: "new".to_string(),
                    instance_id: None,
                    dir_id: Some(d1),
                    storage_mode: Some("isolated".to_string()),
                    instance_name: None,
                },
            )
            .unwrap();
        let (_p, r1) = collect_task(&env.rx, &out1.task_id);
        assert_eq!(r1["instanceName"], "Dup Pack");
        // 第二次：换一个根目录但同名
        let root2 = env.base.join("root2");
        fs::create_dir_all(&root2).unwrap();
        let d2 = env
            .auth
            .pick(DirPurpose::InstanceDir, DirMode::ReadWrite, root2.clone())
            .unwrap()
            .dir_id;
        let out2 = env
            .service
            .install(
                &env.auth,
                &InstallParams {
                    file_id: handle.id,
                    target_mode: "new".to_string(),
                    instance_id: None,
                    dir_id: Some(d2),
                    storage_mode: Some("isolated".to_string()),
                    instance_name: None,
                },
            )
            .unwrap();
        let (_p, r2) = collect_task(&env.rx, &out2.task_id);
        assert_eq!(r2["instanceName"], "Dup Pack_2");
        let list = env.instances.list().unwrap();
        assert_eq!(list.len(), 2);
        assert!(list.iter().any(|i| i.name == "Dup Pack"));
        assert!(list.iter().any(|i| i.name == "Dup Pack_2"));
        // 第一个实例内容未被覆盖/删除
        assert_eq!(fs::read(env.root.join("mods/a.jar")).unwrap(), b"A1");
        assert_eq!(fs::read(root2.join("mods/a.jar")).unwrap(), b"A1");
    }

    #[test]
    fn cancel_new_instance_rolls_back_and_unregisters() {
        let env = build_env();
        // 新实例目录是用户先选好的空目录时，取消不得删除用户既有内容，也不得留下安装器半成品。
        fs::create_dir_all(env.root.join("libraries")).unwrap();
        fs::write(env.root.join("libraries/user.txt"), b"KEEP").unwrap();
        fs::create_dir_all(env.root.join("config")).unwrap();
        fs::write(env.root.join("config/user.cfg"), b"USER").unwrap();
        let mut idx = base_index("Cancel New");
        idx["files"] = json!([
            file_entry(&env.server, "mods/first.jar", b"FIRST", "/blob/first.jar", None),
            {
                "path": "mods/slow.jar",
                "hashes": { "sha1": sha1_hex(b"SLOWBODY"), "sha512": sha512_hex(b"SLOWBODY") },
                "downloads": [format!("{}/blob/slow.jar", env.server.base)],
                "fileSize": 8
            }
        ]);
        env.server.put_slow("/blob/slow.jar", b"SLOWBODY", 800);
        let pack = env.base.join("cancel-new.mrpack");
        write_pack(
            &pack,
            &idx,
            &[("overrides/config/x.cfg", b"x"), ("client-overrides/config/y.cfg", b"y")],
        );
        let handle = env.file_auth.pick(FilePurpose::ImportMrpack, pack).unwrap();
        let dir_id = env
            .auth
            .pick(DirPurpose::InstanceDir, DirMode::ReadWrite, env.root.clone())
            .unwrap()
            .dir_id;
        let out = env
            .service
            .install(
                &env.auth,
                &InstallParams {
                    file_id: handle.id,
                    target_mode: "new".to_string(),
                    instance_id: None,
                    dir_id: Some(dir_id),
                    storage_mode: Some("isolated".to_string()),
                    instance_name: None,
                },
            )
            .unwrap();
        let iid = env.instances.list().unwrap()[0].instance_id.clone();
        // 等第一条文件完成进度后取消
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "等进度超时");
            let evt = env.rx.recv_timeout(std::time::Duration::from_millis(500)).unwrap();
            if let TaskEvent::Progress(p) = evt {
                if p.task_id == out.task_id && p.phase == Phase::Download && p.done > 0 {
                    break;
                }
            }
        }
        env.tasks.cancel(&out.task_id, false).unwrap();
        wait_until(|| !env.service.is_busy(&iid));
        assert!(env.instances.list().unwrap().is_empty());
        // 根目录只保留用户既有内容，本次创建的文件/目录/安装器半成品全部清理
        let mut left: Vec<String> = fs::read_dir(&env.root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        assert_eq!(left, vec!["config".to_string(), "libraries".to_string()], "取消后残留：{left:?}");
        let mut libs: Vec<String> = fs::read_dir(env.root.join("libraries"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        libs.sort();
        assert_eq!(libs, vec!["user.txt".to_string()]);
        let mut cfgs: Vec<String> = fs::read_dir(env.root.join("config"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        cfgs.sort();
        assert_eq!(cfgs, vec!["user.cfg".to_string()]);
        assert_eq!(fs::read(env.root.join("libraries/user.txt")).unwrap(), b"KEEP");
        assert_eq!(fs::read(env.root.join("config/user.cfg")).unwrap(), b"USER");
    }

    #[test]
    fn cancel_existing_instance_restores_overwritten_and_keeps_user_content() {
        let env = build_env();
        let vdir = env.root.join("versions/1.20.1");
        fs::create_dir_all(&vdir).unwrap();
        fs::write(vdir.join("1.20.1.json"), b"{}").unwrap();
        let dir_id = env
            .auth
            .pick(DirPurpose::InstanceDir, DirMode::ReadWrite, env.root.clone())
            .unwrap()
            .dir_id;
        let iid = env
            .instances
            .create(
                &env.auth,
                &CreateParams {
                    instance_type: "client".to_string(),
                    name: "Keep".to_string(),
                    dir_id,
                    storage_mode: "isolated".to_string(),
                    version_id: Some("1.20.1".to_string()),
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap();
        fs::create_dir_all(env.root.join("mods")).unwrap();
        fs::create_dir_all(env.root.join("saves/world")).unwrap();
        fs::write(env.root.join("mods/user.jar"), b"ORIGINAL").unwrap();
        fs::write(env.root.join("options.txt"), b"USEROPT").unwrap();
        fs::write(env.root.join("saves/world/level.dat"), b"USERLEVEL").unwrap();

        let mut idx = base_index("Cancel Existing");
        idx["files"] = json!([
            {
                "path": "mods/user.jar",
                "hashes": { "sha1": sha1_hex(b"PACKJAR"), "sha512": sha512_hex(b"PACKJAR") },
                "downloads": [format!("{}/blob/user.jar", env.server.base)],
                "fileSize": 7
            },
            {
                "path": "mods/slow.jar",
                "hashes": { "sha1": sha1_hex(b"SLOWBODY"), "sha512": sha512_hex(b"SLOWBODY") },
                "downloads": [format!("{}/blob/slow2.jar", env.server.base)],
                "fileSize": 8
            }
        ]);
        env.server.put("/blob/user.jar", b"PACKJAR");
        env.server.put_slow("/blob/slow2.jar", b"SLOWBODY", 800);
        let pack = env.base.join("cancel-existing.mrpack");
        write_pack(&pack, &idx, &[]);
        let handle = env.file_auth.pick(FilePurpose::ImportMrpack, pack).unwrap();
        let out = env
            .service
            .install(
                &env.auth,
                &InstallParams {
                    file_id: handle.id,
                    target_mode: "existing".to_string(),
                    instance_id: Some(iid.clone()),
                    dir_id: None,
                    storage_mode: None,
                    instance_name: None,
                },
            )
            .unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "等进度超时");
            let evt = env.rx.recv_timeout(std::time::Duration::from_millis(500)).unwrap();
            if let TaskEvent::Progress(p) = evt {
                if p.task_id == out.task_id && p.phase == Phase::Download && p.done > 0 {
                    break;
                }
            }
        }
        env.tasks.cancel(&out.task_id, false).unwrap();
        wait_until(|| !env.service.is_busy(&iid));
        // 用户原有内容恢复/未受损
        assert_eq!(fs::read(env.root.join("mods/user.jar")).unwrap(), b"ORIGINAL");
        assert_eq!(fs::read(env.root.join("options.txt")).unwrap(), b"USEROPT");
        assert_eq!(fs::read(env.root.join("saves/world/level.dat")).unwrap(), b"USERLEVEL");
        assert!(!env.root.join("mods/slow.jar").exists());
        assert!(!env.root.join(".blockrealm/modpack.json").exists());
        assert!(!env.root.join(".blockrealm").exists());
        // 实例登记仍在
        let list = env.instances.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].version_id, "1.20.1");
    }
}
