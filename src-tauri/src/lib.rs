// 桌面端原生层（Tauri v2）：只做桥接壳，全部逻辑在 blockrealm-core。
//
// 接口契约（入参名、出参名、错误码）以《启动器技术预习报告》v11 第 1 章与项目根
// CONTRACT.md 为准：
// - 成功时直接返回各接口定义的出参负载；
// - 失败时返回统一信封 { ok: false, error: { code, message, detail? } }（1.3.12bis 第 1 条）；
// - 长任务一律返回 taskId，通过 task:progress / task:done / task:error / task:cancelled 事件推进。
//
// 前端通过 `invoke` 调用；事件名见 blockrealm_core::task::TaskEvent::name()（附录 B）。
// M1 命令：fs/pick_dir、launcher/scan_game_dir、instance/create|list|delete|switch、
// launcher/list_available_versions（invoke 名去斜杠改下划线，CONTRACT.md 第 1 节为定稿）。

use blockrealm_core::authorize::{
    DirMode, DirPurpose, FileAuthorizer, FilePurpose, PickFileOut, PickFilesOut,
};
use blockrealm_core::core::{AppDirs, Core};
use blockrealm_core::error::{ApiError, ApiFailure, ErrorCode};
use blockrealm_core::instance::{self, CreateParams};
use blockrealm_core::install::VersionInfo;
use blockrealm_core::launch::LaunchOptions;
use blockrealm_core::logs::LogType;
use blockrealm_core::modpack::{InspectParams, InstallParams};
use blockrealm_core::resource::{
    CurseForgeLinkParams, DownloadParams, GetVersionsParams, ImportLocalParams,
    ListResourcesParams, RemoveResourceParams, ScanParams, SearchParams,
};
use blockrealm_core::task::{TaskCancelReason, TaskEvent};
use serde::Serialize;
use std::sync::Arc;
use tauri::{Emitter, Manager, State};
#[cfg(not(target_os = "android"))]
use tauri_plugin_dialog::DialogExt;

#[cfg(target_os = "android")]
mod android_saf;

/// 应用状态：核心对象以 Arc 共享（工作线程需要 'static 访问）。
struct AppState {
    core: Arc<Core>,
}

/// 原生层能力声明：前端用它判断当前运行环境是否具备启动器能力。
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
        launcher_ready: true,
        features: vec!["window".into(), "launcher-core".into()],
    }
}

/// 应用元信息（预留：后续“关于与版本”页可读取构建信息）。
#[tauri::command]
fn app_info() -> serde_json::Value {
    serde_json::json!({
        "name": "blockrealm-studio",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

/// fs/pick_dir({ title, purpose, mode })：弹出系统目录选择器，用户实际点选后签发 dirId（1.3.0）。
/// 不接受前端传入任何路径（1.3.0 (a)）；用户取消选择时返回 INVALID_ARGUMENT。
#[tauri::command]
async fn pick_dir(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    title: String,
    purpose: String,
    mode: String,
) -> Result<serde_json::Value, ApiFailure> {
    let purpose = DirPurpose::parse(&purpose).map_err(ApiFailure::from)?;
    let mode = DirMode::parse(&mode).map_err(ApiFailure::from)?;
    // 原生目录选择器放在阻塞线程里调用，避免阻塞主线程。
    // 桌面端：保持 tauri-plugin-dialog 原路径（M18 要求桌面行为零变化）。
    #[cfg(not(target_os = "android"))]
    let path = {
        let picked = tauri::async_runtime::spawn_blocking(move || {
            app.dialog().file().set_title(&title).blocking_pick_folder()
        })
        .await
        .map_err(|e| {
            ApiFailure::from(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("目录选择器异常：{e}"),
            ))
        })?;
        let Some(file_path) = picked else {
            return Err(ApiFailure::from(ApiError::new(
                ErrorCode::InvalidArgument,
                "未选择目录（已取消）",
            )));
        };
        file_path.into_path().map_err(|e| {
            ApiFailure::from(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("所选目录不可用：{e}"),
            ))
        })?
    };
    // Android：走 SAF 目录选择器（Kotlin 插件），返回可映射的本机路径。
    #[cfg(target_os = "android")]
    let path = {
        let app_handle = app.clone();
        let title_owned = title.clone();
        let picked = tauri::async_runtime::spawn_blocking(move || {
            android_saf::pick_directory_path(&app_handle, title_owned)
        })
        .await
        .map_err(|e| {
            ApiFailure::from(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("目录选择器异常：{e}"),
            ))
        })?;
        match picked? {
            Some(p) => p,
            None => {
                return Err(ApiFailure::from(ApiError::new(
                    ErrorCode::InvalidArgument,
                    "未选择目录（已取消）",
                )))
            }
        }
    };
    let out = state
        .core
        .authorizer
        .pick(purpose, mode, path)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// fs/pick_file({ title, purpose, filters?, allowMultiple? })：系统文件选择器（1.3.0）。
/// 扩展名过滤由原生层强制；单选出 PickFileOut，多选出 PickFilesOut；取消返回 INVALID_ARGUMENT。
#[tauri::command]
async fn pick_file(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    title: String,
    purpose: String,
    filters: Option<Vec<String>>,
    allow_multiple: Option<bool>,
) -> Result<serde_json::Value, ApiFailure> {
    let purpose = FilePurpose::parse(&purpose).map_err(ApiFailure::from)?;
    let exts = FileAuthorizer::normalize_filters(purpose, filters.as_deref())
        .map_err(ApiFailure::from)?;
    let multiple = allow_multiple.unwrap_or(false);
    // 桌面端：保持 tauri-plugin-dialog 原路径（M18 要求桌面行为零变化）。
    #[cfg(not(target_os = "android"))]
    let picked: Vec<std::path::PathBuf> = tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app.dialog().file().set_title(&title);
        if !exts.is_empty() {
            let cleaned: Vec<String> = exts
                .iter()
                .map(|e| e.trim_start_matches('.').to_string())
                .collect();
            let refs: Vec<&str> = cleaned.iter().map(|s| s.as_str()).collect();
            dialog = dialog.add_filter("允许的文件", &refs);
        }
        if multiple {
            dialog
                .blocking_pick_files()
                .map(|list| {
                    list.into_iter()
                        .filter_map(|f| f.into_path().ok())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        } else {
            dialog
                .blocking_pick_file()
                .and_then(|f| f.into_path().ok())
                .into_iter()
                .collect::<Vec<_>>()
        }
    })
    .await
    .map_err(|e| {
        ApiFailure::from(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("文件选择器异常：{e}"),
        ))
    })?;
    // Android：走 SAF 文件选择器，插件先把 content:// 复制到应用 cache 再返回真实路径。
    #[cfg(target_os = "android")]
    let picked: Vec<std::path::PathBuf> = {
        let app_handle = app.clone();
        let title_owned = title.clone();
        let exts_owned = exts.clone();
        tauri::async_runtime::spawn_blocking(move || {
            android_saf::pick_file_paths(&app_handle, title_owned, multiple, exts_owned)
        })
        .await
        .map_err(|e| {
            ApiFailure::from(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("文件选择器异常：{e}"),
            ))
        })??
    };
    if picked.is_empty() {
        return Err(ApiFailure::from(ApiError::new(
            ErrorCode::InvalidArgument,
            "未选择文件（已取消）",
        )));
    }
    if multiple {
        let mut files: Vec<PickFileOut> = Vec::new();
        for path in picked {
            let out = state
                .core
                .file_authorizer
                .pick_out(purpose, path)
                .map_err(ApiFailure::from)?;
            files.push(out);
        }
        let out = PickFilesOut {
            file_ids: files.iter().map(|f| f.file_id.clone()).collect(),
            names: files.iter().map(|f| f.file_name.clone()).collect(),
            files,
        };
        Ok(serde_json::to_value(out).map_err(serialize_failure)?)
    } else {
        let out = state
            .core
            .file_authorizer
            .pick_out(purpose, picked[0].clone())
            .map_err(ApiFailure::from)?;
        Ok(serde_json::to_value(out).map_err(serialize_failure)?)
    }
}

/// resource/search（1.3.4）。
#[tauri::command]
fn resource_search(
    state: State<'_, AppState>,
    params: SearchParams,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state.core.resource.search(&params).map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// resource/get_versions（1.3.4）。
#[tauri::command]
fn resource_get_versions(
    state: State<'_, AppState>,
    params: GetVersionsParams,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state
        .core
        .resource
        .get_versions(&params)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// resource/download（1.3.4）：长任务，返回 taskId。
#[tauri::command]
fn resource_download(
    state: State<'_, AppState>,
    params: DownloadParams,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state
        .core
        .resource
        .download(&params)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// resource/list（1.3.4）。
#[tauri::command]
fn resource_list(
    state: State<'_, AppState>,
    params: ListResourcesParams,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state.core.resource.list(&params).map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// resource/scan（1.3.4）。
#[tauri::command]
fn resource_scan(
    state: State<'_, AppState>,
    params: ScanParams,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state.core.resource.scan(&params).map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// resource/import_local（1.3.4）。
#[tauri::command]
fn resource_import_local(
    state: State<'_, AppState>,
    params: ImportLocalParams,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state
        .core
        .resource
        .import_local(&params)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// resource/remove（1.3.4）。
#[tauri::command]
fn resource_remove(
    state: State<'_, AppState>,
    params: RemoveResourceParams,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state.core.resource.remove(&params).map_err(ApiFailure::from)?;
    Ok(out)
}

/// resource/register：内部接口，前端直调一律 UNAUTHORIZED_REQUEST（1.3.4）。
#[tauri::command]
fn resource_register() -> Result<serde_json::Value, ApiFailure> {
    Err(ApiFailure::from(ApiError::new(
        ErrorCode::UnauthorizedRequest,
        "resource/register 为内部接口，前端不可直接调用",
    )))
}

/// modpack/inspect（开工四 M13）：解析 .mrpack 或检测 CurseForge .zip，不写盘。
#[tauri::command]
fn modpack_inspect(
    state: State<'_, AppState>,
    params: InspectParams,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state.core.modpack.inspect(&params).map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// modpack/install（开工四 M13/M15/M16）：长任务，返回 taskId。
#[tauri::command]
fn modpack_install(
    state: State<'_, AppState>,
    params: InstallParams,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state
        .core
        .modpack
        .install(&state.core.authorizer, &params)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// CurseForge 链接安装（v11 4.3 免 Key 路径，非 1.3 契约接口，见 CONTRACT §14）。
#[tauri::command]
fn curseforge_install_link(
    state: State<'_, AppState>,
    params: CurseForgeLinkParams,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state
        .core
        .resource
        .curseforge_install_link(&params)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// 用系统默认浏览器打开外部链接（仅 http/https；CurseForge 搜索跳转用）。
#[tauri::command]
fn open_external(url: String) -> Result<serde_json::Value, ApiFailure> {
    let u = url.trim();
    if !(u.starts_with("https://") || u.starts_with("http://"))
        || u.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(ApiFailure::from(ApiError::new(
            ErrorCode::InvalidArgument,
            "只允许打开 http(s) 链接",
        )));
    }
    let spawned = if cfg!(target_os = "windows") {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", u])
            .spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(u).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(u).spawn()
    };
    match spawned {
        Ok(_) => Ok(serde_json::json!({ "ok": true })),
        Err(e) => Err(ApiFailure::from(
            ApiError::new(ErrorCode::InvalidArgument, "无法打开系统浏览器")
                .with_detail(e.to_string()),
        )),
    }
}

/// account/login_offline(playerName) → { accountId }（1.3.2）。
#[tauri::command]
fn account_login_offline(
    state: State<'_, AppState>,
    player_name: String,
) -> Result<serde_json::Value, ApiFailure> {
    let account_id = state
        .core
        .account
        .login_offline(&player_name)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::json!({ "accountId": account_id }))
}

/// account/get_status → { mode, playerName, accountId }（1.3.2，不返回任何令牌）。
#[tauri::command]
fn account_get_status(state: State<'_, AppState>) -> Result<serde_json::Value, ApiFailure> {
    let out = state.core.account.get_status();
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// account/logout → { ok }（1.3.2，清空账户上下文，不删任何实例与文件）。
#[tauri::command]
fn account_logout(state: State<'_, AppState>) -> Result<serde_json::Value, ApiFailure> {
    state.core.account.logout();
    Ok(serde_json::json!({ "ok": true }))
}

/// launcher/scan_game_dir(dirId)：只读扫描授权目录，识别已装版本（1.3.1）。
#[tauri::command]
fn scan_game_dir(
    state: State<'_, AppState>,
    dir_id: String,
) -> Result<serde_json::Value, ApiFailure> {
    let out = instance::scan_game_dir(&state.core.authorizer, &dir_id)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// instance/create：登记新实例（1.3.3）。
#[tauri::command]
fn instance_create(
    state: State<'_, AppState>,
    params: CreateParams,
) -> Result<serde_json::Value, ApiFailure> {
    let instance_id = state
        .core
        .instances
        .create(&state.core.authorizer, &params)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::json!({ "instanceId": instance_id }))
}

/// instance/list：当前账户下全部实例，按 createdAt 倒序（1.3.3）。
#[tauri::command]
fn instance_list(state: State<'_, AppState>) -> Result<serde_json::Value, ApiFailure> {
    let out = state.core.instances.list().map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// instance/delete(instanceId)（1.3.3）。
#[tauri::command]
fn instance_delete(
    state: State<'_, AppState>,
    instance_id: String,
) -> Result<serde_json::Value, ApiFailure> {
    state
        .core
        .instances
        .delete(&instance_id)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::json!({ "ok": true }))
}

/// instance/switch(instanceId)：切换操作上下文，结果持久化、重启后保持（1.3.3）。
#[tauri::command]
fn instance_switch(
    state: State<'_, AppState>,
    instance_id: String,
) -> Result<serde_json::Value, ApiFailure> {
    state
        .core
        .instances
        .switch(&instance_id)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::json!({ "ok": true }))
}

/// launcher/list_available_versions：官方清单 + 24h 缓存 + 断网降级（2.2 / 1.3.1）。
#[tauri::command]
fn list_available_versions(state: State<'_, AppState>) -> Result<serde_json::Value, ApiFailure> {
    let out = state.core.versions.list().map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// launcher/list_java_runtimes：Adoptium 五档清单 + 24h 缓存 + 断网降级（2.12 / 1.3.1）。
#[tauri::command]
fn list_java_runtimes(state: State<'_, AppState>) -> Result<serde_json::Value, ApiFailure> {
    let out = state.core.java.list_runtimes().map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// launcher/install_java(runtimeId)：下载→校验→解压→验证→登记，长任务（1.3.1）。
#[tauri::command]
fn install_java(
    state: State<'_, AppState>,
    runtime_id: String,
) -> Result<serde_json::Value, ApiFailure> {
    let task_id = state
        .core
        .java
        .install(&runtime_id, &state.core.tasks)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::json!({ "taskId": task_id }))
}

/// launcher/install_version(instanceId, versionInfo)：安装指定版本，长任务（1.3.1）。
#[tauri::command]
fn install_version(
    state: State<'_, AppState>,
    instance_id: String,
    version_info: VersionInfo,
) -> Result<serde_json::Value, ApiFailure> {
    let loader = version_info.loader_type.trim();
    let task_id = if loader.is_empty() || loader == "vanilla" {
        state.core.installer.install_version(
            &state.core.instances,
            &state.core.launcher,
            &state.core.tasks,
            &instance_id,
            &version_info,
        )
    } else {
        state.core.loaders.install_version(
            &state.core.instances,
            &state.core.launcher,
            &state.core.tasks,
            &instance_id,
            &version_info,
        )
    }
    .map_err(ApiFailure::from)?;
    Ok(serde_json::json!({ "taskId": task_id }))
}

/// launcher/list_overlays({ kind, mcVersion, { cursor, pageSize } })（1.3.1）。
#[tauri::command]
fn list_overlays(
    state: State<'_, AppState>,
    kind: String,
    mc_version: String,
    cursor: Option<String>,
    page_size: Option<i64>,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state
        .core
        .loaders
        .list_overlays(&kind, &mc_version, cursor.as_deref(), page_size)
        .map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// launcher/install_overlay(instanceId, { kind, overlayId })（1.3.1）。
#[tauri::command]
fn install_overlay(
    state: State<'_, AppState>,
    instance_id: String,
    kind: String,
    overlay_id: String,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state
        .core
        .loaders
        .install_overlay(
            &state.core.instances,
            &state.core.launcher,
            &state.core.tasks,
            &instance_id,
            &kind,
            &overlay_id,
        )
        .map_err(ApiFailure::from)?;
    Ok(serde_json::json!({
        "taskId": out.task_id,
        "versionId": out.version_id,
    }))
}

/// launcher/launch_game(instanceId, javaId, accountId, options)（1.3.1）。
#[tauri::command]
fn launch_game(
    state: State<'_, AppState>,
    instance_id: String,
    java_id: String,
    account_id: String,
    options: LaunchOptions,
) -> Result<serde_json::Value, ApiFailure> {
    let out = state
        .core
        .launcher
        .launch_game(
            &state.core.instances,
            &instance_id,
            &java_id,
            &account_id,
            &options,
        )
        .map_err(ApiFailure::from)?;
    Ok(serde_json::to_value(out).map_err(serialize_failure)?)
}

/// task/pause(taskId)：保留已下载分片，可续传。
#[tauri::command]
fn task_pause(state: State<'_, AppState>, task_id: String) -> Result<serde_json::Value, ApiFailure> {
    state.core.tasks.pause(&task_id).map_err(ApiFailure::from)?;
    Ok(serde_json::json!({ "ok": true }))
}

/// task/cancel(taskId, cleanCache = true)。
#[tauri::command]
fn task_cancel(
    state: State<'_, AppState>,
    task_id: String,
    clean_cache: Option<bool>,
) -> Result<serde_json::Value, ApiFailure> {
    state
        .core
        .tasks
        .cancel(&task_id, clean_cache.unwrap_or(true))
        .map_err(ApiFailure::from)?;
    Ok(serde_json::json!({ "ok": true }))
}

/// 序列化失败不携带系统异常原文（1.3.12bis 第 1 条：前端只展示 message）。
fn serialize_failure(e: serde_json::Error) -> ApiFailure {
    ApiFailure::from(ApiError::new(
        ErrorCode::InvalidArgument,
        format!("出参序列化失败：{e}"),
    ))
}

/// 构建并运行应用（桌面端与 Android 外壳共用；mobile 入口点由 tauri::mobile_entry_point 导出）。
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default().plugin(tauri_plugin_dialog::init());
    #[cfg(target_os = "android")]
    let builder = builder.plugin(android_saf::init());
    builder
        .setup(|app| {
            // 应用私有目录（1.3.14 第三层）：只允许内部代码访问。
            let dirs = AppDirs {
                config: app.path().app_config_dir()?,
                log: app.path().app_log_dir()?,
                cache: app.path().app_cache_dir()?,
                data: app.path().app_data_dir()?,
            };
            let core = Arc::new(Core::init(dirs)?);

            // 把 task 事件转发为 Tauri 事件（附录 B 事件名）。
            let event_handle = app.handle().clone();
            core.tasks.set_emitter(move |evt| {
                let result = match evt {
                    TaskEvent::Progress(p) => event_handle.emit("task:progress", p),
                    TaskEvent::Done(d) => event_handle.emit("task:done", d),
                    TaskEvent::Error(e) => event_handle.emit("task:error", e),
                    TaskEvent::Cancelled(c) => event_handle.emit("task:cancelled", c),
                };
                if let Err(e) = result {
                    eprintln!("task 事件转发失败: {e}");
                }
            });

            core.logs.write(LogType::App, "应用启动");
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_title("方界 · MC Studio");
            }

            app.manage(AppState { core });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            native_capabilities,
            app_info,
            pick_dir,
            pick_file,
            resource_search,
            resource_get_versions,
            resource_download,
            resource_list,
            resource_scan,
            resource_import_local,
            resource_remove,
            resource_register,
            modpack_inspect,
            modpack_install,
            curseforge_install_link,
            open_external,
            account_login_offline,
            account_get_status,
            account_logout,
            scan_game_dir,
            instance_create,
            instance_list,
            instance_delete,
            instance_switch,
            list_available_versions,
            list_java_runtimes,
            install_java,
            install_version,
            list_overlays,
            install_overlay,
            launch_game,
            task_pause,
            task_cancel,
        ])
        .build(tauri::generate_context!())
        .expect("error while building 方界 · MC Studio")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                let state = app_handle.state::<AppState>();
                state.core.logs.write(LogType::App, "应用退出");
                // 退出前结束仍在运行的实例进程、取消任务并落盘日志。
                state.core.launcher.stop_all();
                state.core.tasks.cancel_all(TaskCancelReason::AppExit);
                state.core.logs.flush_all();
            }
        });
}
