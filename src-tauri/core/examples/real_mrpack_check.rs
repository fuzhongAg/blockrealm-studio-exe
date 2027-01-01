use blockrealm_core::authorize::{DirMode, DirPurpose, FilePurpose};
use blockrealm_core::core::{AppDirs, Core};
use blockrealm_core::launch::LaunchOptions;
use blockrealm_core::modpack::{InstallParams, InspectParams};
use blockrealm_core::task::TaskEvent;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn main() {
    let base = std::env::temp_dir().join(format!("br-real-mrpack-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dirs = AppDirs {
        config: base.join("cfg"),
        log: base.join("log"),
        cache: base.join("cache"),
        data: base.join("data"),
    };
    let core = Core::init(dirs).expect("Core::init");
    let (tx, rx) = mpsc::channel();
    core.tasks.set_emitter(move |e| {
        let _ = tx.send(e.clone());
    });

    let pack_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../mrpack_samples/fps_modpack_1.8.mrpack");
    let handle = core
        .file_authorizer
        .pick(FilePurpose::ImportMrpack, pack_path.clone())
        .expect("pick mrpack");
    let inspect = core
        .modpack
        .inspect(&InspectParams { file_id: handle.id.clone() })
        .expect("inspect");
    println!(
        "[real-mrpack] inspect: name={} mc={} loader={} {} files={} install={} bytes={} overrides={}",
        inspect.name,
        inspect.minecraft_version,
        inspect.loader_type,
        inspect.loader_version,
        inspect.files_count,
        inspect.install_files_count,
        inspect.download_bytes,
        inspect.overrides_count
    );

    let root = base.join("instance-root");
    std::fs::create_dir_all(&root).unwrap();
    let picked = core
        .authorizer
        .pick(
            DirPurpose::InstanceDir,
            DirMode::ReadWrite,
            root.clone(),
        )
        .expect("pick dir");
    let out = core
        .modpack
        .install(
            &core.authorizer,
            &InstallParams {
                file_id: handle.id.clone(),
                target_mode: "new".to_string(),
                instance_id: None,
                dir_id: Some(picked.dir_id.clone()),
                storage_mode: Some("isolated".to_string()),
                instance_name: None,
            },
        )
        .expect("start install");
    println!("[real-mrpack] install task={}", out.task_id);

    let wait_task = |task_id: &str, secs: u64, label: &str| -> Result<Value, (String, String)> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut last_phase = None;
        let mut last_done = 0u64;
        let mut last_pct = 0u64;
        let mut last_log = Instant::now();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(("TIMEOUT".to_string(), format!("{label} 等待超时")));
            }
            match rx.recv_timeout(left.min(Duration::from_secs(1))) {
                Ok(TaskEvent::Progress(p)) if p.task_id == task_id => {
                    let pct = if p.total > 0 { p.done * 100 / p.total } else { 0 };
                    if last_phase != Some(p.phase) || p.done == p.total || pct >= last_pct + 5
                        || last_log.elapsed() > Duration::from_secs(20)
                    {
                        println!(
                            "[{label}] phase={:?} done={}/{} speed={}",
                            p.phase, p.done, p.total, p.speed
                        );
                        last_phase = Some(p.phase);
                        last_pct = pct;
                        last_log = Instant::now();
                    }
                    assert!(p.done >= last_done, "done 倒退");
                    last_done = p.done;
                }
                Ok(TaskEvent::Done(d)) if d.task_id == task_id => return Ok(d.result),
                Ok(TaskEvent::Error(e)) if e.task_id == task_id => {
                    return Err((e.code, e.message));
                }
                Ok(TaskEvent::Cancelled(c)) if c.task_id == task_id => {
                    return Err(("CANCELLED".to_string(), c.reason));
                }
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(e) => return Err(("CHANNEL".to_string(), format!("{label} 接收事件失败：{e}"))),
            }
        }
    };

    let result = wait_task(&out.task_id, 7200, "mrpack")
        .unwrap_or_else(|(c, m)| panic!("mrpack 任务失败：{c} {m}"));
    println!("[real-mrpack] install result={result}");
    assert_eq!(result["failedFiles"].as_array().unwrap().len(), 0);
    assert_eq!(result["installedFilesCount"].as_u64().unwrap(), 12);
    assert_eq!(result["overridesApplied"].as_u64().unwrap(), 13);
    assert!(root.join("mods/sodium-fabric-0.5.8+mc1.20.1.jar").is_file());
    assert!(root.join("config/sodium-options.json").is_file());
    assert!(root.join("options.txt").is_file());
    assert!(!root.join("overrides").exists());
    assert!(root.join(".blockrealm/modpack.json").is_file());
    let meta = std::fs::read_to_string(root.join(".blockrealm/modpack.json")).unwrap();
    println!("[real-mrpack] metadata={meta}");

    // 安装 Java 17（真实下载）并做启动前置检查 + 真实 spawn
    let list = core.java.list_runtimes().expect("list java");
    let j17 = list
        .runtimes
        .iter()
        .find(|r| r.major == 17)
        .expect("java 17");
    println!("[real-mrpack] install java: {}", j17.runtime_id);
    let mut jr: Option<Value> = None;
    for attempt in 1..=5 {
        let jt = core.java.install(&j17.runtime_id, &core.tasks).expect("java task");
        match wait_task(&jt, 1800, "java") {
            Ok(v) => {
                jr = Some(v);
                break;
            }
            Err((code, msg)) if attempt < 5 && matches!(code.as_str(), "NETWORK_TIMEOUT" | "RATE_LIMITED" | "DOWNLOAD_FAILED") => {
                println!("[real-mrpack] java 第 {attempt} 次失败：{code} {msg}，重试");
                std::thread::sleep(Duration::from_secs(1));
            }
            Err((code, msg)) => panic!("java 安装失败：{code} {msg}"),
        }
    }
    let jr = jr.expect("java 安装未完成");
    let java_id = jr["javaId"].as_str().expect("javaId").to_string();
    println!("[real-mrpack] javaId={java_id}");

    let list = core.instances.list().unwrap();
    println!("[real-mrpack] instances={:?}", list);
    let iid = list[0].instance_id.clone();
    assert_eq!(list[0].version_id, "fabric-loader-0.15.10-1.20.1");
    assert_eq!(list[0].loader_type, "fabric");
    let opts = LaunchOptions {
        memory_mb: 1024,
        min_memory_mb: 512,
        window_width: 854,
        window_height: 480,
        fullscreen: false,
        jvm_preset: "balanced".to_string(),
        arg_preset: vec![],
    };
    let launched = core
        .launcher
        .launch_game(&core.instances, &iid, &java_id, "offline", &opts)
        .unwrap_or_else(|e| panic!("launch_game 失败：{} {}", e.code.as_str(), e.message));
    println!("[real-mrpack] launched pid={} logStream={}", launched.pid, launched.log_stream_id);
    let log_path = core.dirs.log.join("launch.log");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut text;
    loop {
        text = std::fs::read_to_string(&log_path).unwrap_or_default();
        if text.contains("主类启动") {
            break;
        }
        assert!(Instant::now() < deadline, "等待主类启动超时：\n{text}");
        std::thread::sleep(Duration::from_millis(200));
    }
    for line in text.lines() {
        if line.contains("主类启动") || line.contains("mainClass") || line.contains("java") {
            println!("[launch.log] {line}");
        }
    }
    let _ = core.launcher.stop(&iid);
    println!("[real-mrpack] PASS");
    let _ = std::fs::remove_dir_all(&base);
}
