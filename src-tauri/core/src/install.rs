//! 版本安装（1.3.1 launcher/install_version + 2.1 版本 JSON 合并 + 2.2 资源完整性）。
//!
//! - 版本 JSON 合并：有 inheritsFrom 先载父再被子覆盖；libraries 取并集按 name 去重（子版本优先）；
//!   arguments.game / arguments.jvm 父在前、子在后拼接；downloads 按键合并；
//! - 下载：client jar、libraries（artifact + 当前系统 natives 分类器）、assetIndex 单独下、
//!   objects 逐个拉取并全部校验 SHA1；已存在且哈希一致的文件直接跳过；
//! - 单文件校验失败重试 1 次，仍失败报 HASH_MISMATCH 并中止任务，不静默跳过；
//! - 断点续传与候选/禁源/降级全部走 DownloadEngine（CONTRACT 第 5 节七条）；
//! - 同一实例重复安装按文件级幂等处理：校验通过的文件跳过，哈希不符的重新下载修复。

use crate::downloader::{hash_file, DownloadEngine, ExpectedHash, HashAlg};
use crate::error::{ApiError, ErrorCode};
use crate::instance::{InstanceManager, LOADER_TYPES};
use crate::launch::Launcher;
use crate::logs::{LogType, Logs};
use crate::task::{Phase, TaskCtl, TaskManager};
use crate::versions::VersionListService;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// install_version 入参的 versionInfo（1.3.1）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionInfo {
    pub version_id: String,
    #[serde(default)]
    pub loader_type: String,
    #[serde(default)]
    pub loader_version: String,
}

/// 任务完成出参（安装类统一为 { instanceId, versionId }）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallDone {
    pub instance_id: String,
    pub version_id: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Job {
    pub(crate) url: String,
    pub(crate) dest: PathBuf,
    pub(crate) hashes: Vec<ExpectedHash>,
    pub(crate) size: Option<u64>,
}

/// asset object 官方基址（候选替换由下载引擎按前缀处理）。
pub const DEFAULT_ASSETS_BASE: &str = "https://resources.download.minecraft.net";

/// 版本安装服务。
#[derive(Clone)]
pub struct VersionInstaller {
    engine: DownloadEngine,
    versions: Arc<VersionListService>,
    logs: Arc<Logs>,
    assets_base: String,
    /// 正在安装（install_version / install_overlay）的实例集合，同实例并发安装返回 INSTANCE_BUSY。
    busy: Arc<Mutex<HashSet<String>>>,
}

impl VersionInstaller {
    pub fn new(
        engine: DownloadEngine,
        versions: Arc<VersionListService>,
        logs: Arc<Logs>,
    ) -> Self {
        Self {
            engine,
            versions,
            logs,
            assets_base: DEFAULT_ASSETS_BASE.to_string(),
            busy: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// 标记实例进入安装中；已占用返回 false（调用方返回 INSTANCE_BUSY）。
    pub(crate) fn try_mark_busy(&self, instance_id: &str) -> bool {
        match self.busy.lock() {
            Ok(mut g) => g.insert(instance_id.to_string()),
            Err(_) => false,
        }
    }

    pub(crate) fn unmark_busy(&self, instance_id: &str) {
        if let Ok(mut g) = self.busy.lock() {
            g.remove(instance_id);
        }
    }

    pub(crate) fn is_busy(&self, instance_id: &str) -> bool {
        self.busy
            .lock()
            .map(|g| g.contains(instance_id))
            .unwrap_or(false)
    }

    /// 同步安装一个版本目录（版本 JSON 合并 + 下载 + 校验 + 登记实例版本）。
    /// 供 vanilla 任务体与加载器/叠加层安装复用；调用前由调用方保证实例不在运行。
    pub(crate) fn install_into(
        &self,
        instances: &Arc<InstanceManager>,
        root: &Path,
        instance_id: &str,
        version_id: &str,
        loader_type: Option<&str>,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        self.logs.write(
            LogType::App,
            &format!("install_version 开始：instance={instance_id} version={version_id}"),
        );

        // 1) 版本 JSON（含 inheritsFrom 链）合并
        let merged = self.fetch_and_merge(root, version_id, ctl)?;

        // 2) 核心文件计划：client jar + libraries + assetIndex
        let (core_jobs, asset_index_path) = plan_core_jobs(root, version_id, &merged)?;
        let core_total: u64 = core_jobs.iter().filter_map(|j| j.size).sum();
        let done_bytes = AtomicU64::new(0);
        ctl.progress(Phase::Download, 0, core_total.max(1), 0);
        if let Err(e) = self.download_jobs(&core_jobs, ctl, &done_bytes, core_total.max(1)) {
            self.maybe_cleanup(ctl, &core_jobs);
            return Err(e);
        }

        // 3) assetIndex 单独下完后解析 objects，逐个拉取
        let mut all_jobs = core_jobs;
        if let Some(index_path) = asset_index_path {
            let object_jobs = plan_asset_objects(root, &index_path, &self.assets_base)?;
            let objects_total: u64 = object_jobs.iter().filter_map(|j| j.size).sum();
            let grand_total = core_total + objects_total;
            ctl.progress(
                Phase::Download,
                done_bytes.load(Ordering::SeqCst),
                grand_total.max(1),
                0,
            );
            if let Err(e) = self.download_jobs(&object_jobs, ctl, &done_bytes, grand_total.max(1)) {
                self.maybe_cleanup(ctl, &object_jobs);
                return Err(e);
            }
            all_jobs.extend(object_jobs);
        }

        // 4) 全部校验（哈希逐一核对；装完走到校验完成）
        let total_jobs = all_jobs.len() as u64;
        ctl.progress(Phase::Verify, 0, total_jobs.max(1), 0);
        for (i, job) in all_jobs.iter().enumerate() {
            ctl.checkpoint()?;
            verify_job(job)?;
            ctl.progress(Phase::Verify, (i + 1) as u64, total_jobs.max(1), 0);
        }

        // 5) 登记实例当前版本（加载器安装同时写 loaderType）
        instances.set_version_with_loader(instance_id, version_id, loader_type)?;
        self.logs.write(
            LogType::App,
            &format!(
                "install_version 完成：instance={instance_id} version={version_id} files={}",
                all_jobs.len()
            ),
        );
        Ok(json!({ "instanceId": instance_id, "versionId": version_id }))
    }

    /// 覆盖 asset object 基址（测试/镜像用；生产保持官方基址，由下载引擎候选替换）。
    pub fn with_assets_base(mut self, base: &str) -> Self {
        self.assets_base = base.trim_end_matches('/').to_string();
        self
    }

    /// launcher/install_version：参数校验后返回 taskId，任务体执行安装。
    pub fn install_version(
        &self,
        instances: &Arc<InstanceManager>,
        launcher: &Launcher,
        tasks: &TaskManager,
        instance_id: &str,
        info: &VersionInfo,
    ) -> Result<String, ApiError> {
        let record = instances.find(instance_id)?;
        if launcher.is_running(instance_id) || self.is_busy(instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "实例正在运行或有安装任务进行中，无法安装版本",
            ));
        }
        let version_id = info.version_id.trim().to_string();
        if version_id.is_empty() {
            return Err(ApiError::new(ErrorCode::InvalidArgument, "versionId 不能为空"));
        }
        let loader_type = if info.loader_type.trim().is_empty() {
            "vanilla"
        } else {
            info.loader_type.trim()
        };
        if !LOADER_TYPES.contains(&loader_type) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("loaderType 取值非法：{loader_type}（应为七值枚举之一）"),
            ));
        }
        if loader_type != "vanilla" {
            return Err(ApiError::new(
                ErrorCode::LoaderUnsupported,
                format!("加载器 {loader_type} 的安装暂不支持（当前仅支持 vanilla）"),
            ));
        }
        // 版本号合法性：既不在可装清单也不在本地已装清单 → INVALID_ARGUMENT（下载尚未开始）。
        if self.versions.lookup(&version_id)?.is_none() {
            let local_json = PathBuf::from(&record.dir_path)
                .join("versions")
                .join(&version_id)
                .join(format!("{version_id}.json"));
            if !local_json.is_file() {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("版本 {version_id} 不在可装清单内"),
                ));
            }
        }
        if !self.try_mark_busy(instance_id) {
            return Err(ApiError::new(
                ErrorCode::InstanceBusy,
                "该实例已有安装任务进行中",
            ));
        }
        let svc = self.clone();
        let instances2 = instances.clone();
        let iid = instance_id.to_string();
        let vid = version_id;
        Ok(tasks.spawn(true, move |ctl| {
            let res = svc.install_into(&instances2, &PathBuf::from(&record.dir_path), &iid, &vid, None, &ctl);
            svc.unmark_busy(&iid);
            res
        }))
    }

    fn maybe_cleanup(&self, ctl: &TaskCtl, jobs: &[Job]) {
        if ctl.clean_cache() {
            for job in jobs {
                cleanup_job_parts(&job.dest);
            }
        }
    }

    /// 文件级并发下载（并发上限 = 引擎并发：生产 8 / 测试 4）。
    fn download_jobs(
        &self,
        jobs: &[Job],
        ctl: &TaskCtl,
        done_bytes: &AtomicU64,
        total: u64,
    ) -> Result<(), ApiError> {
        if jobs.is_empty() {
            return Ok(());
        }
        let next = AtomicUsize::new(0);
        let first_err: Mutex<Option<ApiError>> = Mutex::new(None);
        let workers = self.engine.concurrency().min(jobs.len()).max(1);
        let quiet = ctl.quiet();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    if first_err.lock().map(|g| g.is_some()).unwrap_or(false) {
                        break;
                    }
                    let idx = next.fetch_add(1, Ordering::SeqCst);
                    if idx >= jobs.len() {
                        break;
                    }
                    let job = &jobs[idx];
                    match crate::downloader::retry_transient(&quiet, 2, || {
                        self.engine.download_file(
                            &job.url,
                            &job.dest,
                            &job.hashes,
                            job.size,
                            &quiet,
                        )
                    }) {
                        Ok(()) => {
                            let d = done_bytes.fetch_add(job.size.unwrap_or(0), Ordering::SeqCst)
                                + job.size.unwrap_or(0);
                            ctl.progress(Phase::Download, d, total.max(d), 0);
                        }
                        Err(e) => {
                            let mut g = first_err.lock().unwrap();
                            if g.is_none() {
                                *g = Some(e);
                            }
                            break;
                        }
                    }
                });
            }
        });
        match first_err.into_inner().unwrap() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// 启动前检查 libraries 完整性：缺失或哈希不符的自动补齐（launch_game 同步调用）。
    pub(crate) fn repair_libraries(
        &self,
        root: &Path,
        version_id: &str,
        merged: &Value,
    ) -> Result<(), ApiError> {
        let (jobs, _) = plan_core_jobs(root, version_id, merged)?;
        let libs_dir = root.join("libraries");
        let ctl = TaskCtl::detached();
        for job in jobs.iter().filter(|j| j.dest.starts_with(&libs_dir)) {
            if verify_job(job).is_ok() {
                continue;
            }
            self.logs.write(
                LogType::App,
                &format!(
                    "launch 前自动补齐缺失库：{}",
                    job.dest.file_name().and_then(|n| n.to_str()).unwrap_or("?")
                ),
            );
            crate::downloader::retry_transient(&ctl, 2, || {
                self.engine
                    .download_file(&job.url, &job.dest, &job.hashes, job.size, &ctl)
            })?;
            verify_job(job)?;
        }
        Ok(())
    }

    fn fetch_and_merge(
        &self,
        root: &Path,
        version_id: &str,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        let mut visiting = HashSet::new();
        self.load_merged_fetching(root, version_id, &mut visiting, ctl)
    }

    fn load_merged_fetching(
        &self,
        root: &Path,
        version_id: &str,
        visiting: &mut HashSet<String>,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        if !visiting.insert(version_id.to_string()) {
            return Err(ApiError::new(
                ErrorCode::DownloadFailed,
                "版本继承链存在环，拒绝合并",
            ));
        }
        let child = self.ensure_version_json(root, version_id, ctl)?;
        let parent_id = child
            .get("inheritsFrom")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let merged = if parent_id.is_empty() {
            child
        } else {
            let parent = self.load_merged_fetching(root, &parent_id, visiting, ctl)?;
            merge_version_json(&child, &parent)
        };
        Ok(merged)
    }

    fn ensure_version_json(
        &self,
        root: &Path,
        version_id: &str,
        ctl: &TaskCtl,
    ) -> Result<Value, ApiError> {
        let path = root
            .join("versions")
            .join(version_id)
            .join(format!("{version_id}.json"));
        let local_bytes = fs::read(&path).ok();
        let vref = self.versions.lookup(version_id)?;
        if let Some(v) = &vref {
            if let Some(bytes) = &local_bytes {
                let hash_ok = v.sha1.is_empty() || sha1_hex(bytes).eq_ignore_ascii_case(&v.sha1);
                if hash_ok {
                    if let Ok(val) = serde_json::from_slice::<Value>(bytes) {
                        return Ok(val);
                    }
                }
            }
            if v.url.is_empty() {
                return Err(ApiError::new(
                    ErrorCode::DownloadFailed,
                    "清单未提供版本 JSON 的下载地址",
                ));
            }
            let mut last_err: Option<ApiError> = None;
            for attempt in 0..2 {
                ctl.checkpoint()?;
                match crate::downloader::retry_transient(ctl, 2, || {
                    self.engine.fetch_bytes(&v.url, ctl)
                }) {
                    Ok(bytes) => {
                        if !v.sha1.is_empty()
                            && !sha1_hex(&bytes).eq_ignore_ascii_case(&v.sha1)
                        {
                            last_err = Some(
                                ApiError::new(ErrorCode::HashMismatch, "版本 JSON 哈希校验失败")
                                    .with_detail(format!(
                                        "版本 JSON（{version_id}，{}）：哈希与清单不一致",
                                        crate::downloader::host_of(&v.url)
                                    )),
                            );
                            if attempt == 0 {
                                continue;
                            }
                            break;
                        }
                        let val: Value = serde_json::from_slice(&bytes).map_err(|e| {
                            ApiError::new(
                                ErrorCode::DownloadFailed,
                                format!("版本 JSON 解析失败：{e}"),
                            )
                        })?;
                        if let Some(parent) = path.parent() {
                            fs::create_dir_all(parent).map_err(|e| {
                                ApiError::new(ErrorCode::DiskFull, format!("创建版本目录失败：{e}"))
                            })?;
                        }
                        fs::write(&path, &bytes).map_err(|e| {
                            ApiError::new(ErrorCode::DiskFull, format!("版本 JSON 写盘失败：{e}"))
                        })?;
                        return Ok(val);
                    }
                    Err(e) => {
                        last_err = Some(e);
                        break;
                    }
                }
            }
            return Err(last_err.unwrap_or_else(|| {
                ApiError::new(ErrorCode::DownloadFailed, "版本 JSON 获取失败")
            }));
        }
        // 清单里没有该版本：只接受本地已有的可用 JSON（离线已装版本重装）。
        if let Some(bytes) = local_bytes {
            if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
                return Ok(val);
            }
        }
        Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("版本 {version_id} 不在可装清单内"),
        ))
    }
}

/// 清理下载残留：`<dest>.part` 与 `<dest>.brpart*`。
pub(crate) fn cleanup_job_parts(dest: &Path) {
    let base = dest.as_os_str().to_string_lossy().to_string();
    let _ = fs::remove_file(format!("{base}.part"));
    if let Some(dir) = dest.parent() {
        if let Some(name) = dest.file_name().and_then(|n| n.to_str()) {
            if let Ok(entries) = fs::read_dir(dir) {
                for e in entries.flatten() {
                    if let Some(fname) = e.file_name().to_str() {
                        if fname.starts_with(name) && fname.contains(".brpart") {
                            let _ = fs::remove_file(e.path());
                        }
                    }
                }
            }
        }
    }
}

pub(crate) fn verify_job(job: &Job) -> Result<(), ApiError> {
    let name = job
        .dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("?")
        .to_string();
    if job.hashes.is_empty() {
        return Err(ApiError::new(
            ErrorCode::HashMismatch,
            "缺少可校验的哈希，拒绝放行",
        )
        .with_detail(format!("{name}：清单未提供可用哈希")));
    }
    for h in &job.hashes {
        let actual = hash_file(&job.dest, h.alg)
            .map_err(|e| ApiError::new(ErrorCode::DiskFull, format!("校验读盘失败：{e}")))?;
        if !actual.eq_ignore_ascii_case(h.hex.trim()) {
            return Err(ApiError::new(
                ErrorCode::HashMismatch,
                format!("文件哈希不符：{name}"),
            )
            .with_detail(format!(
                "{name}：期望 {}，实际 {}",
                h.hex.trim(),
                actual
            )));
        }
    }
    Ok(())
}

/// 合并继承链：child 覆盖 parent 同名顶层字段；libraries 并集按 name 去重（child 优先）；
/// arguments.game / arguments.jvm 父在前、子在后拼接；downloads 按键合并。
pub fn merge_version_json(child: &Value, parent: &Value) -> Value {
    let mut out = parent.clone();
    let Some(cobj) = child.as_object() else {
        return child.clone();
    };
    let Some(pobj) = out.as_object_mut() else {
        return child.clone();
    };
    for (k, v) in cobj {
        match k.as_str() {
            "libraries" => {
                let mut libs = pobj
                    .get("libraries")
                    .and_then(|l| l.as_array())
                    .cloned()
                    .unwrap_or_default();
                if let Some(child_libs) = v.as_array() {
                    for cl in child_libs {
                        let name = cl.get("name").and_then(|n| n.as_str()).unwrap_or("");
                        if let Some(pos) = libs.iter().position(|pl| {
                            pl.get("name").and_then(|n| n.as_str()).unwrap_or("") == name
                        }) {
                            libs[pos] = cl.clone();
                        } else {
                            libs.push(cl.clone());
                        }
                    }
                }
                pobj.insert("libraries".into(), Value::Array(libs));
            }
            "arguments" => {
                let mut merged = pobj.get("arguments").cloned().unwrap_or_else(|| json!({}));
                if let (Some(cargs), Some(pargs)) = (v.as_object(), merged.as_object_mut()) {
                    for (ak, av) in cargs {
                        if let Some(carr) = av.as_array() {
                            let mut arr = pargs
                                .get(ak)
                                .and_then(|x| x.as_array())
                                .cloned()
                                .unwrap_or_default();
                            arr.extend(carr.iter().cloned());
                            pargs.insert(ak.clone(), Value::Array(arr));
                        } else {
                            pargs.insert(ak.clone(), av.clone());
                        }
                    }
                }
                pobj.insert("arguments".into(), merged);
            }
            "downloads" => {
                let mut merged = pobj.get("downloads").cloned().unwrap_or_else(|| json!({}));
                if let (Some(cd), Some(pd)) = (v.as_object(), merged.as_object_mut()) {
                    for (dk, dv) in cd {
                        pd.insert(dk.clone(), dv.clone());
                    }
                }
                pobj.insert("downloads".into(), merged);
            }
            _ => {
                pobj.insert(k.clone(), v.clone());
            }
        }
    }
    if let Some(obj) = out.as_object_mut() {
        obj.remove("inheritsFrom");
    }
    out
}

pub(crate) fn current_os_key() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    }
}

pub(crate) fn rules_allow(rules: Option<&Value>) -> bool {
    let Some(rules) = rules.and_then(|r| r.as_array()) else {
        return true;
    };
    if rules.is_empty() {
        return true;
    }
    let os = current_os_key();
    let mut allowed = false;
    for rule in rules {
        let action = rule.get("action").and_then(|v| v.as_str()).unwrap_or("allow");
        let mut matches = true;
        if let Some(ros) = rule.get("os") {
            if let Some(name) = ros.get("name").and_then(|v| v.as_str()) {
                if name != os {
                    matches = false;
                }
            }
        }
        if let Some(features) = rule.get("features") {
            if features.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
                matches = false;
            }
        }
        if matches {
            allowed = action == "allow";
        }
    }
    allowed
}

pub(crate) fn maven_path_url(lib: &Value, name: &str) -> (String, String) {
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 {
        return (String::new(), String::new());
    }
    let (group, artifact, version) = (parts[0], parts[1], parts[2]);
    let classifier = parts.get(3).map(|c| format!("-{c}")).unwrap_or_default();
    let path = format!(
        "{}/{}/{}/{}-{}{}.jar",
        group.replace('.', "/"),
        artifact,
        version,
        artifact,
        version,
        classifier
    );
    let base = lib
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://libraries.minecraft.net/");
    let url = format!("{base}{path}");
    (path, url)
}

fn push_job(
    jobs: &mut Vec<Job>,
    seen: &mut HashSet<PathBuf>,
    url: &str,
    dest: PathBuf,
    sha1: &str,
    size: Option<u64>,
) {
    if url.is_empty() || !seen.insert(dest.clone()) {
        return;
    }
    let hashes = if sha1.trim().is_empty() {
        Vec::new()
    } else {
        vec![ExpectedHash {
            alg: HashAlg::Sha1,
            hex: sha1.trim().to_string(),
        }]
    };
    jobs.push(Job {
        url: url.to_string(),
        dest,
        hashes,
        size,
    });
}

/// 核心文件计划：client jar、libraries（artifact + natives 分类器）、assetIndex。
pub(crate) fn plan_core_jobs(
    root: &Path,
    version_id: &str,
    merged: &Value,
) -> Result<(Vec<Job>, Option<PathBuf>), ApiError> {
    let mut jobs: Vec<Job> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    if let Some(client) = merged.pointer("/downloads/client") {
        let url = client.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let sha1 = client.get("sha1").and_then(|v| v.as_str()).unwrap_or("");
        let size = client.get("size").and_then(|v| v.as_u64());
        if !url.is_empty() {
            let dest = root
                .join("versions")
                .join(version_id)
                .join(format!("{version_id}.jar"));
            push_job(&mut jobs, &mut seen, url, dest, sha1, size);
        }
    }

    let os = current_os_key();
    if let Some(libs) = merged.get("libraries").and_then(|v| v.as_array()) {
        for lib in libs {
            if !rules_allow(lib.get("rules")) {
                continue;
            }
            let name = lib.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(art) = lib.pointer("/downloads/artifact") {
                let url = art.get("url").and_then(|v| v.as_str()).unwrap_or("");
                let path = art.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let sha1 = art.get("sha1").and_then(|v| v.as_str()).unwrap_or("");
                let size = art.get("size").and_then(|v| v.as_u64());
                if !url.is_empty() && !path.is_empty() {
                    push_job(
                        &mut jobs,
                        &mut seen,
                        url,
                        root.join("libraries").join(path),
                        sha1,
                        size,
                    );
                }
            }
            if let Some(classifier) = lib.get("natives").and_then(|n| n.get(os)).and_then(|v| v.as_str()) {
                if let Some(cl) = lib.pointer(&format!("/downloads/classifiers/{classifier}")) {
                    let url = cl.get("url").and_then(|v| v.as_str()).unwrap_or("");
                    let path = cl.get("path").and_then(|v| v.as_str()).unwrap_or("");
                    let sha1 = cl.get("sha1").and_then(|v| v.as_str()).unwrap_or("");
                    let size = cl.get("size").and_then(|v| v.as_u64());
                    if !url.is_empty() && !path.is_empty() {
                        push_job(
                            &mut jobs,
                            &mut seen,
                            url,
                            root.join("libraries").join(path),
                            sha1,
                            size,
                        );
                    }
                }
            }
            if lib.get("downloads").is_none() && !name.is_empty() {
                let (path, url) = maven_path_url(lib, name);
                // Fabric/Quilt profile 的 libraries 把 sha1/size 放在顶层（无 downloads 对象）；
                // 旧版清单则用 checksums 数组。两种都认，缺哈希仍由下载引擎按规则 6 拒绝。
                let sha1 = lib
                    .get("sha1")
                    .and_then(|v| v.as_str())
                    .or_else(|| {
                        lib.get("checksums")
                            .and_then(|c| c.get(0))
                            .and_then(|v| v.as_str())
                    })
                    .unwrap_or("");
                let size = lib.get("size").and_then(|v| v.as_u64());
                if !url.is_empty() && !path.is_empty() {
                    push_job(
                        &mut jobs,
                        &mut seen,
                        &url,
                        root.join("libraries").join(&path),
                        sha1,
                        size,
                    );
                }
            }
        }
    }

    let mut asset_index = None;
    if let Some(ai) = merged.get("assetIndex") {
        let id = ai.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let url = ai.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let sha1 = ai.get("sha1").and_then(|v| v.as_str()).unwrap_or("");
        let size = ai.get("size").and_then(|v| v.as_u64());
        if !url.is_empty() && !id.is_empty() {
            let dest = root
                .join("assets")
                .join("indexes")
                .join(format!("{id}.json"));
            push_job(&mut jobs, &mut seen, url, dest.clone(), sha1, size);
            asset_index = Some(dest);
        }
    }
    Ok((jobs, asset_index))
}

/// 解析 assetIndex，生成 objects 下载计划（每个对象按 sha1 校验）。
pub(crate) fn plan_asset_objects(
    root: &Path,
    index_path: &Path,
    assets_base: &str,
) -> Result<Vec<Job>, ApiError> {
    let text = fs::read_to_string(index_path).map_err(|e| {
        ApiError::new(
            ErrorCode::DownloadFailed,
            format!("读取 assetIndex 失败：{e}"),
        )
    })?;
    let val: Value = serde_json::from_str(&text).map_err(|e| {
        ApiError::new(
            ErrorCode::DownloadFailed,
            format!("assetIndex 解析失败：{e}"),
        )
    })?;
    let mut jobs = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    if let Some(objs) = val.get("objects").and_then(|v| v.as_object()) {
        for obj in objs.values() {
            let hash = obj.get("hash").and_then(|v| v.as_str()).unwrap_or("");
            if hash.len() < 2 {
                continue;
            }
            let size = obj.get("size").and_then(|v| v.as_u64());
            let dest = root
                .join("assets")
                .join("objects")
                .join(&hash[..2])
                .join(hash);
            if !seen.insert(dest.clone()) {
                continue;
            }
            let url = format!("{}/{}/{}", assets_base, &hash[..2], hash);
            jobs.push(Job {
                url,
                dest,
                hashes: vec![ExpectedHash {
                    alg: HashAlg::Sha1,
                    hex: hash.to_string(),
                }],
                size,
            });
        }
    }
    Ok(jobs)
}

pub(crate) fn sha1_hex(bytes: &[u8]) -> String {
    let mut h = crate::downloader::Sha1Compat::new();
    h.update(bytes);
    h.hex()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorize::{DirAuthorizer, DirMode, DirPurpose};
    use crate::downloader::TEST_CONCURRENCY;
    use crate::instance::CreateParams;
    use crate::java::JavaService;
    use crate::task::{TaskEvent, TaskManager};
    use crate::testutil::TestDir;
    use serde_json::json;
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;
    type Hits = Arc<Mutex<Vec<String>>>;

    fn start_server() -> (String, Files, Hits) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let files: Files = Arc::new(Mutex::new(HashMap::new()));
        let hits: Hits = Arc::new(Mutex::new(Vec::new()));
        let files2 = files.clone();
        let hits2 = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                let files = files2.clone();
                let hits = hits2.clone();
                std::thread::spawn(move || serve_conn(stream, files, hits));
            }
        });
        (base, files, hits)
    }

    fn serve_conn(mut stream: TcpStream, files: Files, hits: Hits) {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            let Ok(n) = stream.read(&mut tmp) else { return };
            if n == 0 {
                return;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let text = String::from_utf8_lossy(&buf).to_string();
        let line = text.lines().next().unwrap_or("");
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
        let range = text.lines().find_map(|l| {
            let lower = l.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("range: bytes=") {
                let (a, b) = rest.split_once('-')?;
                let start = a.trim().parse::<u64>().ok()?;
                let end = if b.trim().is_empty() {
                    u64::MAX
                } else {
                    b.trim().parse::<u64>().ok()?
                };
                Some((start, end))
            } else {
                None
            }
        });
        hits.lock().unwrap().push(path.clone());
        let key = path.trim_start_matches('/').to_string();
        let body = files.lock().unwrap().get(&key).cloned();
        let Some(full) = body else {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        };
        let (status, slice, cr) = match range {
            Some((start, end)) => {
                if start as usize >= full.len() {
                    let _ = stream.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    return;
                }
                let end = end.min(full.len() as u64 - 1);
                (
                    206,
                    full[start as usize..=end as usize].to_vec(),
                    Some(format!("bytes {start}-{end}/{}", full.len())),
                )
            }
            None => (200, full.clone(), None),
        };
        let mut head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n", slice.len());
        if let Some(cr) = cr {
            head.push_str(&format!("Content-Range: {cr}\r\n"));
        }
        head.push_str("\r\n");
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&slice);
    }

    fn put(files: &Files, path: &str, data: &[u8]) {
        files.lock().unwrap().insert(path.trim_start_matches('/').to_string(), data.to_vec());
    }

    fn body(n: usize, seed: u8) -> Vec<u8> {
        (0..n)
            .map(|i| (i as u8).wrapping_mul(37).wrapping_add(seed))
            .collect()
    }

    /// 造一个最小版本（client jar + 1 个库 + assetIndex + 2 个 asset object），返回清单条目。
    fn build_version(files: &Files, base: &str, id: &str, kind: &str) -> Value {
        // client jar
        let client = body(3000, 1);
        put(files, "/files/client.jar", &client);
        // library
        let lib_bytes = body(1500, 2);
        put(files, "/libs/g/a/1.0/a-1.0.jar", &lib_bytes);
        // assets
        let a1 = body(400, 3);
        let a2 = body(500, 4);
        let h1 = sha1_hex(&a1);
        let h2 = sha1_hex(&a2);
        put(files, &format!("/assets/{}/{}", &h1[..2], h1), &a1);
        put(files, &format!("/assets/{}/{}", &h2[..2], h2), &a2);
        let index = serde_json::to_vec(&json!({
            "objects": {
                "a.txt": {"hash": h1, "size": a1.len()},
                "b.txt": {"hash": h2, "size": a2.len()},
            }
        }))
        .unwrap();
        let index_sha = sha1_hex(&index);
        put(files, "/indexes/mini.json", &index);

        let version_json = json!({
            "id": id,
            "type": kind,
            "mainClass": "net.minecraft.client.Main",
            "minecraftArguments": "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory}",
            "javaVersion": {"majorVersion": 21},
            "downloads": {
                "client": {
                    "url": format!("{base}/files/client.jar"),
                    "sha1": sha1_hex(&client),
                    "size": client.len(),
                }
            },
            "libraries": [{
                "name": "g:a:1.0",
                "downloads": {
                    "artifact": {
                        "path": "g/a/1.0/a-1.0.jar",
                        "url": format!("{base}/libs/g/a/1.0/a-1.0.jar"),
                        "sha1": sha1_hex(&lib_bytes),
                        "size": lib_bytes.len(),
                    }
                }
            }],
            "assetIndex": {
                "id": "mini",
                "url": format!("{base}/indexes/mini.json"),
                "sha1": index_sha,
                "size": index.len(),
            }
        });
        let vj = serde_json::to_vec(&version_json).unwrap();
        let vj_sha = sha1_hex(&vj);
        put(files, &format!("/versions/{id}.json"), &vj);
        json!({
            "id": id,
            "type": kind,
            "url": format!("{base}/versions/{id}.json"),
            "sha1": vj_sha,
            "releaseTime": "2020-01-01T00:00:00+00:00",
        })
    }

    fn publish_manifest(files: &Files, entries: Vec<Value>) {
        let manifest = serde_json::to_vec(&json!({ "versions": entries })).unwrap();
        put(files, "/manifest.json", &manifest);
    }

    struct Harness {
        _cfg: TestDir,
        _cache: TestDir,
        _data: TestDir,
        _log: TestDir,
        _root: TestDir,
        instances: Arc<InstanceManager>,
        installer: VersionInstaller,
        launcher: Launcher,
        tasks: TaskManager,
        rx: std::sync::mpsc::Receiver<TaskEvent>,
        instance_id: String,
    }

    fn harness(base: &str) -> Harness {
        let cfg = TestDir::new("inst-cfg");
        let cache = TestDir::new("inst-cache");
        let data = TestDir::new("inst-data");
        let log = TestDir::new("inst-log");
        let root = TestDir::new("inst-root");
        let logs = Arc::new(Logs::init(log.path().to_path_buf()).unwrap());
        let versions = Arc::new(VersionListService::new(
            cache.path().to_path_buf(),
            format!("{base}/manifest.json"),
        ));
        let engine = DownloadEngine::official_only(TEST_CONCURRENCY).allow_host("127.0.0.1");
        let installer = VersionInstaller::new(engine, versions, logs.clone())
            .with_assets_base(&format!("{base}/assets"));
        let java = Arc::new(
            JavaService::new(
                cfg.path().to_path_buf(),
                cache.path().to_path_buf(),
                data.path().to_path_buf(),
                "http://127.0.0.1:1".to_string(),
            )
            .unwrap(),
        );
        let launcher = Launcher::new(java, logs, installer.clone());
        let instances = Arc::new(InstanceManager::load(cfg.path().to_path_buf()).unwrap());
        let auth = DirAuthorizer::new();
        let picked = auth
            .pick(DirPurpose::GameRoot, DirMode::ReadWrite, root.path().to_path_buf())
            .unwrap();
        let instance_id = instances
            .create(
                &auth,
                &CreateParams {
                    instance_type: "client".into(),
                    name: "t".into(),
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
        Harness {
            _cfg: cfg,
            _cache: cache,
            _data: data,
            _log: log,
            _root: root,
            instances,
            installer,
            launcher,
            tasks,
            rx,
            instance_id,
        }
    }

    impl Harness {
        fn root(&self) -> PathBuf {
            self._root.path().to_path_buf()
        }

        fn start_install(&self, version_id: &str) -> Result<String, ApiError> {
            self.installer.install_version(
                &self.instances,
                &self.launcher,
                &self.tasks,
                &self.instance_id,
                &VersionInfo {
                    version_id: version_id.to_string(),
                    loader_type: "vanilla".to_string(),
                    loader_version: String::new(),
                },
            )
        }

        /// 等任务终态：Ok(result) | Err(ApiError)。
        fn wait_terminal(&self, task_id: &str) -> Result<Value, ApiError> {
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut saw_verify = false;
            loop {
                match self.rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(TaskEvent::Progress(p)) if p.task_id == task_id => {
                        if p.phase == Phase::Verify {
                            saw_verify = true;
                        }
                    }
                    Ok(TaskEvent::Done(d)) if d.task_id == task_id => {
                        assert!(saw_verify, "任务应走到 Verify 阶段（全部校验完成）");
                        return Ok(d.result);
                    }
                    Ok(TaskEvent::Error(e)) if e.task_id == task_id => {
                        return Err(ApiError::new(
                            match e.code.as_str() {
                                "HASH_MISMATCH" => ErrorCode::HashMismatch,
                                "NETWORK_TIMEOUT" => ErrorCode::NetworkTimeout,
                                "DOWNLOAD_FAILED" => ErrorCode::DownloadFailed,
                                "DISK_FULL" => ErrorCode::DiskFull,
                                "RATE_LIMITED" => ErrorCode::RateLimited,
                                "TASK_CANCELLED" => ErrorCode::TaskCancelled,
                                other => panic!("未预期的错误码：{other}"),
                            },
                            e.message,
                        ));
                    }
                    Ok(_) => {}
                    Err(_) if Instant::now() > deadline => panic!("等待任务终态超时"),
                    Err(_) => {}
                }
            }
        }

        fn install_ok(&self, version_id: &str) -> Value {
            let task_id = self.start_install(version_id).unwrap();
            self.wait_terminal(&task_id).unwrap()
        }
    }

    fn manifest_entry(files: &Files, base: &str, id: &str, kind: &str) -> Value {
        build_version(files, base, id, kind)
    }

    #[test]
    fn install_small_release_version_completes_full_verification() {
        let (base, files, _hits) = start_server();
        let e1 = manifest_entry(&files, &base, "1.0.0", "release");
        publish_manifest(&files, vec![e1]);
        let h = harness(&base);

        let result = h.install_ok("1.0.0");
        assert_eq!(result["instanceId"], h.instance_id);
        assert_eq!(result["versionId"], "1.0.0");

        let root = h.root();
        assert!(root.join("versions/1.0.0/1.0.0.json").is_file());
        assert!(root.join("versions/1.0.0/1.0.0.jar").is_file());
        assert!(root.join("libraries/g/a/1.0/a-1.0.jar").is_file());
        assert!(root.join("assets/indexes/mini.json").is_file());
        let index: Value =
            serde_json::from_slice(&fs::read(root.join("assets/indexes/mini.json")).unwrap())
                .unwrap();
        for obj in index["objects"].as_object().unwrap().values() {
            let hash = obj["hash"].as_str().unwrap();
            let p = root.join("assets/objects").join(&hash[..2]).join(hash);
            assert!(p.is_file(), "asset object 应已下载：{p:?}");
            assert_eq!(sha1_hex(&fs::read(&p).unwrap()), hash);
        }
        // 实例登记版本已更新
        assert_eq!(h.instances.find(&h.instance_id).unwrap().version_id, "1.0.0");
    }

    #[test]
    fn install_snapshot_version_completes() {
        let (base, files, _hits) = start_server();
        let e1 = manifest_entry(&files, &base, "1.0.0", "release");
        let e2 = manifest_entry(&files, &base, "1.0.0-snap", "snapshot");
        publish_manifest(&files, vec![e1, e2]);
        let h = harness(&base);
        let result = h.install_ok("1.0.0-snap");
        assert_eq!(result["versionId"], "1.0.0-snap");
        assert!(h.root().join("versions/1.0.0-snap/1.0.0-snap.jar").is_file());
    }

    #[test]
    fn reinstall_after_corrupting_file_redownloads_it() {
        let (base, files, hits) = start_server();
        let e1 = manifest_entry(&files, &base, "1.0.0", "release");
        publish_manifest(&files, vec![e1]);
        let h = harness(&base);
        h.install_ok("1.0.0");

        let lib_path = h.root().join("libraries/g/a/1.0/a-1.0.jar");
        let good = fs::read(&lib_path).unwrap();
        fs::write(&lib_path, b"corrupted-by-user").unwrap();
        let hits_before = hits.lock().unwrap().len();

        // 重装：识别哈希不符并重下修复（不是静默跳过）
        let result = h.install_ok("1.0.0");
        assert_eq!(result["versionId"], "1.0.0");
        assert_eq!(fs::read(&lib_path).unwrap(), good);
        let hits_after = hits.lock().unwrap().len();
        assert!(hits_after > hits_before, "应重新下载被改坏的文件");
    }

    #[test]
    fn offline_install_with_cached_manifest_fails_with_network_error_not_crash() {
        let (base, files, _hits) = start_server();
        let e1 = manifest_entry(&files, &base, "1.0.0", "release");
        publish_manifest(&files, vec![e1]);
        let h = harness(&base);

        // 先装一遍把清单写进缓存，再删掉库文件模拟“已缓存过的版本、断网重装”。
        h.install_ok("1.0.0");
        let lib_path = h.root().join("libraries/g/a/1.0/a-1.0.jar");
        fs::remove_file(&lib_path).unwrap();
        // 清掉缓存里的版本 JSON？保留本地版本 JSON；把库地址改成死端口（模拟断网）。
        let dead = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let a = l.local_addr().unwrap();
            drop(l);
            format!("http://{a}")
        };
        let vj_path = h.root().join("versions/1.0.0/1.0.0.json");
        let mut vj: Value = serde_json::from_slice(&fs::read(&vj_path).unwrap()).unwrap();
        vj["libraries"][0]["downloads"]["artifact"]["url"] =
            json!(format!("{dead}/libs/g/a/1.0/a-1.0.jar"));
        let vj_bytes = serde_json::to_vec(&vj).unwrap();
        fs::write(&vj_path, &vj_bytes).unwrap();
        // 让缓存清单里的 sha1 与改后的版本 JSON 一致，确保走本地 JSON 直接进入下载阶段
        {
            let mut f = files.lock().unwrap();
            let manifest: Value = serde_json::from_slice(f.get("manifest.json").unwrap()).unwrap();
            let mut manifest = manifest;
            manifest["versions"][0]["sha1"] = json!(sha1_hex(&vj_bytes));
            f.insert(
                "manifest.json".to_string(),
                serde_json::to_vec(&manifest).unwrap(),
            );
        }
        // 用新清单覆盖缓存（缓存 24h 内直接读缓存，不再联网）
        let cache_dir = h._cache.path();
        let cache_file = cache_dir.join("version_manifest.json");
        let manifest_bytes = files.lock().unwrap().get("manifest.json").cloned().unwrap();
        let cache_body = json!({
            "cachedAt": chrono::Utc::now().timestamp_millis(),
            "body": serde_json::from_slice::<Value>(&manifest_bytes).unwrap(),
        });
        fs::write(&cache_file, serde_json::to_vec(&cache_body).unwrap()).unwrap();

        let task_id = h.start_install("1.0.0").unwrap();
        let err = h.wait_terminal(&task_id).unwrap_err();
        assert_eq!(err.code, ErrorCode::NetworkTimeout, "应报网络错而不是崩：{}", err.message);
    }

    #[test]
    fn missing_version_in_manifest_is_invalid_argument() {
        let (base, files, _hits) = start_server();
        let e1 = manifest_entry(&files, &base, "1.0.0", "release");
        publish_manifest(&files, vec![e1]);
        let h = harness(&base);
        let err = h.start_install("9.9.9").unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn non_vanilla_loader_is_loader_unsupported() {
        let (base, files, _hits) = start_server();
        let e1 = manifest_entry(&files, &base, "1.0.0", "release");
        publish_manifest(&files, vec![e1]);
        let h = harness(&base);
        let err = h
            .installer
            .install_version(
                &h.instances,
                &h.launcher,
                &h.tasks,
                &h.instance_id,
                &VersionInfo {
                    version_id: "1.0.0".into(),
                    loader_type: "fabric".into(),
                    loader_version: "0.15.0".into(),
                },
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::LoaderUnsupported);
    }

    #[test]
    fn merge_version_json_unions_libraries_and_child_overrides() {
        let parent = json!({
            "id": "p",
            "mainClass": "parent.Main",
            "libraries": [
                {"name": "a:lib:1"},
                {"name": "b:lib:1", "downloads": {"artifact": {"path": "parent-b"}}}
            ],
            "arguments": {"game": ["--parent"], "jvm": ["-Xp"]},
            "downloads": {"client": {"sha1": "parent-client"}}
        });
        let child = json!({
            "id": "c",
            "inheritsFrom": "p",
            "mainClass": "child.Main",
            "libraries": [
                {"name": "b:lib:1", "downloads": {"artifact": {"path": "child-b"}}},
                {"name": "c:lib:1"}
            ],
            "arguments": {"game": ["--child"]},
            "downloads": {"client": {"sha1": "child-client"}}
        });
        let merged = merge_version_json(&child, &parent);
        assert_eq!(merged["mainClass"], "child.Main");
        assert!(merged.get("inheritsFrom").is_none());
        let names: Vec<&str> = merged["libraries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["a:lib:1", "b:lib:1", "c:lib:1"]);
        // 同名库子版本优先
        let b = merged["libraries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["name"] == "b:lib:1")
            .unwrap();
        assert_eq!(b["downloads"]["artifact"]["path"], "child-b");
        // arguments 父在前、子在后
        assert_eq!(
            merged["arguments"]["game"],
            json!(["--parent", "--child"])
        );
        assert_eq!(merged["arguments"]["jvm"], json!(["-Xp"]));
        // downloads 子覆盖
        assert_eq!(merged["downloads"]["client"]["sha1"], "child-client");
    }

    #[test]
    fn library_without_hash_is_hash_mismatch_and_aborts_task() {
        let (base, files, _hits) = start_server();
        let lib_bytes = body(700, 8);
        put(&files, "/libs/g/b/1.0/b-1.0.jar", &lib_bytes);
        let vj = json!({
            "id": "1.0.0",
            "type": "release",
            "mainClass": "m",
            "downloads": {},
            "libraries": [{
                "name": "g:b:1.0",
                "downloads": {"artifact": {
                    "path": "g/b/1.0/b-1.0.jar",
                    "url": format!("{base}/libs/g/b/1.0/b-1.0.jar"),
                    "size": lib_bytes.len()
                }}
            }]
        });
        let vj_bytes = serde_json::to_vec(&vj).unwrap();
        put(&files, "/versions/1.0.0.json", &vj_bytes);
        publish_manifest(
            &files,
            vec![json!({
                "id": "1.0.0", "type": "release",
                "url": format!("{base}/versions/1.0.0.json"),
                "sha1": sha1_hex(&vj_bytes),
                "releaseTime": "2020-01-01T00:00:00+00:00"
            })],
        );
        let h = harness(&base);
        let task_id = h.start_install("1.0.0").unwrap();
        let err = h.wait_terminal(&task_id).unwrap_err();
        assert_eq!(err.code, ErrorCode::HashMismatch);
    }

    #[test]
    fn wrong_library_content_aborts_with_hash_mismatch() {
        let (base, files, _hits) = start_server();
        let good = body(600, 9);
        let bad = body(600, 90);
        put(&files, "/libs/g/c/1.0/c-1.0.jar", &bad);
        let vj = json!({
            "id": "1.0.0",
            "type": "release",
            "mainClass": "m",
            "downloads": {},
            "libraries": [{
                "name": "g:c:1.0",
                "downloads": {"artifact": {
                    "path": "g/c/1.0/c-1.0.jar",
                    "url": format!("{base}/libs/g/c/1.0/c-1.0.jar"),
                    "sha1": sha1_hex(&good),
                    "size": good.len()
                }}
            }]
        });
        let vj_bytes = serde_json::to_vec(&vj).unwrap();
        put(&files, "/versions/1.0.0.json", &vj_bytes);
        publish_manifest(
            &files,
            vec![json!({
                "id": "1.0.0", "type": "release",
                "url": format!("{base}/versions/1.0.0.json"),
                "sha1": sha1_hex(&vj_bytes),
                "releaseTime": "2020-01-01T00:00:00+00:00"
            })],
        );
        let h = harness(&base);
        let task_id = h.start_install("1.0.0").unwrap();
        let err = h.wait_terminal(&task_id).unwrap_err();
        assert_eq!(err.code, ErrorCode::HashMismatch);
    }

    /// 真实网络验收：安装体积最小的 1.5.2（约 55MB），走到全部校验完成。
    /// 默认 ignore，验收时手动运行：cargo test -p blockrealm-core real_install_1_5_2 -- --ignored --nocapture
    #[test]
    #[ignore = "真实网络下载 1.5.2（约 55MB），仅验收时手动运行"]
    fn real_install_1_5_2_completes_full_verification() {
        use crate::versions::DEFAULT_MANIFEST_URL;
        let cfg = TestDir::new("real-cfg");
        let cache = TestDir::new("real-cache");
        let data = TestDir::new("real-data");
        let log = TestDir::new("real-log");
        let root = TestDir::new("real-root");
        let logs = Arc::new(Logs::init(log.path().to_path_buf()).unwrap());
        let versions = Arc::new(VersionListService::new(
            cache.path().to_path_buf(),
            DEFAULT_MANIFEST_URL.to_string(),
        ));
        let engine = DownloadEngine::official_only(TEST_CONCURRENCY);
        let installer = VersionInstaller::new(engine, versions, logs.clone());
        let java = Arc::new(
            JavaService::new(
                cfg.path().to_path_buf(),
                cache.path().to_path_buf(),
                data.path().to_path_buf(),
                "http://127.0.0.1:1".to_string(),
            )
            .unwrap(),
        );
        let launcher = Launcher::new(java, logs, installer.clone());
        let instances = Arc::new(InstanceManager::load(cfg.path().to_path_buf()).unwrap());
        let auth = DirAuthorizer::new();
        let picked = auth
            .pick(DirPurpose::GameRoot, DirMode::ReadWrite, root.path().to_path_buf())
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
        let task_id = installer
            .install_version(
                &instances,
                &launcher,
                &tasks,
                &instance_id,
                &VersionInfo {
                    version_id: "1.5.2".into(),
                    loader_type: "vanilla".into(),
                    loader_version: String::new(),
                },
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(1200);
        let result = loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(TaskEvent::Done(d)) if d.task_id == task_id => break d.result,
                Ok(TaskEvent::Error(e)) if e.task_id == task_id => {
                    panic!("真实安装 1.5.2 失败：{} {}", e.code, e.message)
                }
                Ok(_) => {}
                Err(_) if Instant::now() > deadline => panic!("真实安装 1.5.2 超时"),
                Err(_) => {}
            }
        };
        assert_eq!(result["versionId"], "1.5.2");
        let root_path = root.path();
        let vj: Value =
            serde_json::from_slice(&fs::read(root_path.join("versions/1.5.2/1.5.2.json")).unwrap())
                .unwrap();
        let jar = root_path.join("versions/1.5.2/1.5.2.jar");
        assert!(jar.is_file());
        assert_eq!(
            sha1_hex(&fs::read(&jar).unwrap()),
            vj["downloads"]["client"]["sha1"].as_str().unwrap()
        );
        let index_id = vj["assetIndex"]["id"].as_str().unwrap();
        let index: Value = serde_json::from_slice(
            &fs::read(
                root_path
                    .join("assets/indexes")
                    .join(format!("{index_id}.json")),
            )
            .unwrap(),
        )
        .unwrap();
        let objects = index["objects"].as_object().unwrap();
        assert!(!objects.is_empty());
        for obj in objects.values() {
            let hash = obj["hash"].as_str().unwrap();
            let p = root_path.join("assets/objects").join(&hash[..2]).join(hash);
            assert!(p.is_file(), "asset object 缺失：{p:?}");
            assert_eq!(sha1_hex(&fs::read(&p).unwrap()), hash);
        }
        println!(
            "1.5.2 安装完成：libraries={} assets={}",
            vj["libraries"].as_array().map(|a| a.len()).unwrap_or(0),
            objects.len()
        );
    }
}
