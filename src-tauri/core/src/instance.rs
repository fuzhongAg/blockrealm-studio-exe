//! 实例管理（1.3.3）：launcher/scan_game_dir + instance/create / list / delete / switch。
//!
//! - instanceId 为 36 位 UUID（Uuid v4），登记落盘在应用配置目录，重启后仍有效；
//! - instance/switch 把“当前操作上下文”写入应用配置目录，重启后保持；
//! - 目录安全按 1.3.14：一切路径只能来自 dirId 句柄，禁止外部传入路径；
//! - 扫描只读、只出建议（不签发 javaId），识别依据是版本 JSON 内容，不靠目录名猜测。

use crate::authorize::{mask_home, DirAuthorizer, DirMode, DirPurpose};
use crate::error::{ApiError, ErrorCode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use uuid::Uuid;

/// loaderType 七值枚举（vanilla 表示尚未安装加载器，不返回空串）。
pub const LOADER_TYPES: [&str; 7] = ["vanilla", "fabric", "forge", "neoforge", "quilt", "paper", "spigot"];

/// 版本 type 四值（scan_game_dir 与 list_available_versions 共用）。
pub const VERSION_TYPES: [&str; 4] = ["release", "snapshot", "old_beta", "old_alpha"];

/// 登记文件名（<config>/instances.json）。
pub const REGISTRY_FILE: &str = "instances.json";
/// 当前实例文件名（<config>/current_instance.json）。
pub const CURRENT_FILE: &str = "current_instance.json";

// ============================== 出参结构 ==============================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedVersion {
    pub version_id: String,
    /// release | snapshot | old_beta | old_alpha（取自版本 JSON 的 type 字段）。
    #[serde(rename = "type")]
    pub kind: String,
    pub loader_type: String,
    pub loader_version: String,
    pub inherits_from: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JavaCandidate {
    pub java_path_masked: String,
    pub major: i32,
    pub vendor: String,
    pub arch: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceState {
    pub libraries: bool,
    pub assets: bool,
    pub asset_index: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanOut {
    pub versions: Vec<ScannedVersion>,
    pub java_candidates: Vec<JavaCandidate>,
    pub resource_state: ResourceState,
    pub detected_loaders: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceOut {
    pub instance_id: String,
    pub instance_type: String,
    pub name: String,
    pub version_id: String,
    pub loader_type: String,
    pub storage_mode: String,
    pub dir_path_masked: String,
    pub created_at: i64,
}

// ============================== 入参结构 ==============================

/// instance/create 入参（1.3.3）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateParams {
    pub instance_type: String,
    pub name: String,
    pub dir_id: String,
    pub storage_mode: String,
    pub version_id: Option<String>,
    pub loader_type: Option<String>,
    pub loader_version: Option<String>,
}

// ============================== 登记记录 ==============================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstanceRecord {
    pub(crate) instance_id: String,
    pub(crate) instance_type: String,
    pub(crate) name: String,
    pub(crate) version_id: String,
    pub(crate) loader_type: String,
    pub(crate) storage_mode: String,
    pub(crate) dir_path: String,
    pub(crate) created_at: i64,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct RegistryFile {
    #[serde(default)]
    instances: Vec<InstanceRecord>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CurrentFile {
    #[serde(rename = "instanceId")]
    instance_id: String,
}

struct ManagerState {
    instances: Vec<InstanceRecord>,
    current: Option<String>,
}

/// 实例管理器：登记持久化在 <config>/instances.json，当前实例在 <config>/current_instance.json。
pub struct InstanceManager {
    config_dir: PathBuf,
    state: Mutex<ManagerState>,
}

impl InstanceManager {
    /// 从配置目录装载（应用启动时调用；文件不存在按全新状态）。
    pub fn load(config_dir: PathBuf) -> std::io::Result<Self> {
        let registry_path = config_dir.join(REGISTRY_FILE);
        let instances = match fs::read_to_string(&registry_path) {
            Ok(text) => serde_json::from_str::<RegistryFile>(&text)
                .map(|r| r.instances)
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        let current_path = config_dir.join(CURRENT_FILE);
        let current = fs::read_to_string(&current_path)
            .ok()
            .and_then(|text| serde_json::from_str::<CurrentFile>(&text).ok())
            .map(|c| c.instance_id);
        Ok(Self {
            config_dir,
            state: Mutex::new(ManagerState { instances, current }),
        })
    }

    fn save_registry(&self) -> Result<(), ApiError> {
        let guard = self.state.lock().map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
        })?;
        let file = RegistryFile {
            instances: guard.instances.clone(),
        };
        let text = serde_json::to_string_pretty(&file).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("实例登记序列化失败：{e}"))
        })?;
        fs::write(self.config_dir.join(REGISTRY_FILE), text).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("实例登记写盘失败：{e}"))
        })
    }

    fn save_current(&self, instance_id: &str) -> Result<(), ApiError> {
        let text = serde_json::to_string(&CurrentFile {
            instance_id: instance_id.to_string(),
        })
        .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("当前实例序列化失败：{e}")))?;
        fs::write(self.config_dir.join(CURRENT_FILE), text).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("当前实例写盘失败：{e}"))
        })
    }

    /// instance/create：登记新实例，落 versions/ 目录（1.3.3）。
    pub fn create(&self, authorizer: &DirAuthorizer, params: &CreateParams) -> Result<String, ApiError> {
        // 参数与组合校验（Q3：合法组合只有 client+shared、client+isolated、server+isolated）。
        let instance_type = match params.instance_type.as_str() {
            "client" | "server" => params.instance_type.clone(),
            other => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("instanceType 取值非法：{other}（应为 client | server）"),
                ))
            }
        };
        let storage_mode = match params.storage_mode.as_str() {
            "shared" | "isolated" => params.storage_mode.clone(),
            other => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("storageMode 取值非法：{other}（应为 shared | isolated）"),
                ))
            }
        };
        if instance_type == "server" && storage_mode == "shared" {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "服务端实例不支持 storageMode=shared（server.properties、world/、plugins/ 均为单实例私有内容）",
            ));
        }
        let name = params.name.trim();
        if name.is_empty() {
            return Err(ApiError::new(ErrorCode::InvalidArgument, "实例名不能为空"));
        }
        let loader_type = match params.loader_type.as_deref() {
            None | Some("") => "vanilla".to_string(),
            Some(lt) if LOADER_TYPES.contains(&lt) => lt.to_string(),
            Some(other) => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("loaderType 取值非法：{other}（应为七值枚举之一）"),
                ))
            }
        };
        // loaderVersion 仅参与创建参数校验，instance/list 不返回该字段（1.3.3）。
        let _ = &params.loader_version;

        // dirId 用途与 storageMode 匹配（K13：shared 必须 game_root、isolated 必须 instance_dir）。
        let handle = authorizer.get(&params.dir_id)?;
        let expected_purpose = if storage_mode == "shared" {
            DirPurpose::GameRoot
        } else {
            DirPurpose::InstanceDir
        };
        if handle.purpose != expected_purpose {
            return Err(ApiError::new(
                ErrorCode::DirNotAuthorized,
                format!(
                    "dirId 用途与 storageMode 不符：{} 需要 {} 用途的句柄",
                    storage_mode, expected_purpose.as_str()
                ),
            ));
        }
        if handle.mode != DirMode::ReadWrite {
            return Err(ApiError::new(
                ErrorCode::DirNotAuthorized,
                "该 dirId 为只读句柄，不能用于创建实例",
            ));
        }

        // 同名同类型冲突（IMPORT_CONFLICT）。
        {
            let guard = self.state.lock().map_err(|_| {
                ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
            })?;
            if guard
                .instances
                .iter()
                .any(|r| r.instance_type == instance_type && r.name == name)
            {
                return Err(ApiError::new(
                    ErrorCode::ImportConflict,
                    "同名同类型实例已存在，不覆盖既有实例",
                ));
            }
        }

        // 落盘：确保 versions/ 存在（shared 在共用根下、isolated 在实例目录下）。
        let versions_dir = handle.path.join("versions");
        fs::create_dir_all(&versions_dir).map_err(|e| {
            ApiError::new(
                ErrorCode::InstancePathInvalid,
                format!("versions/ 目录不可写，无法登记实例：{e}"),
            )
        })?;

        // 指定了 versionId 时，其版本目录必须已存在（登记要求的目录结构与实际不符 → INSTANCE_PATH_INVALID）。
        let version_id = match params.version_id.as_deref() {
            Some(v) if !v.trim().is_empty() => {
                let json = versions_dir.join(v).join(format!("{v}.json"));
                if !json.is_file() {
                    return Err(ApiError::new(
                        ErrorCode::InstancePathInvalid,
                        format!("versions/{v}/{v}.json 不存在，无法登记该版本"),
                    ));
                }
                v.to_string()
            }
            _ => String::new(),
        };

        let record = InstanceRecord {
            instance_id: Uuid::new_v4().to_string(),
            instance_type,
            name: name.to_string(),
            version_id,
            loader_type,
            storage_mode,
            dir_path: handle.path.to_string_lossy().to_string(),
            created_at: now_ms(),
        };
        {
            let mut guard = self.state.lock().map_err(|_| {
                ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
            })?;
            guard.instances.push(record);
        }
        self.save_registry()?;

        let guard = self.state.lock().map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
        })?;
        Ok(guard.instances.last().map(|r| r.instance_id.clone()).unwrap_or_default())
    }

    /// instance/list：无入参，按 createdAt 倒序（最新在前）。
    pub fn list(&self) -> Result<Vec<InstanceOut>, ApiError> {
        let guard = self.state.lock().map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
        })?;
        let mut out: Vec<InstanceOut> = guard
            .instances
            .iter()
            .map(|r| InstanceOut {
                instance_id: r.instance_id.clone(),
                instance_type: r.instance_type.clone(),
                name: r.name.clone(),
                version_id: r.version_id.clone(),
                loader_type: r.loader_type.clone(),
                storage_mode: r.storage_mode.clone(),
                dir_path_masked: mask_home(Path::new(&r.dir_path)),
                created_at: r.created_at,
            })
            .collect();
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(out)
    }

    /// instance/delete：shared 只删实例自己的 versions/<versionId> 与元数据；
    /// isolated 整个目录私有，整目录删除（二次确认由前端完成，核心层只执行）。
    pub fn delete(&self, instance_id: &str) -> Result<(), ApiError> {
        let record = {
            let guard = self.state.lock().map_err(|_| {
                ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
            })?;
            guard
                .instances
                .iter()
                .find(|r| r.instance_id == instance_id)
                .cloned()
                .ok_or_else(|| ApiError::new(ErrorCode::InstanceNotFound, "实例不存在或不属于当前账户"))?
        };
        let dir = PathBuf::from(&record.dir_path);
        if record.storage_mode == "isolated" {
            fs::remove_dir_all(&dir).map_err(|e| {
                ApiError::new(ErrorCode::PermissionDenied, format!("实例目录删除失败：{e}"))
            })?;
        } else if !record.version_id.is_empty() {
            // shared：共享 libraries/assets 永不自动删除，只删本实例的 versions/<versionId>。
            let target = dir.join("versions").join(&record.version_id);
            if target.is_dir() {
                fs::remove_dir_all(&target).map_err(|e| {
                    ApiError::new(ErrorCode::PermissionDenied, format!("版本目录删除失败：{e}"))
                })?;
            }
        }
        let mut guard = self.state.lock().map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
        })?;
        guard.instances.retain(|r| r.instance_id != instance_id);
        if guard.current.as_deref() == Some(instance_id) {
            guard.current = None;
            let _ = fs::remove_file(self.config_dir.join(CURRENT_FILE));
        }
        drop(guard);
        self.save_registry()?;
        Ok(())
    }

    /// 内部回滚：只移除实例登记（不动磁盘目录），供整合包安装失败/取消时撤销本次新建的实例。
    pub(crate) fn unregister(&self, instance_id: &str) -> Result<(), ApiError> {
        let mut guard = self.state.lock().map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
        })?;
        guard.instances.retain(|r| r.instance_id != instance_id);
        if guard.current.as_deref() == Some(instance_id) {
            guard.current = None;
            let _ = fs::remove_file(self.config_dir.join(CURRENT_FILE));
        }
        drop(guard);
        self.save_registry()
    }

    /// instance/switch：切的是操作上下文，不启停进程、不改实例文件；结果持久化，重启后保持。
    pub fn switch(&self, instance_id: &str) -> Result<(), ApiError> {
        {
            let guard = self.state.lock().map_err(|_| {
                ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
            })?;
            if !guard.instances.iter().any(|r| r.instance_id == instance_id) {
                return Err(ApiError::new(
                    ErrorCode::InstanceNotFound,
                    "实例不存在或不属于当前账户",
                ));
            }
        }
        self.save_current(instance_id)?;
        let mut guard = self.state.lock().map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
        })?;
        guard.current = Some(instance_id.to_string());
        Ok(())
    }

    /// 当前操作上下文（内部能力：重启后从配置目录恢复）。
    pub fn current(&self) -> Option<String> {
        self.state
            .lock()
            .ok()
            .and_then(|g| g.current.clone())
    }

    /// 内部查询：按 instanceId 取登记记录（含真实目录路径，供 install_version / launch_game 使用）。
    pub(crate) fn find(&self, instance_id: &str) -> Result<InstanceRecord, ApiError> {
        let guard = self.state.lock().map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
        })?;
        guard
            .instances
            .iter()
            .find(|r| r.instance_id == instance_id)
            .cloned()
            .ok_or_else(|| ApiError::new(ErrorCode::InstanceNotFound, "实例不存在或不属于当前账户"))
    }

    /// shared 模式下指向同一物理目录的所有实例（资源登记共享用）。
    pub(crate) fn instances_sharing_root(&self, root: &str) -> Vec<String> {
        match self.state.lock() {
            Ok(guard) => guard
                .instances
                .iter()
                .filter(|r| r.storage_mode == "shared" && r.dir_path == root)
                .map(|r| r.instance_id.clone())
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// 内部更新：install_version 成功后把实例的 versionId 指向刚装好的版本。
    pub fn set_version(&self, instance_id: &str, version_id: &str) -> Result<(), ApiError> {
        self.set_version_with_loader(instance_id, version_id, None)
    }

    /// 内部更新：同时写 versionId 与 loaderType（安装加载器版本后调用；loader_type=None 表示不改）。
    pub fn set_version_with_loader(
        &self,
        instance_id: &str,
        version_id: &str,
        loader_type: Option<&str>,
    ) -> Result<(), ApiError> {
        {
            let mut guard = self.state.lock().map_err(|_| {
                ApiError::new(ErrorCode::InvalidArgument, "实例登记状态不可用")
            })?;
            let rec = guard
                .instances
                .iter_mut()
                .find(|r| r.instance_id == instance_id)
                .ok_or_else(|| {
                    ApiError::new(ErrorCode::InstanceNotFound, "实例不存在或不属于当前账户")
                })?;
            rec.version_id = version_id.to_string();
            if let Some(lt) = loader_type {
                rec.loader_type = lt.to_string();
            }
        }
        self.save_registry()
    }
}

// ============================== 扫描 ==============================

/// launcher/scan_game_dir(dirId)：只读扫描授权目录，识别已装版本（1.3.1）。
pub fn scan_game_dir(authorizer: &DirAuthorizer, dir_id: &str) -> Result<ScanOut, ApiError> {
    let handle = authorizer.get(dir_id)?;
    if !matches!(handle.purpose, DirPurpose::GameRoot | DirPurpose::InstanceDir) {
        return Err(ApiError::new(
            ErrorCode::DirNotAuthorized,
            "scan_game_dir 只接受 game_root 或 instance_dir 用途的 dirId",
        ));
    }
    let root = &handle.path;
    let mut versions = Vec::new();
    let mut detected_loaders = Vec::new();
    let versions_dir = root.join("versions");
    if versions_dir.is_dir() {
        for entry in fs::read_dir(&versions_dir).map_err(|e| {
            ApiError::new(ErrorCode::DirNotAuthorized, format!("versions/ 目录不可读：{e}"))
        })? {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let Some(scanned) = scan_version_dir(&entry.path()) else {
                continue;
            };
            if scanned.loader_type != "vanilla" && !detected_loaders.contains(&scanned.loader_type) {
                detected_loaders.push(scanned.loader_type.clone());
            }
            versions.push(scanned);
        }
    }
    Ok(ScanOut {
        versions,
        java_candidates: find_java_candidates(None),
        resource_state: ResourceState {
            libraries: root.join("libraries").is_dir(),
            assets: root.join("assets").is_dir(),
            asset_index: root.join("assets").join("indexes").is_dir(),
        },
        detected_loaders,
    })
}

/// 扫描单个 versions/<versionId>/ 目录：解析 <versionId>.json，识别依据是 JSON 内容（2.1 第 6 条）。
fn scan_version_dir(dir: &Path) -> Option<ScannedVersion> {
    let dir_name = dir.file_name()?.to_str()?.to_string();
    let json_path = dir.join(format!("{dir_name}.json"));
    let text = fs::read_to_string(&json_path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let version_id = json
        .get("id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or(dir_name);
    let kind = json
        .get("type")
        .and_then(|v| v.as_str())
        .filter(|t| VERSION_TYPES.contains(t))
        .unwrap_or("release")
        .to_string();
    let main_class = json
        .get("mainClass")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let inherits_from = json
        .get("inheritsFrom")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let libraries = json
        .get("libraries")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|l| l.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let loader_type = detect_loader(main_class, &version_id, &libraries);
    let loader_version = detect_loader_version(&loader_type, &version_id);
    Some(ScannedVersion {
        version_id,
        kind,
        loader_type,
        loader_version,
        inherits_from,
    })
}

/// 加载器识别：mainClass 与 libraries 特征（2.1 第 6 条：不靠目录命名猜测）。
pub(crate) fn detect_loader(main_class: &str, version_id: &str, libraries: &[String]) -> String {
    if main_class == "net.fabricmc.loader.impl.launch.knot.KnotClient"
        || libraries.iter().any(|n| n.starts_with("net.fabricmc:fabric-loader"))
    {
        return "fabric".into();
    }
    if main_class == "org.quiltmc.loader.impl.launch.knot.KnotClient"
        || libraries.iter().any(|n| n.starts_with("org.quiltmc:quilt-loader"))
    {
        return "quilt".into();
    }
    let has_paper = version_id.contains("paper")
        || libraries.iter().any(|n| n.starts_with("com.destroystokyo.paper"));
    if has_paper {
        return "paper".into();
    }
    let has_spigot = version_id.contains("spigot")
        || version_id.contains("craftbukkit")
        || libraries.iter().any(|n| n.starts_with("org.spigotmc"));
    if has_spigot {
        return "spigot".into();
    }
    let has_forge = main_class.contains("forge")
        || main_class == "cpw.mods.modlauncher.Launcher"
        || main_class == "net.minecraftforge.bootstrap.ForgeBootstrap"
        || libraries
            .iter()
            .any(|n| n.starts_with("net.minecraftforge:") || n.starts_with("net.neoforged:"));
    if has_forge {
        // neoforge 优先：id 或 libraries 带 neoforge 特征。
        if version_id.contains("neoforge") || libraries.iter().any(|n| n.contains("neoforged")) {
            return "neoforge".into();
        }
        return "forge".into();
    }
    "vanilla".into()
}

/// 加载器版本号（best-effort，从版本 JSON 的 id 后缀解析；识别不到为空串）。
pub(crate) fn detect_loader_version(loader_type: &str, version_id: &str) -> String {
    match loader_type {
        "fabric" => {
            let prefix = "fabric-loader-";
            version_id
                .strip_prefix(prefix)
                .and_then(|rest| rest.split('-').next())
                .unwrap_or("")
                .to_string()
        }
        "forge" => version_id
            .split("-forge-")
            .nth(1)
            .unwrap_or("")
            .to_string(),
        "neoforge" => version_id
            .strip_prefix("neoforge-")
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}

/// Java 候选探测：JAVA_HOME/bin/java 与 PATH 中的 java（只出建议，不签发 javaId，1.3.1 (a)）。
/// java_home 参数供测试注入；生产调用传 None（读环境变量 JAVA_HOME）。
pub fn find_java_candidates(java_home: Option<PathBuf>) -> Vec<JavaCandidate> {
    let java_bin = if cfg!(windows) { "java.exe" } else { "java" };
    let mut exes: Vec<PathBuf> = Vec::new();
    let home = java_home.or_else(|| std::env::var_os("JAVA_HOME").map(PathBuf::from));
    if let Some(h) = home {
        exes.push(h.join("bin").join(java_bin));
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&paths) {
            exes.push(p.join(java_bin));
        }
    }
    let mut out = Vec::new();
    for exe in exes {
        if !out.iter().any(|c: &JavaCandidate| c.java_path_masked == mask_home(&exe)) {
            if let Some(c) = probe_java(&exe) {
                out.push(c);
            }
        }
    }
    out
}

/// Java 探测超时：生产 5 秒；测试环境 30 秒（并发测试负载下避免把测试抖动转嫁给生产参数）。
pub(crate) const PROBE_JAVA_TIMEOUT_PROD: Duration = Duration::from_secs(5);
#[cfg(test)]
pub(crate) const PROBE_JAVA_TIMEOUT_TEST: Duration = Duration::from_secs(30);

pub(crate) fn probe_java_timeout() -> Duration {
    #[cfg(test)]
    {
        PROBE_JAVA_TIMEOUT_TEST
    }
    #[cfg(not(test))]
    {
        PROBE_JAVA_TIMEOUT_PROD
    }
}

/// 执行一次 java -version 解析 major / vendor / arch（超时判不可用；生产 5 秒 / 测试 30 秒）。
pub(crate) fn probe_java(exe: &Path) -> Option<JavaCandidate> {
    probe_java_with_timeout(exe, probe_java_timeout())
}

pub(crate) fn probe_java_with_timeout(exe: &Path, timeout: Duration) -> Option<JavaCandidate> {
    if !exe.is_file() {
        return None;
    }
    let mut child = Command::new(exe)
        .arg("-version")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if std::time::Instant::now() > deadline => {
                let _ = child.kill();
                break None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => break None,
        }
    };
    let status = status?;
    if !status.success() {
        return None;
    }
    let mut text = String::new();
    if let Some(mut out) = child.stdout.take() {
        use std::io::Read;
        let _ = out.read_to_string(&mut text);
    }
    if let Some(mut err) = child.stderr.take() {
        use std::io::Read;
        let _ = err.read_to_string(&mut text);
    }
    let lower = text.to_lowercase();
    let major = parse_java_major(&text)?;
    let vendor = if lower.contains("temurin") {
        "temurin"
    } else if lower.contains("openjdk") {
        "openjdk"
    } else if lower.contains("zulu") {
        "zulu"
    } else if lower.contains("corretto") {
        "corretto"
    } else if lower.contains("graalvm") {
        "graalvm"
    } else {
        "unknown"
    }
    .to_string();
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64".to_string(),
        "aarch64" => "aarch64".to_string(),
        other => other.to_string(),
    };
    Some(JavaCandidate {
        java_path_masked: mask_home(exe),
        major,
        vendor,
        arch,
    })
}

/// 从 java -version 输出解析主版本号（形如 version "17.0.10"）。
fn parse_java_major(text: &str) -> Option<i32> {
    let version_marker = text.find("version")?;
    let rest = &text[version_marker..];
    let quote = rest.find('"')?;
    let after = &rest[quote + 1..];
    let num = after.split(|c: char| !c.is_ascii_digit() && c != '.').next()?;
    let major = num.split('.').next()?.parse::<i32>().ok()?;
    // 1.x 老格式（如 1.8.0_301）主版本取第二段。
    if major == 1 {
        num.split('.').nth(1)?.parse::<i32>().ok()
    } else {
        Some(major)
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ============================== 测试 ==============================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorize::DirAuthorizer;
    use crate::testutil::TestDir;

    fn write_version(root: &Path, id: &str, body: &str) {
        let dir = root.join("versions").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{id}.json")), body).unwrap();
    }

    fn test_manager(dir: &TestDir) -> InstanceManager {
        let cfg = dir.path().join("config");
        fs::create_dir_all(&cfg).unwrap();
        InstanceManager::load(cfg).unwrap()
    }

    fn vanilla_json(id: &str) -> String {
        format!(
            r#"{{"id":"{id}","type":"release","mainClass":"net.minecraft.client.main.Main"}}"#
        )
    }

    #[test]
    fn scan_finds_versions_loaders_and_resource_state() {
        let root = TestDir::new("inst-scan");
        write_version(
            &root.path(),
            "1.20.1",
            r#"{"id":"1.20.1","type":"release","mainClass":"net.minecraft.client.main.Main"}"#,
        );
        write_version(
            &root.path(),
            "fabric-loader-0.15.11-1.20.4",
            r#"{"id":"fabric-loader-0.15.11-1.20.4","type":"release","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","inheritsFrom":"1.20.4"}"#,
        );
        write_version(
            &root.path(),
            "a1.0.4",
            r#"{"id":"a1.0.4","type":"old_alpha","mainClass":"net.minecraft.client.Minecraft"}"#,
        );
        fs::create_dir_all(root.path().join("libraries")).unwrap();
        fs::create_dir_all(root.path().join("assets/indexes")).unwrap();

        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::GameRoot, DirMode::ReadWrite, root.path()).unwrap().dir_id;
        let out = scan_game_dir(&auth, &dir_id).unwrap();

        assert_eq!(out.versions.len(), 3);
        let fabric = out.versions.iter().find(|v| v.loader_type == "fabric").unwrap();
        assert_eq!(fabric.version_id, "fabric-loader-0.15.11-1.20.4");
        assert_eq!(fabric.loader_version, "0.15.11");
        assert_eq!(fabric.inherits_from.as_deref(), Some("1.20.4"));
        assert_eq!(fabric.kind, "release");
        let alpha = out.versions.iter().find(|v| v.kind == "old_alpha").unwrap();
        assert_eq!(alpha.loader_type, "vanilla");
        assert_eq!(out.detected_loaders, vec!["fabric"]);
        assert!(out.resource_state.libraries);
        assert!(out.resource_state.assets);
        assert!(out.resource_state.asset_index);
    }

    #[test]
    fn scan_empty_dir_returns_empty_lists_without_error() {
        let root = TestDir::new("inst-scan-empty");
        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::GameRoot, DirMode::Read, root.path()).unwrap().dir_id;
        let out = scan_game_dir(&auth, &dir_id).unwrap();
        assert!(out.versions.is_empty());
        assert!(out.detected_loaders.is_empty());
    }

    #[test]
    fn scan_wrong_purpose_dir_not_authorized() {
        let d = TestDir::new("inst-scan-purpose");
        let auth = DirAuthorizer::new();
        let dir_id = auth
            .pick(DirPurpose::ExportTarget, DirMode::ReadWrite, d.path())
            .unwrap()
            .dir_id;
        let err = scan_game_dir(&auth, &dir_id).unwrap_err();
        assert_eq!(err.code, ErrorCode::DirNotAuthorized);
    }

    #[test]
    fn create_shared_instance_in_clean_dir() {
        let root = TestDir::new("inst-create");
        let cfg = TestDir::new("inst-create-cfg");
        let mgr = test_manager(&cfg);
        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::GameRoot, DirMode::ReadWrite, root.path()).unwrap().dir_id;
        let id = mgr
            .create(
                &auth,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "测试实例".into(),
                    dir_id,
                    storage_mode: "shared".into(),
                    version_id: None,
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap();
        assert_eq!(id.len(), 36, "instanceId 必须是 36 位 UUID");
        Uuid::parse_str(&id).unwrap();
        assert!(root.path().join("versions").is_dir());
        assert!(cfg.path().join("config").join(REGISTRY_FILE).is_file());
        let list = mgr.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].instance_id, id);
        assert_eq!(list[0].name, "测试实例");
        assert_eq!(list[0].instance_type, "client");
        assert_eq!(list[0].storage_mode, "shared");
        assert_eq!(list[0].loader_type, "vanilla");
        assert_eq!(list[0].version_id, "");
    }

    #[test]
    fn create_server_shared_is_invalid_argument() {
        let root = TestDir::new("inst-create-srv");
        let cfg = TestDir::new("inst-create-srv-cfg");
        let mgr = test_manager(&cfg);
        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::GameRoot, DirMode::ReadWrite, root.path()).unwrap().dir_id;
        let err = mgr
            .create(
                &auth,
                &CreateParams {
                    instance_type: "server".into(),
                    name: "开服".into(),
                    dir_id,
                    storage_mode: "shared".into(),
                    version_id: None,
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn create_duplicate_name_is_import_conflict() {
        let root = TestDir::new("inst-create-dup");
        let cfg = TestDir::new("inst-create-dup-cfg");
        let mgr = test_manager(&cfg);
        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::GameRoot, DirMode::ReadWrite, root.path()).unwrap().dir_id;
        let params = CreateParams {
            instance_type: "client".into(),
            name: "同名".into(),
            dir_id: dir_id.clone(),
            storage_mode: "shared".into(),
            version_id: None,
            loader_type: None,
            loader_version: None,
        };
        mgr.create(&auth, &params).unwrap();
        let err = mgr.create(&auth, &params).unwrap_err();
        assert_eq!(err.code, ErrorCode::ImportConflict);
    }

    #[test]
    fn create_wrong_purpose_handle_is_dir_not_authorized() {
        let d = TestDir::new("inst-create-purpose");
        let cfg = TestDir::new("inst-create-purpose-cfg");
        let mgr = test_manager(&cfg);
        let auth = DirAuthorizer::new();
        // instance_dir 用途的句柄配 storageMode=shared → DIR_NOT_AUTHORIZED
        let dir_id = auth.pick(DirPurpose::InstanceDir, DirMode::ReadWrite, d.path()).unwrap().dir_id;
        let err = mgr
            .create(
                &auth,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "实例".into(),
                    dir_id,
                    storage_mode: "shared".into(),
                    version_id: None,
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::DirNotAuthorized);
    }

    #[test]
    fn create_with_read_only_handle_is_dir_not_authorized() {
        let root = TestDir::new("inst-create-ro");
        let cfg = TestDir::new("inst-create-ro-cfg");
        let mgr = test_manager(&cfg);
        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::GameRoot, DirMode::Read, root.path()).unwrap().dir_id;
        let err = mgr
            .create(
                &auth,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "只读".into(),
                    dir_id,
                    storage_mode: "shared".into(),
                    version_id: None,
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::DirNotAuthorized);
    }

    #[test]
    fn create_isolated_with_missing_version_is_instance_path_invalid() {
        let d = TestDir::new("inst-create-isolated");
        let cfg = TestDir::new("inst-create-isolated-cfg");
        let mgr = test_manager(&cfg);
        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::InstanceDir, DirMode::ReadWrite, d.path()).unwrap().dir_id;
        let err = mgr
            .create(
                &auth,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "隔离".into(),
                    dir_id,
                    storage_mode: "isolated".into(),
                    version_id: Some("1.20.1".into()),
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InstancePathInvalid);
    }

    #[test]
    fn create_isolated_with_existing_version_ok() {
        let d = TestDir::new("inst-create-isolated-ok");
        write_version(&d.path(), "1.20.1", &vanilla_json("1.20.1"));
        let cfg = TestDir::new("inst-create-isolated-ok-cfg");
        let mgr = test_manager(&cfg);
        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::InstanceDir, DirMode::ReadWrite, d.path()).unwrap().dir_id;
        let id = mgr
            .create(
                &auth,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "隔离".into(),
                    dir_id,
                    storage_mode: "isolated".into(),
                    version_id: Some("1.20.1".into()),
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap();
        let list = mgr.list().unwrap();
        assert_eq!(list[0].instance_id, id);
        assert_eq!(list[0].version_id, "1.20.1");
    }

    #[test]
    fn switch_persists_across_restart() {
        let root = TestDir::new("inst-switch");
        let cfg = TestDir::new("inst-switch-cfg");
        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::GameRoot, DirMode::ReadWrite, root.path()).unwrap().dir_id;
        let params = CreateParams {
            instance_type: "client".into(),
            name: "切换".into(),
            dir_id,
            storage_mode: "shared".into(),
            version_id: None,
            loader_type: None,
            loader_version: None,
        };
        let id = test_manager(&cfg).create(&auth, &params).unwrap();
        test_manager(&cfg).switch(&id).unwrap();
        assert_eq!(test_manager(&cfg).current().as_deref(), Some(id.as_str()));
        // 模拟重启：从同一配置目录重新装载（含登记与当前实例都还在）。
        let reloaded = InstanceManager::load(cfg.path().join("config")).unwrap();
        assert_eq!(reloaded.current().as_deref(), Some(id.as_str()));
        assert_eq!(reloaded.list().unwrap().len(), 1);
    }

    #[test]
    fn delete_isolated_removes_whole_dir() {
        let d = TestDir::new("inst-del-isolated");
        write_version(&d.path(), "1.20.1", &vanilla_json("1.20.1"));
        let cfg = TestDir::new("inst-del-isolated-cfg");
        let mgr = test_manager(&cfg);
        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::InstanceDir, DirMode::ReadWrite, d.path()).unwrap().dir_id;
        let id = mgr
            .create(
                &auth,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "删".into(),
                    dir_id,
                    storage_mode: "isolated".into(),
                    version_id: Some("1.20.1".into()),
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap();
        mgr.delete(&id).unwrap();
        assert!(!d.path().exists(), "isolated 删除应整目录删除");
        assert!(mgr.list().unwrap().is_empty());
    }

    #[test]
    fn delete_shared_keeps_root_and_removes_own_version() {
        let root = TestDir::new("inst-del-shared");
        write_version(&root.path(), "1.20.1", &vanilla_json("1.20.1"));
        fs::create_dir_all(root.path().join("mods")).unwrap();
        let cfg = TestDir::new("inst-del-shared-cfg");
        let mgr = test_manager(&cfg);
        let auth = DirAuthorizer::new();
        let dir_id = auth.pick(DirPurpose::GameRoot, DirMode::ReadWrite, root.path()).unwrap().dir_id;
        let id = mgr
            .create(
                &auth,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "删".into(),
                    dir_id,
                    storage_mode: "shared".into(),
                    version_id: Some("1.20.1".into()),
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap();
        mgr.delete(&id).unwrap();
        assert!(root.path().exists(), "shared 删除不得删共用根目录");
        assert!(!root.path().join("versions/1.20.1").exists());
        assert!(root.path().join("mods").is_dir(), "shared 的 mods/ 不删");
        assert!(mgr.list().unwrap().is_empty());
    }

    #[test]
    fn delete_or_switch_unknown_instance_not_found() {
        let cfg = TestDir::new("inst-missing");
        let mgr = test_manager(&cfg);
        let missing = Uuid::new_v4().to_string();
        assert_eq!(mgr.delete(&missing).unwrap_err().code, ErrorCode::InstanceNotFound);
        assert_eq!(mgr.switch(&missing).unwrap_err().code, ErrorCode::InstanceNotFound);
    }

    #[test]
    #[cfg(unix)]
    fn java_candidates_probe_fake_java_via_home() {
        let d = TestDir::new("inst-java");
        let bin = d.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let script = bin.join("java");
        fs::write(
            &script,
            "#!/bin/sh\necho 'openjdk version \"17.0.10\" 2024-01-16' >&2\necho 'OpenJDK Runtime Environment Temurin-17.0.10+7' >&2\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let candidates = find_java_candidates(Some(d.path()));
        assert!(
            candidates.iter().any(|c| c.major == 17 && c.vendor == "temurin"),
            "应探测到 fake java：{candidates:?}"
        );
    }

    #[test]
    fn probe_java_timeout_is_5s_in_prod_and_30s_in_tests() {
        assert_eq!(PROBE_JAVA_TIMEOUT_PROD, Duration::from_secs(5));
        #[cfg(test)]
        assert_eq!(probe_java_timeout(), Duration::from_secs(30));
    }
}
