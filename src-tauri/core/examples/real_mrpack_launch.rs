//! 验收 #1 续：对真实 .mrpack 安装完成的实例做启动前置校验并真实拉起，
//! 复用同一份 AppDirs（cfg/log/cache/data）与已安装的 Java 17 运行时。

use blockrealm_core::core::{AppDirs, Core};
use blockrealm_core::launch::LaunchOptions;
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() {
    let base = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/br-real-mrpack-6101"));
    let dirs = AppDirs {
        config: base.join("cfg"),
        log: base.join("log"),
        cache: base.join("cache"),
        data: base.join("data"),
    };
    let core = Core::init(dirs).expect("Core::init");
    let list = core.instances.list().expect("list");
    println!("[launch-check] instances={list:?}");
    assert_eq!(list.len(), 1);
    let inst = &list[0];
    assert_eq!(inst.loader_type, "fabric");
    assert!(inst.version_id.contains("1.20.1"), "versionId={}", inst.version_id);
    let iid = inst.instance_id.clone();

    // 读取已登记的 Java 17 运行时 id
    let java_cfg: Value = serde_json::from_str(
        &std::fs::read_to_string(base.join("cfg").join("java.json")).expect("读 java.json"),
    )
    .expect("解析 java.json");
    let java_id = java_cfg["runtimes"]
        .as_array()
        .and_then(|arr| arr.iter().find(|r| r["major"].as_i64() == Some(17)))
        .and_then(|r| r["javaId"].as_str())
        .expect("java 17 运行时")
        .to_string();
    println!("[launch-check] javaId={java_id}");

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
        .unwrap_or_else(|e| {
            panic!(
                "launch_game 失败：{} {} detail={:?}",
                e.code.as_str(),
                e.message,
                e.detail
            )
        });
    println!(
        "[launch-check] launched pid={} logStream={}",
        launched.pid, launched.log_stream_id
    );

    let log_path = core.dirs.log.join("launch.log");
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut text;
    loop {
        text = std::fs::read_to_string(&log_path).unwrap_or_default();
        if text.contains("主类启动") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "等待主类启动超时（运行中={}）：\n{text}",
            core.launcher.is_running(&iid)
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    for line in text.lines() {
        if line.contains("[launch]") {
            println!("[launch.log] {line}");
        }
    }
    // 观察若干秒进程存活并抓取玩家可见日志（xvfb 下可看到 Fabric 加载模组）
    std::thread::sleep(Duration::from_secs(8));
    println!(
        "[launch-check] running_after_8s={}",
        core.launcher.is_running(&iid)
    );
    let after = std::fs::read_to_string(&log_path).unwrap_or_default();
    for line in after.lines().rev().take(25).collect::<Vec<_>>().into_iter().rev() {
        println!("[launch.log] {line}");
    }
    let _ = core.launcher.stop(&iid);
    println!("[launch-check] PASS");
}
