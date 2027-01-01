//! 方界 · MC Studio 启动器逻辑核心。
//!
//! 本 crate 只做逻辑核心，不依赖 Tauri / GUI：
//! - 所有接口契约（入参名、出参名、错误码）以《启动器技术预习报告》v11 第 1 章为准；
//! - 错误码只使用 1.3.13 错误码表内的值；
//! - 长任务一律走 task 底座（taskId + task:progress / task:done / task:error / task:cancelled）。

pub mod account;
pub mod archive;
pub mod authorize;
pub mod core;
pub mod downloader;
pub mod error;
pub mod install;
pub mod instance;
pub mod java;
pub mod launch;
pub mod loaders;
pub mod logs;
pub mod modpack;
pub mod resource;
pub mod task;
pub mod versions;

pub use error::{ApiError, ApiFailure, ErrorCode, ErrorBody};
pub use logs::{LogType, Logs, RotatingFile, LOG_KEEP_FILES, LOG_MAX_BYTES};
pub use task::{Phase, TaskCancelReason, TaskCtl, TaskEvent, TaskId, TaskManager};

/// 仅测试可用的工具：自清理临时目录（Drop 时删除，满足“测试临时目录用完清掉”）。
#[cfg(test)]
pub mod testutil {
    use std::fs;
    use std::path::{Path, PathBuf};

    pub struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        pub fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "br-core-test-{}-{}-{}",
                name,
                std::process::id(),
                uuid::Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&path).expect("创建测试临时目录失败");
            Self { path }
        }

        pub fn path(&self) -> PathBuf {
            self.path.clone()
        }
    }

    impl AsRef<Path> for TestDir {
        fn as_ref(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
