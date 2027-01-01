//! 启动游戏（1.3.1 launcher/launch_game + 2.3 启动流程 + 2.5 进程管理）。
//!
//! - 启动参数全部由原生层组装成数组，前端不提供任何参数字符串；
//! - 选中的 Java 大版本必须与版本 JSON 的 javaVersion.majorVersion 匹配（缺失时按 2.3 兜底表），
//!   不匹配返回 JAVA_VERSION_MISMATCH 并在 message 里写明需要哪个大版本；
//! - 启动前检查 libraries 完整性，缺失或哈希不符的自动补齐再启动；
//! - 出参 { pid, logStreamId }；游戏输出与启动标记统一写入 launch.log；
//! - stop 为核心内部能力（不暴露新命令），供退出/测试调用。

use crate::error::{ApiError, ErrorCode};
use crate::install::{current_os_key, merge_version_json, rules_allow, VersionInstaller};
use crate::instance::InstanceManager;
use crate::java::JavaService;
use crate::logs::{LogType, Logs};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// jvmPreset 白名单（1.3.1：如 balanced / lowLatency）。
pub const JVM_PRESETS: [&str; 2] = ["balanced", "lowLatency"];
/// argPreset 白名单（1.3.1 (b)：如 fullscreen / noVsync / windowed）。
pub const ARG_PRESETS: [&str; 3] = ["fullscreen", "noVsync", "windowed"];

/// launch_game 的 options（1.3.1）。
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LaunchOptions {
    #[serde(default)]
    pub memory_mb: u32,
    #[serde(default)]
    pub min_memory_mb: u32,
    #[serde(default)]
    pub window_width: u32,
    #[serde(default)]
    pub window_height: u32,
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default)]
    pub jvm_preset: String,
    #[serde(default)]
    pub arg_preset: Vec<String>,
}

/// launch_game 出参：{ pid, logStreamId }。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchOut {
    pub pid: i64,
    pub log_stream_id: String,
}

struct RunningProc {
    pid: u32,
    log_stream_id: String,
    child: Arc<Mutex<Option<Child>>>,
}

/// 进程管理：记录运行中的实例进程，提供内部 stop 能力。
#[derive(Clone)]
pub struct Launcher {
    java: Arc<JavaService>,
    logs: Arc<Logs>,
    installer: VersionInstaller,
    running: Arc<Mutex<HashMap<String, RunningProc>>>,
}

impl Launcher {
    pub fn new(java: Arc<JavaService>, logs: Arc<Logs>, installer: VersionInstaller) -> Self {
        Self {
            java,
            logs,
            installer,
            running: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn is_running(&self, instance_id: &str) -> bool {
        self.running
            .lock()
            .map(|g| g.contains_key(instance_id))
            .unwrap_or(false)
    }

    /// 核心内部能力（不暴露新命令）：结束实例进程。未运行视为已停止（幂等）。
    pub fn stop(&self, instance_id: &str) -> Result<(), ApiError> {
        let proc = self
            .running
            .lock()
            .map_err(|_| ApiError::new(ErrorCode::InvalidArgument, "进程表不可用"))?
            .remove(instance_id);
        let Some(proc) = proc else {
            return Ok(());
        };
        if let Ok(mut guard) = proc.child.lock() {
            if let Some(child) = guard.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        self.logs.write(
            LogType::Launch,
            &format!(
                "[launch] 实例 {instance_id} 已被主动结束（pid={}）",
                proc.pid
            ),
        );
        Ok(())
    }

    /// 核心内部能力：结束全部运行中的实例进程（应用退出收尾用）。
    pub fn stop_all(&self) {
        let ids: Vec<String> = self
            .running
            .lock()
            .map(|g| g.keys().cloned().collect())
            .unwrap_or_default();
        for id in ids {
            let _ = self.stop(&id);
        }
    }

    /// launcher/launch_game(instanceId, javaId, accountId, options)。
    pub fn launch_game(
        &self,
        instances: &InstanceManager,
        instance_id: &str,
        java_id: &str,
        account_id: &str,
        options: &LaunchOptions,
    ) -> Result<LaunchOut, ApiError> {
        let record = instances.find(instance_id)?;
        if self.is_running(instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "该实例已在运行中",
            ));
        }
        validate_options(options)?;
        let java = self.java.resolve_java(java_id)?;

        let version_id = record.version_id.trim().to_string();
        if version_id.is_empty() {
            return Err(ApiError::new(
                ErrorCode::InstancePathInvalid,
                "实例里还没有可启动的版本，请先调用 launcher/install_version",
            ));
        }
        let root = PathBuf::from(&record.dir_path);
        let version_dir = root.join("versions").join(&version_id);
        let json_path = version_dir.join(format!("{version_id}.json"));
        if !json_path.is_file() {
            return Err(ApiError::new(
                ErrorCode::InstancePathInvalid,
                format!("版本 JSON 缺失：versions/{version_id}/{version_id}.json"),
            ));
        }
        let merged = load_merged_local(&root, &version_id)?;

        // 主 jar 必须存在且与清单哈希一致（缺失/不符 → INSTANCE_PATH_INVALID）
        let main_jar = version_dir.join(format!("{version_id}.jar"));
        if !main_jar.is_file() {
            return Err(ApiError::new(
                ErrorCode::InstancePathInvalid,
                format!("主 jar 缺失：versions/{version_id}/{version_id}.jar"),
            ));
        }
        if let Some(client) = merged.pointer("/downloads/client") {
            let sha1 = client.get("sha1").and_then(|v| v.as_str()).unwrap_or("");
            if !sha1.is_empty() {
                let actual = crate::downloader::hash_file(
                    &main_jar,
                    crate::downloader::HashAlg::Sha1,
                )
                .map_err(|e| {
                    ApiError::new(ErrorCode::DiskFull, format!("主 jar 读取失败：{e}"))
                })?;
                if !actual.eq_ignore_ascii_case(sha1) {
                    return Err(ApiError::new(
                        ErrorCode::InstancePathInvalid,
                        "主 jar 哈希与清单不符",
                    ));
                }
            }
        }

        // Java 大版本匹配：优先版本 JSON 的 javaVersion.majorVersion，缺失按兜底表
        let required_major = required_java_major(&merged, &version_id).ok_or_else(|| {
            ApiError::new(
                ErrorCode::InstancePathInvalid,
                "版本 JSON 未给出 javaVersion，无法判定所需 Java 大版本",
            )
        })?;
        if java.major != required_major {
            return Err(ApiError::new(
                ErrorCode::JavaVersionMismatch,
                format!(
                    "该版本需要 Java {required_major}，当前选中 Java 为 {}（请改选 Java {required_major}）",
                    java.major
                ),
            ));
        }

        // 启动前检查 libraries 完整性：缺失/哈希不符自动补齐再启动
        self.installer.repair_libraries(&root, &version_id, &merged)?;

        let main_class = merged
            .get("mainClass")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ApiError::new(ErrorCode::InstancePathInvalid, "版本 JSON 缺少 mainClass")
            })?
            .to_string();

        let natives_dir = extract_natives(&root, &version_id, &merged)?;
        let classpath = build_classpath(&root, &version_id, &merged);
        let asset_index_id = merged
            .pointer("/assetIndex/id")
            .and_then(|v| v.as_str())
            .unwrap_or("legacy")
            .to_string();
        let (jvm_args, game_args) = build_args(
            &root,
            &version_id,
            &merged,
            &java,
            options,
            &classpath,
            natives_dir.as_deref(),
            &asset_index_id,
            account_id,
        )?;

        self.logs.write(
            LogType::Launch,
            &format!(
                "[launch] 组装完成 instance={instance_id} version={version_id} java={} mainClass={main_class}",
                java.major
            ),
        );

        let mut cmd = Command::new(&java.exe);
        cmd.args(&jvm_args)
            .args(&game_args)
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| {
            ApiError::new(ErrorCode::JavaNotFound, format!("启动 Java 进程失败：{e}"))
        })?;
        let pid = child.id();
        let log_stream_id = Uuid::new_v4().to_string();

        // 主类启动行（验收依据）：日志里必须能看到这一行
        self.logs.write(
            LogType::Launch,
            &format!(
                "[launch] 主类启动 mainClass={main_class} pid={pid} logStreamId={log_stream_id}"
            ),
        );

        // 输出流接入 launch.log（脱敏由 Logs 统一处理）
        if let Some(stdout) = child.stdout.take() {
            let logs = self.logs.clone();
            std::thread::spawn(move || pump_output(stdout, logs, "stdout"));
        }
        if let Some(stderr) = child.stderr.take() {
            let logs = self.logs.clone();
            std::thread::spawn(move || pump_output(stderr, logs, "stderr"));
        }

        let child_slot = Arc::new(Mutex::new(Some(child)));
        let running = self.running.clone();
        let logs = self.logs.clone();
        let iid = instance_id.to_string();
        let stream_id = log_stream_id.clone();
        let slot = child_slot.clone();
        let started = Instant::now();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(200));
                let status = {
                    let mut guard = match slot.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    match guard.as_mut() {
                        Some(c) => c.try_wait().ok().flatten(),
                        None => break,
                    }
                };
                if let Some(st) = status {
                    logs.write(
                        LogType::Launch,
                        &format!(
                            "[launch] 进程退出 pid={pid} code={:?} 运行={}s",
                            st.code(),
                            started.elapsed().as_secs()
                        ),
                    );
                    if let Ok(mut g) = running.lock() {
                        if g.get(&iid)
                            .map(|p| p.log_stream_id == stream_id)
                            .unwrap_or(false)
                        {
                            g.remove(&iid);
                        }
                    }
                    break;
                }
            }
        });

        if let Ok(mut g) = self.running.lock() {
            g.insert(
                instance_id.to_string(),
                RunningProc {
                    pid,
                    log_stream_id: log_stream_id.clone(),
                    child: child_slot,
                },
            );
        }

        Ok(LaunchOut {
            pid: pid as i64,
            log_stream_id,
        })
    }
}

fn pump_output<R: std::io::Read + Send + 'static>(reader: R, logs: Arc<Logs>, tag: &'static str) {
    let buf = BufReader::new(reader);
    for line in buf.lines() {
        match line {
            Ok(l) => logs.write(LogType::Launch, &format!("[{tag}] {l}")),
            Err(_) => break,
        }
    }
}

fn validate_options(options: &LaunchOptions) -> Result<(), ApiError> {
    let memory = if options.memory_mb == 0 {
        2048
    } else {
        options.memory_mb
    };
    if !(128..=65536).contains(&memory) {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("内存值越界：memoryMB={memory}（允许 128~65536）"),
        ));
    }
    if options.min_memory_mb > memory {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "内存值越界：minMemoryMB 不能大于 memoryMB",
        ));
    }
    if !options.jvm_preset.is_empty() && !JVM_PRESETS.contains(&options.jvm_preset.as_str()) {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!(
                "jvmPreset 非白名单键：{}（允许 {}）",
                options.jvm_preset,
                JVM_PRESETS.join(" / ")
            ),
        ));
    }
    for key in &options.arg_preset {
        if !ARG_PRESETS.contains(&key.as_str()) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "argPreset 非白名单键：{key}（允许 {}）",
                    ARG_PRESETS.join(" / ")
                ),
            ));
        }
    }
    Ok(())
}

/// 读取本地版本 JSON 并合并继承链（缺失/断链 → INSTANCE_PATH_INVALID）。
fn load_merged_local(root: &Path, version_id: &str) -> Result<Value, ApiError> {
    fn rec(root: &Path, id: &str, visiting: &mut HashSet<String>) -> Result<Value, ApiError> {
        if !visiting.insert(id.to_string()) {
            return Err(ApiError::new(
                ErrorCode::InstancePathInvalid,
                "版本继承链存在环",
            ));
        }
        let path = root.join("versions").join(id).join(format!("{id}.json"));
        let text = fs::read_to_string(&path).map_err(|_| {
            ApiError::new(
                ErrorCode::InstancePathInvalid,
                format!("版本 JSON 缺失：versions/{id}/{id}.json"),
            )
        })?;
        let child: Value = serde_json::from_str(&text).map_err(|_| {
            ApiError::new(
                ErrorCode::InstancePathInvalid,
                format!("版本 JSON 无法解析：versions/{id}/{id}.json"),
            )
        })?;
        let parent_id = child
            .get("inheritsFrom")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if parent_id.is_empty() {
            Ok(child)
        } else {
            let parent = rec(root, &parent_id, visiting)?;
            Ok(merge_version_json(&child, &parent))
        }
    }
    let mut visiting = HashSet::new();
    rec(root, version_id, &mut visiting)
}

/// 所需 Java 大版本：优先版本 JSON 的 javaVersion.majorVersion，缺失按 2.3 兜底表。
pub fn required_java_major(merged: &Value, version_id: &str) -> Option<i32> {
    if let Some(m) = merged
        .pointer("/javaVersion/majorVersion")
        .and_then(|v| v.as_i64())
    {
        return Some(m as i32);
    }
    fallback_java_major(version_id)
}

/// 兜底对照表：1.16 及以下 → 8；1.17~1.20.4 → 17；1.20.5 及以后 → 21。
pub fn fallback_java_major(version_id: &str) -> Option<i32> {
    let parts: Vec<&str> = version_id.trim().split('.').collect();
    if parts.len() < 2 || parts[0] != "1" {
        return None;
    }
    let minor: u32 = parts[1].parse().ok()?;
    let patch: u32 = parts.get(2).and_then(|p| p.parse().ok()).unwrap_or(0);
    if minor <= 16 {
        Some(8)
    } else if minor <= 19 {
        Some(17)
    } else if minor == 20 {
        if patch >= 5 {
            Some(21)
        } else {
            Some(17)
        }
    } else {
        Some(21)
    }
}

/// 解压 natives 到实例私有目录 versions/<id>/natives（仅取动态库，跳过 META-INF 与排除项）。
fn extract_natives(root: &Path, version_id: &str, merged: &Value) -> Result<Option<PathBuf>, ApiError> {
    let os = current_os_key();
    let dest = root.join("versions").join(version_id).join("natives");
    let mut extracted = false;
    if let Some(libs) = merged.get("libraries").and_then(|v| v.as_array()) {
        for lib in libs {
            if !rules_allow(lib.get("rules")) {
                continue;
            }
            let Some(classifier) = lib.get("natives").and_then(|n| n.get(os)).and_then(|v| v.as_str())
            else {
                continue;
            };
            let Some(cl) = lib.pointer(&format!("/downloads/classifiers/{classifier}")) else {
                continue;
            };
            let Some(path) = cl.get("path").and_then(|v| v.as_str()) else {
                continue;
            };
            let jar = root.join("libraries").join(path);
            if !jar.is_file() {
                continue;
            }
            let excludes: Vec<String> = lib
                .pointer("/extract/exclude")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let file = fs::File::open(&jar).map_err(|e| {
                ApiError::new(ErrorCode::DiskFull, format!("打开 natives 包失败：{e}"))
            })?;
            let mut zip = zip::ZipArchive::new(file).map_err(|e| {
                ApiError::new(ErrorCode::DownloadFailed, format!("natives 包无法解析：{e}"))
            })?;
            fs::create_dir_all(&dest).map_err(|e| {
                ApiError::new(ErrorCode::DiskFull, format!("创建 natives 目录失败：{e}"))
            })?;
            for i in 0..zip.len() {
                let mut entry = match zip.by_index(i) {
                    Ok(e) => e,
                    Err(_) => continue,
                };
                let name = entry.name().to_string();
                if name.ends_with('/') || name.starts_with("META-INF/") {
                    continue;
                }
                if excludes.iter().any(|e| name.starts_with(e)) {
                    continue;
                }
                let is_lib = name.ends_with(".so")
                    || name.ends_with(".dll")
                    || name.ends_with(".dylib")
                    || name.ends_with(".jnilib");
                if !is_lib {
                    continue;
                }
                let Some(fname) = Path::new(&name).file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let out_path = dest.join(fname);
                let mut out = fs::File::create(&out_path).map_err(|e| {
                    ApiError::new(ErrorCode::DiskFull, format!("写 natives 失败：{e}"))
                })?;
                std::io::copy(&mut entry, &mut out).map_err(|e| {
                    ApiError::new(ErrorCode::DiskFull, format!("写 natives 失败：{e}"))
                })?;
                extracted = true;
            }
        }
    }
    Ok(if extracted { Some(dest) } else { None })
}

/// 组装 classpath：libraries 各 artifact + 主 jar（路径分隔符按平台）。
fn build_classpath(root: &Path, version_id: &str, merged: &Value) -> String {
    let sep = if cfg!(target_os = "windows") { ";" } else { ":" };
    let mut entries: Vec<String> = Vec::new();
    if let Some(libs) = merged.get("libraries").and_then(|v| v.as_array()) {
        for lib in libs {
            if !rules_allow(lib.get("rules")) {
                continue;
            }
            let path = lib
                .pointer("/downloads/artifact/path")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    // Fabric/Quilt 等 profile 的 libraries 只有 maven 坐标（name）没有 downloads，
                    // 与 plan_core_jobs 的落盘路径保持一致：libraries/<group>/<artifact>/<ver>/<artifact>-<ver>.jar
                    let name = lib.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    if lib.get("downloads").is_none() && !name.is_empty() {
                        let (p, _) = crate::install::maven_path_url(lib, name);
                        if p.is_empty() {
                            None
                        } else {
                            Some(p)
                        }
                    } else {
                        None
                    }
                });
            if let Some(path) = path {
                entries.push(
                    root.join("libraries")
                        .join(path)
                        .to_string_lossy()
                        .to_string(),
                );
            }
        }
    }
    entries.push(
        root.join("versions")
            .join(version_id)
            .join(format!("{version_id}.jar"))
            .to_string_lossy()
            .to_string(),
    );
    entries.join(sep)
}

fn substitute(template: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("${{{k}}}"), v);
    }
    out
}

fn game_vars(
    root: &Path,
    version_id: &str,
    merged: &Value,
    asset_index_id: &str,
    account_id: &str,
) -> HashMap<&'static str, String> {
    let mut vars: HashMap<&'static str, String> = HashMap::new();
    let username = "Player".to_string();
    let uuid_hex = "00000000000000000000000000000000".to_string();
    vars.insert("auth_player_name", username);
    vars.insert("version_name", version_id.to_string());
    vars.insert(
        "game_directory",
        root.to_string_lossy().to_string(),
    );
    vars.insert(
        "assets_root",
        root.join("assets").to_string_lossy().to_string(),
    );
    vars.insert(
        "game_assets",
        root.join("assets").join("virtual").join("legacy").to_string_lossy().to_string(),
    );
    vars.insert("assets_index_name", asset_index_id.to_string());
    vars.insert("auth_uuid", uuid_hex.clone());
    // 离线占位令牌，不来自真实账户，不写日志
    vars.insert("auth_access_token", "0".to_string());
    vars.insert(
        "auth_session",
        format!("token:0:{uuid_hex}"),
    );
    vars.insert("user_type", "legacy".to_string());
    vars.insert("user_properties", "{}".to_string());
    vars.insert("version_type", "release".to_string());
    let _ = account_id;
    let _ = merged;
    vars
}

#[allow(clippy::too_many_arguments)]
fn build_args(
    root: &Path,
    version_id: &str,
    merged: &Value,
    java: &crate::java::ResolvedJava,
    options: &LaunchOptions,
    classpath: &str,
    natives_dir: Option<&Path>,
    asset_index_id: &str,
    account_id: &str,
) -> Result<(Vec<String>, Vec<String>), ApiError> {
    let memory = if options.memory_mb == 0 {
        2048
    } else {
        options.memory_mb
    };
    let mut jvm: Vec<String> = Vec::new();
    if options.min_memory_mb > 0 {
        jvm.push(format!("-Xms{}m", options.min_memory_mb));
    }
    jvm.push(format!("-Xmx{memory}m"));
    let preset = if options.jvm_preset.is_empty() {
        "balanced"
    } else {
        options.jvm_preset.as_str()
    };
    match preset {
        "lowLatency" => {
            jvm.push("-XX:+UseG1GC".to_string());
            jvm.push("-XX:MaxGCPauseMillis=20".to_string());
        }
        _ => jvm.push("-XX:+UseG1GC".to_string()),
    }
    if options.arg_preset.iter().any(|k| k == "noVsync") {
        jvm.push("-Dbr.noVsync=true".to_string());
    }
    if let Some(nat) = natives_dir {
        jvm.push(format!("-Djava.library.path={}", nat.to_string_lossy()));
    }
    let _ = java;

    let mut vars = game_vars(root, version_id, merged, asset_index_id, account_id);
    let sep = if cfg!(target_os = "windows") { ";" } else { ":" };
    vars.insert("classpath", classpath.to_string());
    vars.insert("classpath_separator", sep.to_string());
    vars.insert(
        "library_directory",
        root.join("libraries").to_string_lossy().to_string(),
    );
    vars.insert("natives_directory", natives_dir.map(|p| p.to_string_lossy().to_string()).unwrap_or_default());
    vars.insert("launcher_name", "blockrealm".to_string());
    vars.insert("launcher_version", env!("CARGO_PKG_VERSION").to_string());

    // 现代版本 arguments.jvm 存在时用它（含 -cp ${classpath}），否则自己拼 -cp
    let mut has_modern_jvm = false;
    if let Some(arr) = merged.pointer("/arguments/jvm").and_then(|v| v.as_array()) {
        let expanded = expand_arg_array(arr, &vars);
        if !expanded.is_empty() {
            has_modern_jvm = true;
            jvm.extend(expanded);
        }
    }
    if !has_modern_jvm {
        jvm.push("-cp".to_string());
        jvm.push(classpath.to_string());
    }

    let main_class = merged
        .get("mainClass")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    jvm.push(main_class);

    // 游戏参数：旧版 minecraftArguments 或新版 arguments.game
    let mut game: Vec<String> = Vec::new();
    if let Some(legacy) = merged.get("minecraftArguments").and_then(|v| v.as_str()) {
        for token in legacy.split_whitespace() {
            game.push(substitute(token, &vars));
        }
    }
    if let Some(arr) = merged.pointer("/arguments/game").and_then(|v| v.as_array()) {
        game.extend(expand_arg_array(arr, &vars));
    }

    if options.fullscreen || options.arg_preset.iter().any(|k| k == "fullscreen") {
        if !game.iter().any(|a| a == "--fullscreen") {
            game.push("--fullscreen".to_string());
        }
    }
    if options.arg_preset.iter().any(|k| k == "windowed") {
        if !game.iter().any(|a| a == "--windowed") {
            game.push("--windowed".to_string());
        }
    }
    Ok((jvm, game))
}

/// 展开 arguments.game / arguments.jvm 数组（支持 string 与 {rules, value} 两种元素）。
fn expand_arg_array(arr: &[Value], vars: &HashMap<&str, String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in arr {
        if let Some(s) = item.as_str() {
            out.push(substitute(s, vars));
            continue;
        }
        let Some(obj) = item.as_object() else { continue };
        let allowed = match obj.get("rules") {
            None => true,
            Some(rules) => rules_allow(Some(rules)),
        };
        if !allowed {
            continue;
        }
        match obj.get("value") {
            Some(Value::String(s)) => out.push(substitute(s, vars)),
            Some(Value::Array(list)) => {
                for v in list {
                    if let Some(s) = v.as_str() {
                        out.push(substitute(s, vars));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

// 本模块测试依赖 POSIX shell 脚本模拟 java，Windows runner 上不编译这些用例。
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::authorize::{DirAuthorizer, DirMode, DirPurpose};
    use crate::downloader::{DownloadEngine, TEST_CONCURRENCY};
    use crate::install::{sha1_hex, VersionInstaller};
    use crate::instance::CreateParams;
    use crate::logs::Logs;
    use crate::testutil::TestDir;
    use crate::versions::VersionListService;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct LaunchHarness {
        _cfg: TestDir,
        _cache: TestDir,
        _data: TestDir,
        _log: TestDir,
        _root: TestDir,
        instances: Arc<InstanceManager>,
        launcher: Launcher,
        java_id: String,
        instance_id: String,
        log_dir: PathBuf,
        root: PathBuf,
    }

    /// 造一个自管 Java（脚本）：-version 输出 21.0.0；正常启动输出 MainClassStarted 后常驻 30 秒。
    fn write_fake_java(cfg: &Path, data: &Path, major: i32) -> String {
        let java_id = Uuid::new_v4().to_string();
        let runtime_id = format!("temurin-{major}-x64-{major}.0.0.0");
        let dir = data.join("java").join(&runtime_id).join("bin");
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("java");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"-version\" ]; then\n  echo 'openjdk version \"{major}.0.0\"' >&2\n  exit 0\nfi\necho \"MainClassStarted\"\nexec sleep 30\n"
            ),
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        let registry = json!({
            "runtimes": [{
                "javaId": java_id,
                "runtimeId": runtime_id,
                "major": major,
                "vendor": "temurin",
                "arch": "x64",
                "version": format!("{major}.0.0")
            }]
        });
        fs::write(cfg.join("java.json"), serde_json::to_vec(&registry).unwrap()).unwrap();
        java_id
    }

    fn make_harness(java_major: i32, with_version: bool, lib_url: Option<String>) -> LaunchHarness {
        let cfg = TestDir::new("launch-cfg");
        let cache = TestDir::new("launch-cache");
        let data = TestDir::new("launch-data");
        let log = TestDir::new("launch-log");
        let root = TestDir::new("launch-root");
        let logs = Arc::new(Logs::init(log.path().to_path_buf()).unwrap());
        let java_id = write_fake_java(&cfg.path(), &data.path(), java_major);
        let java = Arc::new(
            JavaService::new(
                cfg.path().to_path_buf(),
                cache.path().to_path_buf(),
                data.path().to_path_buf(),
                "http://127.0.0.1:1".to_string(),
            )
            .unwrap(),
        );
        let engine = DownloadEngine::official_only(TEST_CONCURRENCY).allow_host("127.0.0.1");
        let versions = Arc::new(VersionListService::new(
            cache.path().to_path_buf(),
            "http://127.0.0.1:1/manifest.json".to_string(),
        ));
        let installer = VersionInstaller::new(engine, versions, logs.clone());
        let launcher = Launcher::new(java, logs, installer);

        let instances = Arc::new(InstanceManager::load(cfg.path().to_path_buf()).unwrap());
        let auth = DirAuthorizer::new();
        let picked = auth
            .pick(
                DirPurpose::GameRoot,
                DirMode::ReadWrite,
                root.path().to_path_buf(),
            )
            .unwrap();
        let instance_id = instances
            .create(
                &auth,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "l".into(),
                    dir_id: picked.dir_id,
                    storage_mode: "shared".into(),
                    version_id: None,
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap();

        if with_version {
            let jar = b"main-jar-bytes".to_vec();
            let vdir = root.path().join("versions/1.0.0");
            fs::create_dir_all(&vdir).unwrap();
            fs::write(vdir.join("1.0.0.jar"), &jar).unwrap();
            let mut vj = json!({
                "id": "1.0.0",
                "type": "release",
                "mainClass": "net.minecraft.client.Main",
                "minecraftArguments": "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory}",
                "javaVersion": {"majorVersion": 21},
                "libraries": [],
                "downloads": {"client": {"sha1": sha1_hex(&jar)}}
            });
            if let Some(url) = lib_url {
                let lib_bytes = b"lib-bytes-for-repair".to_vec();
                let sha = sha1_hex(&lib_bytes);
                fs::create_dir_all(root.path().join("libraries/g/r/1.0")).unwrap();
                vj["libraries"] = json!([{
                    "name": "g:r:1.0",
                    "downloads": {"artifact": {
                        "path": "g/r/1.0/r-1.0.jar",
                        "url": url,
                        "sha1": sha,
                        "size": lib_bytes.len()
                    }}
                }]);
            }
            fs::write(
                vdir.join("1.0.0.json"),
                serde_json::to_vec(&vj).unwrap(),
            )
            .unwrap();
            instances.set_version(&instance_id, "1.0.0").unwrap();
        }

        LaunchHarness {
            _cfg: cfg,
            _cache: cache,
            _data: data,
            log_dir: log.path().to_path_buf(),
            _log: log,
            root: root.path().to_path_buf(),
            _root: root,
            instances,
            launcher,
            java_id,
            instance_id,
        }
    }

    impl LaunchHarness {
        fn launch(&self, options: LaunchOptions) -> Result<LaunchOut, ApiError> {
            self.launcher.launch_game(
                &self.instances,
                &self.instance_id,
                &self.java_id,
                "offline-account",
                &options,
            )
        }

        fn log_text(&self) -> String {
            fs::read_to_string(self.log_dir.join("launch.log")).unwrap_or_default()
        }

        fn wait_log_contains(&self, needle: &str, secs: u64) -> String {
            let deadline = Instant::now() + Duration::from_secs(secs);
            loop {
                let text = self.log_text();
                if text.contains(needle) {
                    return text;
                }
                if Instant::now() > deadline {
                    panic!("等待 launch.log 出现 {needle:?} 超时；当前内容：\n{text}");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    fn opts() -> LaunchOptions {
        LaunchOptions {
            memory_mb: 1024,
            min_memory_mb: 512,
            window_width: 0,
            window_height: 0,
            fullscreen: false,
            jvm_preset: "balanced".into(),
            arg_preset: vec![],
        }
    }

    #[test]
    fn launch_spawns_writes_main_class_line_stays_alive_then_stop() {
        let h = make_harness(21, true, None);
        let out = h.launch(opts()).unwrap();
        assert!(out.pid > 0);
        assert_eq!(out.log_stream_id.len(), 36);

        // 条件 1：进程 spawn 成功
        assert!(h.launcher.is_running(&h.instance_id));
        // 条件 2：launch.log 出现主类启动行
        let text = h.wait_log_contains("主类启动", 5);
        assert!(text.contains("mainClass=net.minecraft.client.Main"), "日志：\n{text}");
        // 游戏进程输出也进入 launch.log
        let text = h.wait_log_contains("MainClassStarted", 5);
        assert!(text.contains("[stdout] MainClassStarted"), "日志：\n{text}");

        // 条件 3：10 秒内不异常退出
        std::thread::sleep(Duration::from_secs(10));
        assert!(h.launcher.is_running(&h.instance_id), "10 秒内不应退出");
        let text = h.log_text();
        assert!(!text.contains("进程退出"), "10 秒内不应出现进程退出：\n{text}");

        // 然后主动结束进程（核心内部能力，不暴露新命令）
        h.launcher.stop(&h.instance_id).unwrap();
        assert!(!h.launcher.is_running(&h.instance_id));
        let text = h.log_text();
        assert!(text.contains("已被主动结束"), "日志：\n{text}");
    }

    #[test]
    fn java_major_mismatch_is_rejected_with_required_major() {
        let h = make_harness(17, true, None);
        let err = h.launch(opts()).unwrap_err();
        assert_eq!(err.code, ErrorCode::JavaVersionMismatch);
        assert!(err.message.contains("21"), "应说明需要哪个大版本：{}", err.message);
    }

    #[test]
    fn arg_preset_unknown_key_is_invalid_argument_naming_key() {
        let h = make_harness(21, true, None);
        let mut o = opts();
        o.arg_preset = vec!["fullscreen".into(), "bogusKey".into()];
        let err = h.launch(o).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert!(err.message.contains("bogusKey"), "应点名违规键：{}", err.message);
    }

    #[test]
    fn launch_without_version_is_instance_path_invalid() {
        let h = make_harness(21, false, None);
        let err = h.launch(opts()).unwrap_err();
        assert_eq!(err.code, ErrorCode::InstancePathInvalid);
    }

    #[test]
    fn unknown_java_id_is_java_not_authorized_and_malformed_is_invalid_argument() {
        let h = make_harness(21, true, None);
        let err = h
            .launcher
            .launch_game(&h.instances, &h.instance_id, &Uuid::new_v4().to_string(), "a", &opts())
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::JavaNotAuthorized);
        let err = h
            .launcher
            .launch_game(&h.instances, &h.instance_id, "not-a-uuid", "a", &opts())
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn missing_library_is_auto_repaired_before_launch() {
        // 本地假服务提供库文件
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let lib_bytes = b"lib-bytes-for-repair".to_vec();
        let lib_for_server = lib_bytes.clone();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let sf = stop_flag.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if sf.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { break };
                let lib = lib_for_server.clone();
                std::thread::spawn(move || serve_file(stream, &lib));
            }
        });
        let url = format!("http://{addr}/libs/g/r/1.0/r-1.0.jar");
        let h = make_harness(21, true, Some(url));
        let lib_path = h.root.join("libraries/g/r/1.0/r-1.0.jar");
        assert!(!lib_path.is_file(), "启动前库应缺失");

        let out = h.launch(opts()).unwrap();
        assert!(out.pid > 0);
        assert!(lib_path.is_file(), "启动前应自动补齐缺失库");
        assert_eq!(fs::read(&lib_path).unwrap(), lib_bytes);
        h.launcher.stop(&h.instance_id).unwrap();
        stop_flag.store(true, Ordering::SeqCst);
    }

    #[test]
    fn second_launch_while_running_is_instance_busy() {
        let h = make_harness(21, true, None);
        let _ = h.launch(opts()).unwrap();
        let err = h.launch(opts()).unwrap_err();
        assert_eq!(err.code, ErrorCode::InstanceBusy);
        h.launcher.stop(&h.instance_id).unwrap();
    }

    fn serve_file(mut stream: TcpStream, body: &[u8]) {
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    }

    /// 真实链路验收（需真实网络 + 图形环境）：
    /// 安装 Java 8（Adoptium）→ 安装 1.7.10 → 启动游戏 → 观察主类启动行与 10 秒存活 → 结束进程。
    /// 手动运行：xvfb-run -a cargo test -p blockrealm-core real_launch_1_7_10 -- --ignored --nocapture
    #[test]
    #[ignore = "真实网络与图形环境：安装 Java 8 + 1.7.10 并真实启动，仅验收时手动运行"]
    fn real_launch_1_7_10() {
        use crate::install::VersionInfo;
        use crate::java::DEFAULT_ADOPTIUM_URL;
        use crate::task::{TaskEvent, TaskManager};
        use crate::versions::DEFAULT_MANIFEST_URL;
        let cfg = TestDir::new("real-l-cfg");
        let cache = TestDir::new("real-l-cache");
        let data = TestDir::new("real-l-data");
        let log = TestDir::new("real-l-log");
        let root = TestDir::new("real-l-root");
        let logs = Arc::new(Logs::init(log.path().to_path_buf()).unwrap());
        let versions = Arc::new(VersionListService::new(
            cache.path().to_path_buf(),
            DEFAULT_MANIFEST_URL.to_string(),
        ));
        let java = Arc::new(
            JavaService::new(
                cfg.path().to_path_buf(),
                cache.path().to_path_buf(),
                data.path().to_path_buf(),
                DEFAULT_ADOPTIUM_URL.to_string(),
            )
            .unwrap(),
        );
        let engine = DownloadEngine::official_only(TEST_CONCURRENCY);
        let installer = VersionInstaller::new(engine, versions, logs.clone());
        let launcher = Launcher::new(java.clone(), logs.clone(), installer.clone());
        let instances = Arc::new(InstanceManager::load(cfg.path().to_path_buf()).unwrap());
        let auth = DirAuthorizer::new();
        let picked = auth
            .pick(
                DirPurpose::GameRoot,
                DirMode::ReadWrite,
                root.path().to_path_buf(),
            )
            .unwrap();
        let instance_id = instances
            .create(
                &auth,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "real".into(),
                    dir_id: picked.dir_id,
                    storage_mode: "shared".into(),
                    version_id: None,
                    loader_type: None,
                    loader_version: None,
                },
            )
            .unwrap();
        let tasks = TaskManager::new();
        let (tx, rx) = std::sync::mpsc::channel();
        tasks.set_emitter(move |e| {
            let _ = tx.send(e.clone());
        });
        let wait_task = |task_id: &str, secs: u64| -> Result<Value, (String, String)> {
            let deadline = Instant::now() + Duration::from_secs(secs);
            loop {
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(TaskEvent::Done(d)) if d.task_id == task_id => return Ok(d.result),
                    Ok(TaskEvent::Error(e)) if e.task_id == task_id => {
                        return Err((e.code, e.message))
                    }
                    Ok(_) => {}
                    Err(_) if Instant::now() > deadline => {
                        return Err(("TIMEOUT".into(), "等待任务超时".into()))
                    }
                    Err(_) => {}
                }
            }
        };

        // 1) 安装 Java 8
        let list = java.list_runtimes().expect("拉取 Adoptium 列表失败");
        println!("[real-launch] Java 列表 source={} 档数={}", list.source, list.runtimes.len());
        let j8 = list
            .runtimes
            .iter()
            .find(|r| r.major == 8)
            .expect("Adoptium 列表缺少 Java 8");
        println!("[real-launch] 安装 Java 8: {}", j8.runtime_id);
        let tid = java.install(&j8.runtime_id, &tasks).expect("创建 install_java 任务失败");
        let java_result = wait_task(&tid, 600).unwrap_or_else(|(c, m)| panic!("安装 Java 8 失败：{c} {m}"));
        let java_id = java_result["javaId"].as_str().expect("javaId 缺失").to_string();
        println!("[real-launch] Java 8 已登记 javaId={java_id}");

        // 2) 安装 1.7.10
        let tid = installer
            .install_version(
                &instances,
                &launcher,
                &tasks,
                &instance_id,
                &VersionInfo {
                    version_id: "1.7.10".into(),
                    loader_type: "vanilla".into(),
                    loader_version: String::new(),
                },
            )
            .expect("创建 install_version 任务失败");
        wait_task(&tid, 1200).unwrap_or_else(|(c, m)| panic!("安装 1.7.10 失败：{c} {m}"));
        println!("[real-launch] 1.7.10 安装完成");

        // 3) 启动游戏
        let opts = LaunchOptions {
            memory_mb: 1024,
            min_memory_mb: 512,
            window_width: 854,
            window_height: 480,
            fullscreen: false,
            jvm_preset: "balanced".into(),
            arg_preset: vec![],
        };
        let out = launcher
            .launch_game(&instances, &instance_id, &java_id, "offline", &opts)
            .unwrap_or_else(|e| panic!("launch_game 失败：{} {}", e.code.as_str(), e.message));
        println!("[real-launch] 已 spawn pid={} logStreamId={}", out.pid, out.log_stream_id);

        let log_path = log.path().join("launch.log");
        let read_log = || fs::read_to_string(&log_path).unwrap_or_default();
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let text = read_log();
            if text.contains("主类启动") {
                break;
            }
            if Instant::now() > deadline {
                panic!("等待主类启动行超时，launch.log 末尾：\n{}", tail_lines(&text, 60));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        // 10 秒存活观察
        std::thread::sleep(Duration::from_secs(10));
        let alive = launcher.is_running(&instance_id);
        let text = read_log();
        println!("[real-launch] 10 秒后存活={alive}；launch.log 末尾：\n{}", tail_lines(&text, 50));
        launcher.stop(&instance_id).unwrap();
        assert!(alive, "游戏进程在 10 秒内退出，launch.log 末尾：\n{}", tail_lines(&text, 80));
    }

    fn tail_lines(text: &str, n: usize) -> String {
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(n);
        lines[start..].join("\n")
    }

    #[test]
    fn classpath_includes_maven_only_libraries() {
        let sep = std::path::MAIN_SEPARATOR;
        let merged = json!({
            "libraries": [
                {"name": "org.ow2.asm:asm:9.6"},
                {"name": "g:r:1.0", "downloads": {"artifact": {"path": "g/r/1.0/r-1.0.jar"}}},
                {"name": "g:skip:1.0", "rules": [{"action": "disallow"}]}
            ]
        });
        let cp = build_classpath(Path::new("R"), "fabric-loader-0.15.10-1.20.1", &merged);
        let asm = format!("R{sep}libraries{sep}org{sep}ow2{sep}asm{sep}asm{sep}9.6{sep}asm-9.6.jar");
        let art = format!("R{sep}libraries{sep}g{sep}r{sep}1.0{sep}r-1.0.jar");
        assert!(cp.contains(&asm), "cp={cp}");
        assert!(cp.contains(&art), "cp={cp}");
        assert!(!cp.contains("skip"), "被 rules 拒绝的库不应进入 classpath：{cp}");
        assert!(cp.contains("fabric-loader-0.15.10-1.20.1.jar"), "cp={cp}");
    }
}
