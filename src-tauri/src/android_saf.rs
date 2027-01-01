// Android 原生层（M18）：通过 SAF（Storage Access Framework）选择目录与文件。
//
// 桌面端完全不编译本模块；桌面 fs/pick_dir、fs/pick_file 仍走 tauri-plugin-dialog，
// 契约（入参/出参/错误码）与既有测试保持一致。
//
// Kotlin 侧实现位于 src-tauri/gen/android/app/src/main/java/com/blockrealm/studio/SafPlugin.kt：
// - pickDirectory：ACTION_OPEN_DOCUMENT_TREE，takePersistableUriPermission，返回 tree URI 与可映射的本机路径；
// - pickFile：ACTION_OPEN_DOCUMENT / ACTION_GET_CONTENT，把 content:// 内容复制到应用私有 cache 后返回真实路径，
//   供核心层 std::fs 读取（Android 不能直接把 content URI 当路径用）。

use blockrealm_core::error::{ApiError, ApiFailure, ErrorCode};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::plugin::{Builder, PluginHandle};
use tauri::{AppHandle, Manager};

const PLUGIN_IDENTIFIER: &str = "com.blockrealm.studio";
const PLUGIN_CLASS: &str = "SafPlugin";

pub struct SafHandle(PluginHandle<tauri::Wry>);

pub fn init() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    Builder::new("blockrealm-saf")
        .setup(|app, api| {
            let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, PLUGIN_CLASS)?;
            app.manage(SafHandle(handle));
            Ok(())
        })
        .build()
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PickDirPayload {
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PickDirResponse {
    uri: String,
    #[allow(dead_code)]
    display_name: Option<String>,
    path: Option<String>,
    #[allow(dead_code)]
    all_files_access: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PickFilePayload {
    title: Option<String>,
    multiple: bool,
    extensions_csv: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PickFilesResponse {
    files: Vec<PickedFile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PickedFile {
    path: String,
    #[allow(dead_code)]
    name: String,
    #[allow(dead_code)]
    size_bytes: u64,
}

fn plugin_error(msg: String, kind: &str) -> ApiFailure {
    ApiFailure::from(ApiError::new(
        ErrorCode::InvalidArgument,
        format!("{kind}：{msg}"),
    ))
}

/// 调起 SAF 目录选择器。Ok(None) 表示用户取消；Ok(Some(path)) 为可被 std::fs 使用的本机路径。
pub fn pick_directory_path(app: &AppHandle, title: String) -> Result<Option<PathBuf>, ApiFailure> {
    let saf = app.state::<SafHandle>();
    let res = saf
        .0
        .run_mobile_plugin::<PickDirResponse>(
            "pickDirectory",
            PickDirPayload {
                title: Some(title),
            },
        )
        .map_err(|e| e.to_string());
    match res {
        Ok(r) => match r.path.filter(|p| !p.trim().is_empty()) {
            Some(p) => Ok(Some(PathBuf::from(p))),
            None => Err(ApiFailure::from(ApiError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "所选目录无法映射为本机路径（URI：{}），请选择内部存储或 SD 卡中的普通目录",
                    r.uri
                ),
            ))),
        },
        Err(msg) => {
            if msg.contains("CANCELLED") {
                Ok(None)
            } else {
                Err(plugin_error(msg, "目录选择器异常"))
            }
        }
    }
}

/// 调起 SAF 文件选择器。返回已复制到应用 cache 的真实文件路径。
pub fn pick_file_paths(
    app: &AppHandle,
    title: String,
    multiple: bool,
    exts: Vec<String>,
) -> Result<Vec<PathBuf>, ApiFailure> {
    let extensions_csv = exts
        .iter()
        .map(|e| e.trim_start_matches('.').to_string())
        .collect::<Vec<_>>()
        .join(",");
    let saf = app.state::<SafHandle>();
    let res = saf
        .0
        .run_mobile_plugin::<PickFilesResponse>(
            "pickFile",
            PickFilePayload {
                title: Some(title),
                multiple,
                extensions_csv: if extensions_csv.is_empty() {
                    None
                } else {
                    Some(extensions_csv)
                },
            },
        )
        .map_err(|e| e.to_string());
    match res {
        Ok(r) => Ok(r.files.into_iter().map(|f| PathBuf::from(f.path)).collect()),
        Err(msg) => {
            if msg.contains("CANCELLED") {
                Ok(Vec::new())
            } else {
                Err(plugin_error(msg, "文件选择器异常"))
            }
        }
    }
}
