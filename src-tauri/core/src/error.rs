//! 统一错误码与错误信封。
//!
//! 依据：1.3.12bis 第 1 条（返回结构）与 1.3.13（统一错误码表）。
//! 失败信封固定为 `{ ok: false, error: { code, message, detail? } }`；
//! 成功时不套信封，直接返回各接口在 1.3 中定义的出参负载。
//!
//! 铁律：错误码只使用 1.3.13 表内的值，不新增表外码、不新增含义。
//! `detail` 只承载脱敏后的诊断信息（例如哪个文件哈希不符），
//! 前端只展示 message，不直接暴露系统异常原文。

use serde::Serialize;

/// 1.3.13 统一错误码（只收录本项目实际会返回的码）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    // 基础通用
    InvalidArgument,
    DownloadFailed,
    HashMismatch,
    DiskFull,
    NetworkTimeout,
    RateLimited,
    ProviderUnavailable,
    NotImplemented,
    UnauthorizedRequest,
    PermissionDenied,
    // 授权与路径
    DirNotAuthorized,
    FileNotAuthorized,
    JavaNotAuthorized,
    InstancePathInvalid,
    // 实例与备份
    InstanceNotFound,
    InstanceBusy,
    ImportConflict,
    FileTooLarge,
    ResourceNotFound,
    ResourceInUse,
    // 启动
    JavaNotFound,
    JavaVersionMismatch,
    LoaderUnsupported,
    TaskCancelled,
    AuthFailed,
    TokenExpired,
}

impl ErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ErrorCode::InvalidArgument => "INVALID_ARGUMENT",
            ErrorCode::DownloadFailed => "DOWNLOAD_FAILED",
            ErrorCode::HashMismatch => "HASH_MISMATCH",
            ErrorCode::DiskFull => "DISK_FULL",
            ErrorCode::NetworkTimeout => "NETWORK_TIMEOUT",
            ErrorCode::RateLimited => "RATE_LIMITED",
            ErrorCode::ProviderUnavailable => "PROVIDER_UNAVAILABLE",
            ErrorCode::NotImplemented => "NOT_IMPLEMENTED",
            ErrorCode::UnauthorizedRequest => "UNAUTHORIZED_REQUEST",
            ErrorCode::PermissionDenied => "PERMISSION_DENIED",
            ErrorCode::DirNotAuthorized => "DIR_NOT_AUTHORIZED",
            ErrorCode::FileNotAuthorized => "FILE_NOT_AUTHORIZED",
            ErrorCode::JavaNotAuthorized => "JAVA_NOT_AUTHORIZED",
            ErrorCode::InstancePathInvalid => "INSTANCE_PATH_INVALID",
            ErrorCode::InstanceNotFound => "INSTANCE_NOT_FOUND",
            ErrorCode::InstanceBusy => "INSTANCE_BUSY",
            ErrorCode::ImportConflict => "IMPORT_CONFLICT",
            ErrorCode::FileTooLarge => "FILE_TOO_LARGE",
            ErrorCode::ResourceNotFound => "RESOURCE_NOT_FOUND",
            ErrorCode::ResourceInUse => "RESOURCE_IN_USE",
            ErrorCode::JavaNotFound => "JAVA_NOT_FOUND",
            ErrorCode::JavaVersionMismatch => "JAVA_VERSION_MISMATCH",
            ErrorCode::LoaderUnsupported => "LOADER_UNSUPPORTED",
            ErrorCode::TaskCancelled => "TASK_CANCELLED",
            ErrorCode::AuthFailed => "AUTH_FAILED",
            ErrorCode::TokenExpired => "TOKEN_EXPIRED",
        }
    }
}

/// 核心层错误：code 取 1.3.13 表内码，message 为脱敏后可展示文案，
/// detail 为可选诊断信息（同样必须脱敏）。
#[derive(Debug, Clone)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    pub detail: Option<String>,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for ApiError {}

/// 失败信封的 error 部分：`{ code, message, detail? }`。
#[derive(Debug, Clone, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// 失败信封：`{ ok: false, error: { code, message, detail? } }`。
///
/// Tauri 命令的 Err 分支序列化后即前端 `invoke` 收到的拒绝载荷。
/// `ok` 恒为 false，仅为了与 1.3.12bis 第 1 条定义的线上形态完全一致。
#[derive(Debug, Clone, Serialize)]
pub struct ApiFailure {
    ok: bool,
    error: ErrorBody,
}

impl ApiFailure {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        ApiError::new(code, message).into()
    }

    pub fn code(&self) -> &str {
        &self.error.code
    }
}

impl From<ApiError> for ApiFailure {
    fn from(e: ApiError) -> Self {
        Self {
            ok: false,
            error: ErrorBody {
                code: e.code.as_str().to_string(),
                message: e.message,
                detail: e.detail,
            },
        }
    }
}

impl std::fmt::Display for ApiFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {}",
            self.error.code,
            self.error.message
        )
    }
}

impl std::error::Error for ApiFailure {}

/// 核心层统一 Result。
pub type CoreResult<T> = Result<T, ApiError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_envelope_has_ok_false_and_error_body() {
        let f = ApiFailure::from(ApiError::new(ErrorCode::InvalidArgument, "参数非法"));
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"]["code"], "INVALID_ARGUMENT");
        assert_eq!(v["error"]["message"], "参数非法");
        assert!(v["error"].get("detail").is_none());
    }

    #[test]
    fn failure_envelope_serializes_detail_when_present() {
        let f = ApiFailure::from(
            ApiError::new(ErrorCode::HashMismatch, "文件哈希不符").with_detail("versions/1.20.1/1.20.1.jar"),
        );
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["error"]["detail"], "versions/1.20.1/1.20.1.jar");
    }

    #[test]
    fn error_codes_stay_within_chapter_1_table() {
        // 对照 1.3.13 错误码表抽查：所有码名必须是表内字面量。
        for code in [
            ErrorCode::InvalidArgument,
            ErrorCode::DownloadFailed,
            ErrorCode::HashMismatch,
            ErrorCode::DiskFull,
            ErrorCode::NetworkTimeout,
            ErrorCode::RateLimited,
            ErrorCode::ProviderUnavailable,
            ErrorCode::NotImplemented,
            ErrorCode::UnauthorizedRequest,
            ErrorCode::PermissionDenied,
            ErrorCode::DirNotAuthorized,
            ErrorCode::FileNotAuthorized,
            ErrorCode::JavaNotAuthorized,
            ErrorCode::InstancePathInvalid,
            ErrorCode::InstanceNotFound,
            ErrorCode::InstanceBusy,
            ErrorCode::ImportConflict,
            ErrorCode::FileTooLarge,
            ErrorCode::ResourceNotFound,
            ErrorCode::ResourceInUse,
            ErrorCode::JavaNotFound,
            ErrorCode::JavaVersionMismatch,
            ErrorCode::LoaderUnsupported,
            ErrorCode::TaskCancelled,
            ErrorCode::AuthFailed,
            ErrorCode::TokenExpired,
        ] {
            let s = code.as_str();
            assert!(
                matches!(
                    s,
                    "INVALID_ARGUMENT" | "DOWNLOAD_FAILED" | "HASH_MISMATCH" | "DISK_FULL"
                        | "NETWORK_TIMEOUT" | "RATE_LIMITED" | "PROVIDER_UNAVAILABLE"
                        | "NOT_IMPLEMENTED" | "UNAUTHORIZED_REQUEST" | "PERMISSION_DENIED"
                        | "DIR_NOT_AUTHORIZED" | "FILE_NOT_AUTHORIZED" | "JAVA_NOT_AUTHORIZED"
                        | "INSTANCE_PATH_INVALID" | "INSTANCE_NOT_FOUND" | "INSTANCE_BUSY"
                        | "IMPORT_CONFLICT" | "FILE_TOO_LARGE" | "RESOURCE_NOT_FOUND"
                        | "RESOURCE_IN_USE" | "JAVA_NOT_FOUND" | "JAVA_VERSION_MISMATCH"
                        | "LOADER_UNSUPPORTED" | "TASK_CANCELLED" | "AUTH_FAILED" | "TOKEN_EXPIRED"
                ),
                "表外错误码：{s}"
            );
        }
    }
}
