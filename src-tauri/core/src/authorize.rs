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
}
