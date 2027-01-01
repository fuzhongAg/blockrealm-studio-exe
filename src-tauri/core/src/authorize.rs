//! 目录授权表（1.3.0 fs/pick_dir + 1.3.14 第一层）。
//!
//! dirId 只能由 pick_dir 签发：句柄与真实路径的映射只存在本表内，前端只拿得到
//! 不透明句柄。伪造、失效或越权一律 DIR_NOT_AUTHORIZED（1.3.0 标识来源约定）。
//!
//! 系统选择器（原生弹窗）由壳层弹出；本模块只接收“用户在系统选择器中实际选中”的路径
//! 并签发句柄，不接受前端传入路径（1.3.0 (a)）。用途与模式的校验规则与 1.3.0 (f) 完全一致；
//! 同一路径重复选择（同 purpose 同 mode）复用既有权柄，不重复生成（1.3.0 (c)）。

use crate::error::{ApiError, ErrorCode};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use uuid::Uuid;

/// 目录用途（1.3.0 (e) 六类）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirPurpose {
    GameRoot,
    InstanceDir,
    ExportTarget,
    TransferTarget,
    TransferSource,
    BackupTarget,
}

impl DirPurpose {
    pub fn as_str(&self) -> &'static str {
        match self {
            DirPurpose::GameRoot => "game_root",
            DirPurpose::InstanceDir => "instance_dir",
            DirPurpose::ExportTarget => "export_target",
            DirPurpose::TransferTarget => "transfer_target",
            DirPurpose::TransferSource => "transfer_source",
            DirPurpose::BackupTarget => "backup_target",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ApiError> {
        match s {
            "game_root" => Ok(DirPurpose::GameRoot),
            "instance_dir" => Ok(DirPurpose::InstanceDir),
            "export_target" => Ok(DirPurpose::ExportTarget),
            "transfer_target" => Ok(DirPurpose::TransferTarget),
            "transfer_source" => Ok(DirPurpose::TransferSource),
            "backup_target" => Ok(DirPurpose::BackupTarget),
            _ => Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("purpose 取值非法：{s}（应为六值枚举之一）"),
            )),
        }
    }
}

/// 访问模式（1.3.0 (f)：read 只允许 game_root / instance_dir / transfer_source）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirMode {
    Read,
    ReadWrite,
}

impl DirMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            DirMode::Read => "read",
            DirMode::ReadWrite => "readwrite",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ApiError> {
        match s {
            "read" => Ok(DirMode::Read),
            "readwrite" => Ok(DirMode::ReadWrite),
            _ => Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("mode 取值非法：{s}（应为 read | readwrite）"),
            )),
        }
    }
}

/// 句柄与真实路径的映射条目（1.3.14 第一层：句柄 → 真实路径 → 授权时间）。
#[derive(Debug, Clone)]
pub struct DirHandle {
    pub id: String,
    pub path: PathBuf,
    pub purpose: DirPurpose,
    pub mode: DirMode,
}

/// 目录授权表：内存持有，随应用生命周期有效。
#[derive(Default)]
pub struct DirAuthorizer {
    handles: RwLock<HashMap<String, DirHandle>>,
}

impl DirAuthorizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// fs/pick_dir：签发 dirId（出参 PickDirOut，与 1.3.0 一致）。
    /// path 必须来自用户在系统选择器中的实际选中（M1 由调用方保证）。
    pub fn pick(
        &self,
        purpose: DirPurpose,
        mode: DirMode,
        path: PathBuf,
    ) -> Result<PickDirOut, ApiError> {
        // 1.3.0 (f)：read 只允许 game_root / instance_dir / transfer_source；
        // export_target / transfer_target / backup_target 传 read 直接 INVALID_ARGUMENT。
        if mode == DirMode::Read
            && !matches!(
                purpose,
                DirPurpose::GameRoot | DirPurpose::InstanceDir | DirPurpose::TransferSource
            )
        {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "该 purpose 不支持 mode=read，请以 readwrite 选择目录",
            ));
        }
        // transfer_source 恒按只读处理（1.3.0 (f)）。
        let mode = if purpose == DirPurpose::TransferSource {
            DirMode::Read
        } else {
            mode
        };
        if !path.is_dir() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "所选路径不是目录或不存在",
            ));
        }
        // 1.3.0 (c)：同一路径重复选择（同 purpose 同 mode）复用既有权柄，不重复生成。
        if let Ok(guard) = self.handles.read() {
            if let Some(existing) = guard
                .values()
                .find(|h| h.path == path && h.purpose == purpose && h.mode == mode)
            {
                return Ok(PickDirOut {
                    dir_id: existing.id.clone(),
                    path_masked: mask_home(&existing.path),
                    mode: existing.mode.as_str().to_string(),
                });
            }
        }
        let id = Uuid::new_v4().to_string();
        let masked = mask_home(&path);
        let handle = DirHandle {
            id: id.clone(),
            path,
            purpose,
            mode,
        };
        if let Ok(mut guard) = self.handles.write() {
            guard.insert(id.clone(), handle);
        }
        Ok(PickDirOut {
            dir_id: id,
            path_masked: masked,
            mode: mode.as_str().to_string(),
        })
    }

    /// 取句柄；伪造、失效或越权一律 DIR_NOT_AUTHORIZED。
    pub fn get(&self, dir_id: &str) -> Result<DirHandle, ApiError> {
        if dir_id.is_empty() || dir_id.len() != 36 || Uuid::parse_str(dir_id).is_err() {
            return Err(ApiError::new(ErrorCode::DirNotAuthorized, "dirId 格式非法"));
        }
        let guard = self.handles.read().map_err(|_| {
            ApiError::new(ErrorCode::DirNotAuthorized, "dirId 无效或已失效")
        })?;
        let handle = guard.get(dir_id).ok_or_else(|| {
            ApiError::new(ErrorCode::DirNotAuthorized, "dirId 无效或已失效")
        })?;
        if !handle.path.is_dir() {
            return Err(ApiError::new(ErrorCode::DirNotAuthorized, "dirId 对应的目录已不存在"));
        }
        Ok(handle.clone())
    }
}

/// 路径脱敏：完整用户目录 → <redacted:path>（与日志脱敏同口径）。
pub fn mask_home(path: &Path) -> String {
    let text = path.to_string_lossy().to_string();
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    if !home.is_empty() {
        text.replace(&home, "<redacted:path>")
    } else {
        text
    }
}

/// fs/pick_dir 出参（1.3.0）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickDirOut {
    pub dir_id: String,
    pub path_masked: String,
    pub mode: String,
}

/// 文件用途（1.3.0 fs/pick_file 八类）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePurpose {
    ImportResource,
    ImportDict,
    ImportProject,
    ImportDatapack,
    ImportStructure,
    ImportMrpack,
    ImportServers,
    ShareFile,
}

impl FilePurpose {
    pub fn as_str(&self) -> &'static str {
        match self {
            FilePurpose::ImportResource => "import_resource",
            FilePurpose::ImportDict => "import_dict",
            FilePurpose::ImportProject => "import_project",
            FilePurpose::ImportDatapack => "import_datapack",
            FilePurpose::ImportStructure => "import_structure",
            FilePurpose::ImportMrpack => "import_mrpack",
            FilePurpose::ImportServers => "import_servers",
            FilePurpose::ShareFile => "share_file",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ApiError> {
        match s {
            "import_resource" => Ok(FilePurpose::ImportResource),
            "import_dict" => Ok(FilePurpose::ImportDict),
            "import_project" => Ok(FilePurpose::ImportProject),
            "import_datapack" => Ok(FilePurpose::ImportDatapack),
            "import_structure" => Ok(FilePurpose::ImportStructure),
            "import_mrpack" => Ok(FilePurpose::ImportMrpack),
            "import_servers" => Ok(FilePurpose::ImportServers),
            "share_file" => Ok(FilePurpose::ShareFile),
            _ => Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("purpose 取值非法：{s}（应为八值枚举之一）"),
            )),
        }
    }

    /// 默认扩展名集合；share_file 无限制返回空。
    pub fn allowed_extensions(&self) -> &'static [&'static str] {
        match self {
            FilePurpose::ImportResource => &[".jar", ".zip"],
            FilePurpose::ImportDict | FilePurpose::ImportProject => &[".json"],
            FilePurpose::ImportDatapack => &[".zip", ".jar"],
            FilePurpose::ImportStructure => &[".nbt", ".mcstructure"],
            FilePurpose::ImportMrpack => &[".mrpack"],
            FilePurpose::ImportServers => &[".mcserver"],
            FilePurpose::ShareFile => &[],
        }
    }

    /// 单文件大小上限（字节，1.3.0 (b)）。
    pub fn max_bytes(&self) -> u64 {
        match self {
            FilePurpose::ImportResource => 2 * 1024 * 1024 * 1024,
            FilePurpose::ImportMrpack => 4 * 1024 * 1024 * 1024,
            FilePurpose::ImportDict
            | FilePurpose::ImportProject
            | FilePurpose::ImportDatapack
            | FilePurpose::ImportStructure => 64 * 1024 * 1024,
            FilePurpose::ImportServers => 1024 * 1024,
            FilePurpose::ShareFile => 100 * 1024 * 1024,
        }
    }
}

/// 文件句柄与真实路径的映射（内存持有，随应用生命周期有效）。
#[derive(Debug, Clone)]
pub struct FileHandle {
    pub id: String,
    pub path: PathBuf,
    pub purpose: FilePurpose,
    pub name: String,
    pub size_bytes: u64,
}

/// 文件授权表：fileId 只能由 fs/pick_file 签发，伪造/用途不符一律 FILE_NOT_AUTHORIZED。
#[derive(Default)]
pub struct FileAuthorizer {
    handles: RwLock<HashMap<String, FileHandle>>,
}

impl FileAuthorizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// 校验前端传入的 filters 并归一为小写扩展名列表。
    /// - import_* 不允许空数组绕过；
    /// - 不允许通配符；
    /// - 扩展名必须落在该用途的默认集合内；
    /// - share_file 忽略 filters（返回空）。
    pub fn normalize_filters(
        purpose: FilePurpose,
        filters: Option<&[String]>,
    ) -> Result<Vec<String>, ApiError> {
        if purpose == FilePurpose::ShareFile {
            return Ok(Vec::new());
        }
        let allowed = purpose.allowed_extensions();
        let defaults: Vec<String> = allowed.iter().map(|s| s.to_string()).collect();
        match filters {
            None => Ok(defaults),
            Some(list) if list.is_empty() => Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "filters 不能为空数组（不能借空数组绕开扩展名过滤）",
            )),
            Some(list) => {
                let mut out = Vec::new();
                for raw in list {
                    let ext = raw.trim().to_ascii_lowercase();
                    if ext.is_empty()
                        || ext.contains('*')
                        || ext.contains('?')
                        || !ext.starts_with('.')
                        || ext.len() < 2
                    {
                        return Err(ApiError::new(
                            ErrorCode::InvalidArgument,
                            format!("filters 含非法扩展名：{raw}"),
                        ));
                    }
                    if !allowed.iter().any(|a| *a == ext) {
                        return Err(ApiError::new(
                            ErrorCode::InvalidArgument,
                            format!("该用途不允许扩展名：{raw}"),
                        ));
                    }
                    if !out.contains(&ext) {
                        out.push(ext);
                    }
                }
                Ok(out)
            }
        }
    }

    /// 签发 fileId（path 必须来自用户在系统选择器中的实际选中）。
    pub fn pick(&self, purpose: FilePurpose, path: PathBuf) -> Result<FileHandle, ApiError> {
        let meta = std::fs::metadata(&path).map_err(|_| {
            ApiError::new(ErrorCode::InvalidArgument, "所选文件不存在或不可读")
        })?;
        if !meta.is_file() {
            return Err(ApiError::new(ErrorCode::InvalidArgument, "所选路径不是文件"));
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if purpose != FilePurpose::ShareFile {
            let lower = name.to_ascii_lowercase();
            let allowed = purpose.allowed_extensions();
            if !allowed.iter().any(|ext| lower.ends_with(ext)) {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "文件扩展名不符合该用途：{name}（允许：{}）",
                        allowed.join(" / ")
                    ),
                ));
            }
        }
        if meta.len() > purpose.max_bytes() {
            return Err(ApiError::new(
                ErrorCode::FileTooLarge,
                format!("文件超过该用途大小上限（{} 字节）", purpose.max_bytes()),
            ));
        }
        if let Ok(guard) = self.handles.read() {
            if let Some(existing) = guard
                .values()
                .find(|h| h.path == path && h.purpose == purpose)
            {
                return Ok(existing.clone());
            }
        }
        let id = Uuid::new_v4().to_string();
        let handle = FileHandle {
            id: id.clone(),
            path,
            purpose,
            name,
            size_bytes: meta.len(),
        };
        if let Ok(mut guard) = self.handles.write() {
            guard.insert(id, handle.clone());
        }
        Ok(handle)
    }

    /// 取句柄并校验用途；伪造、失效、用途不符一律 FILE_NOT_AUTHORIZED。
    pub fn get(&self, file_id: &str, expected: FilePurpose) -> Result<FileHandle, ApiError> {
        if file_id.is_empty() || file_id.len() != 36 || Uuid::parse_str(file_id).is_err() {
            return Err(ApiError::new(ErrorCode::FileNotAuthorized, "fileId 格式非法"));
        }
        let guard = self.handles.read().map_err(|_| {
            ApiError::new(ErrorCode::FileNotAuthorized, "fileId 无效或已失效")
        })?;
        let handle = guard.get(file_id).ok_or_else(|| {
            ApiError::new(ErrorCode::FileNotAuthorized, "fileId 无效或已失效")
        })?;
        if handle.purpose != expected {
            return Err(ApiError::new(
                ErrorCode::FileNotAuthorized,
                format!(
                    "fileId 用途不符：需要 {}，实际为 {}",
                    expected.as_str(),
                    handle.purpose.as_str()
                ),
            ));
        }
        if !handle.path.is_file() {
            return Err(ApiError::new(
                ErrorCode::FileNotAuthorized,
                "fileId 对应的文件已不存在",
            ));
        }
        Ok(handle.clone())
    }
}

/// fs/pick_file 单选出参（1.3.0）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickFileOut {
    pub file_id: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub path_masked: String,
}

/// fs/pick_file 多选出参（1.3.0）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickFilesOut {
    pub files: Vec<PickFileOut>,
    pub file_ids: Vec<String>,
    pub names: Vec<String>,
}

impl FileAuthorizer {
    pub fn pick_out(&self, purpose: FilePurpose, path: PathBuf) -> Result<PickFileOut, ApiError> {
        let h = self.pick(purpose, path)?;
        Ok(PickFileOut {
            file_id: h.id.clone(),
            file_name: h.name.clone(),
            size_bytes: h.size_bytes,
            path_masked: mask_home(&h.path),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn pick_issues_dir_id_and_lookup_works() {
        let auth = DirAuthorizer::new();
        let d = TestDir::new("auth-pick");
        let out = auth
            .pick(DirPurpose::GameRoot, DirMode::ReadWrite, d.path())
            .unwrap();
        assert_eq!(out.dir_id.len(), 36);
        assert!(!out.path_masked.is_empty());
        assert_eq!(out.mode, "readwrite");
        let h = auth.get(&out.dir_id).unwrap();
        assert_eq!(h.path, d.path());
        assert_eq!(h.purpose, DirPurpose::GameRoot);
        assert_eq!(h.mode, DirMode::ReadWrite);
    }

    #[test]
    fn read_not_allowed_for_export_target() {
        let auth = DirAuthorizer::new();
        let d = TestDir::new("auth-read");
        let err = auth.pick(DirPurpose::ExportTarget, DirMode::Read, d.path()).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn transfer_source_is_always_read_only() {
        let auth = DirAuthorizer::new();
        let d = TestDir::new("auth-source");
        let out = auth
            .pick(DirPurpose::TransferSource, DirMode::ReadWrite, d.path())
            .unwrap();
        assert_eq!(out.mode, "read");
        assert_eq!(auth.get(&out.dir_id).unwrap().mode, DirMode::Read);
    }

    #[test]
    fn forged_or_missing_dir_id_is_not_authorized() {
        let auth = DirAuthorizer::new();
        assert_eq!(auth.get("not-a-uuid").unwrap_err().code, ErrorCode::DirNotAuthorized);
        let missing = Uuid::new_v4().to_string();
        assert_eq!(auth.get(&missing).unwrap_err().code, ErrorCode::DirNotAuthorized);
    }

    #[test]
    fn unknown_purpose_and_mode_are_invalid_argument() {
        assert_eq!(DirPurpose::parse("nope").unwrap_err().code, ErrorCode::InvalidArgument);
        assert_eq!(DirMode::parse("nope").unwrap_err().code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn same_path_same_purpose_mode_reuses_handle() {
        let auth = DirAuthorizer::new();
        let d = TestDir::new("auth-reuse");
        let a = auth
            .pick(DirPurpose::GameRoot, DirMode::ReadWrite, d.path())
            .unwrap();
        let b = auth
            .pick(DirPurpose::GameRoot, DirMode::ReadWrite, d.path())
            .unwrap();
        assert_eq!(a.dir_id, b.dir_id, "同一路径同 purpose 同 mode 应复用既有权柄");
        // 不同 purpose 签发新句柄
        let c = auth
            .pick(DirPurpose::InstanceDir, DirMode::ReadWrite, d.path())
            .unwrap();
        assert_ne!(a.dir_id, c.dir_id);
    }

    #[test]
    fn file_authorizer_enforces_purpose_extension_and_filters() {
        let d = TestDir::new("file-auth");
        let jar = d.path().join("a.jar");
        std::fs::write(&jar, b"PK\x03\x04").unwrap();
        let auth = FileAuthorizer::new();

        // 空 filters 不能绕开
        assert_eq!(
            FileAuthorizer::normalize_filters(FilePurpose::ImportResource, Some(&[]))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // 通配符不允许
        assert_eq!(
            FileAuthorizer::normalize_filters(
                FilePurpose::ImportResource,
                Some(&["*".to_string()])
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidArgument
        );
        // 该用途不允许 .exe
        assert_eq!(
            FileAuthorizer::normalize_filters(
                FilePurpose::ImportResource,
                Some(&[".exe".to_string()])
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidArgument
        );
        // share_file 忽略 filters
        assert!(FileAuthorizer::normalize_filters(
            FilePurpose::ShareFile,
            Some(&[]),
        )
        .unwrap()
        .is_empty());

        let h = auth.pick(FilePurpose::ImportResource, jar).unwrap();
        // 用途不符 → FILE_NOT_AUTHORIZED
        assert_eq!(
            auth.get(&h.id, FilePurpose::ImportDatapack)
                .unwrap_err()
                .code,
            ErrorCode::FileNotAuthorized
        );
        // 伪造 fileId
        assert_eq!(
            auth.get("not-a-uuid", FilePurpose::ImportResource)
                .unwrap_err()
                .code,
            ErrorCode::FileNotAuthorized
        );

        // 扩展名不符在 pick 时就被拒
        let exe = d.path().join("a.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        assert_eq!(
            auth.pick(FilePurpose::ImportResource, exe)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }
}
