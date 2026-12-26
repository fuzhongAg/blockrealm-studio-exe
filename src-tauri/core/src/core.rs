//! 核心门面：应用目录（第三层应用私有目录，见 1.3.14）+ 日志 + 任务 + 实例 + 授权 + 版本清单 + Java + 下载引擎 + 安装 + 启动。
//!
//! 目录职责：
//! - config：实例登记、当前实例标记、Java 登记、缓存等应用配置；
//! - log：轮转日志（10MB/份，保留 10 份，见 1.3.12bis 第 3 条）；
//! - cache：版本清单、Java 清单等 24 小时缓存；
//! - data：应用自管资源（含 java/<runtimeId>/，见 2.12 Java 运行时行）。
//! 这些目录只允许内部代码访问，不接受外部传入路径。

use crate::account::AccountService;
use crate::authorize::DirAuthorizer;
use crate::downloader::{DownloadEngine, DEFAULT_CONCURRENCY};
use crate::install::VersionInstaller;
use crate::instance::InstanceManager;
use crate::java::{JavaService, DEFAULT_ADOPTIUM_URL};
use crate::launch::Launcher;
use crate::loaders::LoaderService;
use crate::logs::Logs;
use crate::task::TaskManager;
use crate::versions::{VersionListService, DEFAULT_MANIFEST_URL};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct AppDirs {
    pub config: PathBuf,
    pub log: PathBuf,
    pub cache: PathBuf,
    pub data: PathBuf,
}

/// 启动器核心：宿主层（Tauri 壳）持有 `Arc<Core>` 并以 `State` 注入各命令。
pub struct Core {
    pub dirs: AppDirs,
    pub tasks: TaskManager,
    pub logs: Arc<Logs>,
    pub authorizer: DirAuthorizer,
    pub account: Arc<AccountService>,
    pub instances: Arc<InstanceManager>,
    pub versions: Arc<VersionListService>,
    pub java: Arc<JavaService>,
    pub engine: DownloadEngine,
    pub installer: VersionInstaller,
    pub loaders: LoaderService,
    pub launcher: Launcher,
}

impl Core {
    pub fn init(dirs: AppDirs) -> std::io::Result<Self> {
        for d in [&dirs.config, &dirs.log, &dirs.cache, &dirs.data] {
            fs::create_dir_all(d)?;
        }
        let logs = Arc::new(Logs::init(dirs.log.clone())?);
        let account = Arc::new(AccountService::load(dirs.config.clone()));
        let instances = Arc::new(InstanceManager::load(dirs.config.clone())?);
        let versions = Arc::new(VersionListService::new(
            dirs.cache.clone(),
            DEFAULT_MANIFEST_URL.to_string(),
        ));
        let java = Arc::new(JavaService::new(
            dirs.config.clone(),
            dirs.cache.clone(),
            dirs.data.clone(),
            DEFAULT_ADOPTIUM_URL.to_string(),
        )?);
        // 下载引擎：并发 8、官方源兜底（镜像候选列表后续里程碑配置化）。
        let engine = DownloadEngine::official_only(DEFAULT_CONCURRENCY);
        let installer = VersionInstaller::new(engine.clone(), versions.clone(), logs.clone());
        let loaders = LoaderService::new(
            engine.clone(),
            installer.clone(),
            versions.clone(),
            logs.clone(),
        );
        let launcher = Launcher::new(java.clone(), logs.clone(), installer.clone());
        Ok(Self {
            dirs,
            tasks: TaskManager::new(),
            logs,
            authorizer: DirAuthorizer::new(),
            account,
            instances,
            versions,
            java,
            engine,
            installer,
            loaders,
            launcher,
        })
    }

    /// 自管 Java 目录：<data>/java/<runtimeId>/（install_java 落点，见 1.3.1 install_java (b)）。
    pub fn java_dir(&self) -> PathBuf {
        self.dirs.data.join("java")
    }
}
