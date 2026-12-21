// 桌面端原生层骨架（Tauri v2）。
//
// 当前阶段只提供可运行的窗口骨架，不实现任何游戏目录扫描 / 启动逻辑；
// 这里只登记后续启动器所需的命令名，保证前端调用约定先固定下来。
//
// 预留的前端调用规范（React 侧通过 `import { invoke } from '@tauri-apps/api/core'` 调用）：
//
//   invoke('launcher/scan_game_dir', { gameDir: string })
//     -> { versions: { id, loader, javaPath, hasJar }[], scannedAt: number }
//
//   invoke('launcher/check_java', { javaPath: string })
//     -> { major: number, vendor: string, ok: boolean }
//
//   invoke('launcher/launch_game', { versionId, javaPath, playerName, jvmArgs, gameArgs })
//     -> { pid: number }
//
//   invoke('launcher/import_project', { sourcePath, targetDir, kind })
//     -> { targetPath: string, conflict: boolean }
//
// 约定：所有命令统一返回 `Result<T, LauncherError>`，错误码集中在 error 模块，
// 前端按错误码给出友好提示，不直接展示系统原始异常。

use serde::{Deserialize, Serialize};
use tauri::Manager;

/// 统一错误结构：错误码用于前端分类提示，message 仅用于日志与诊断。
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct LauncherError {
    pub code: String,
    pub message: String,
}

impl LauncherError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }
}

/// 原生层能力声明：前端可用它判断当前运行环境是否具备启动器能力。
#[derive(Debug, Serialize, Clone)]
pub struct NativeCapabilities {
    pub platform: String,
    pub launcher_ready: bool,
    pub features: Vec<String>,
}

#[tauri::command]
fn native_capabilities() -> NativeCapabilities {
    NativeCapabilities {
        platform: std::env::consts::OS.to_string(),
        launcher_ready: false,
        features: vec!["window".into()],
    }
}

/// 应用元信息（预留：后续"关于与版本"页可读取构建信息）。
#[tauri::command]
fn app_info() -> serde_json::Value {
    serde_json::json!({
        "name": "blockrealm-studio",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

/// 预留命令：后续实现 `.minecraft` 目录扫描时替换此占位。
#[tauri::command]
fn scan_game_dir(_game_dir: String) -> Result<serde_json::Value, LauncherError> {
    Err(LauncherError::new(
        "NOT_IMPLEMENTED",
        "游戏目录扫描将在启动器迭代中实现",
    ))
}

/// 预留命令：后续实现 Java 版本检测时替换此占位。
#[tauri::command]
fn check_java(_java_path: String) -> Result<serde_json::Value, LauncherError> {
    Err(LauncherError::new(
        "NOT_IMPLEMENTED",
        "Java 检测将在启动器迭代中实现",
    ))
}

/// 预留命令：后续实现游戏进程启动时替换此占位。
#[tauri::command]
fn launch_game(_version_id: String) -> Result<serde_json::Value, LauncherError> {
    Err(LauncherError::new(
        "NOT_IMPLEMENTED",
        "游戏启动将在启动器迭代中实现",
    ))
}

/// 预留命令：后续实现"一键导入到游戏"时替换此占位。
#[tauri::command]
fn import_project(_source_path: String) -> Result<serde_json::Value, LauncherError> {
    Err(LauncherError::new(
        "NOT_IMPLEMENTED",
        "工程导入将在启动器迭代中实现",
    ))
}

/// 构建并运行桌面应用。
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // 窗口参数（标题、尺寸、最小尺寸、禁用缩放）均在 tauri.conf.json 中配置。
            // 这里保留 hook，便于后续在启动时初始化日志、单实例检测等原生能力。
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_title("方界 · MC Studio");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            native_capabilities,
            app_info,
            scan_game_dir,
            check_java,
            launch_game,
            import_project,
        ])
        .run(tauri::generate_context!())
        .expect("error while running 方界 · MC Studio");
}
