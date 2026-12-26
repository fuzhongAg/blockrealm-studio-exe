//! 长任务底座（1.3.12 / 1.3.12bis 第 2 条 / 附录 B）。
//!
//! 契约：
//! - 所有耗时超过 1 秒的操作必须返回 taskId，只通过
//!   task:progress / task:done / task:error / task:cancelled 推进，禁止同步阻塞等待；
//! - task:progress 下发 done/total 绝对计数（字节或条目数，同任务单位一致），
//!   进度比例由前端按 done/total 自算，事件里不下发 0~1 比例字段；
//! - task:cancelled 的 reason 为枚举（user_cancelled | session_closed | app_exit）；
//! - 取消是用户主动行为，不算失败，不产生 task:error；
//! - 任务已处于终态时二次 cancel 幂等返回 ok、不重复发事件。

use crate::error::{ApiError, ErrorCode};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;
use uuid::Uuid;

pub type TaskId = String;

/// task:progress 的 phase 枚举（1.3.12）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Download,
    Verify,
    Extract,
    Copy,
    Install,
    Backup,
    Restore,
    Upload,
    AiGenerate,
    AiAnalyze,
    Unknown,
}

/// task:cancelled 的 reason 枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskCancelReason {
    UserCancelled,
    SessionClosed,
    AppExit,
}

impl TaskCancelReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskCancelReason::UserCancelled => "user_cancelled",
            TaskCancelReason::SessionClosed => "session_closed",
            TaskCancelReason::AppExit => "app_exit",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskProgressPayload {
    pub task_id: TaskId,
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    pub speed: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDonePayload {
    pub task_id: TaskId,
    pub result: serde_json::Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskErrorPayload {
    pub task_id: TaskId,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCancelledPayload {
    pub task_id: TaskId,
    pub reason: String,
}

/// 对外事件（附录 B 四个 task 事件）。
#[derive(Debug, Clone)]
pub enum TaskEvent {
    Progress(TaskProgressPayload),
    Done(TaskDonePayload),
    Error(TaskErrorPayload),
    Cancelled(TaskCancelledPayload),
}

impl TaskEvent {
    /// Tauri 事件名（附录 B 原样）。
    pub fn name(&self) -> &'static str {
        match self {
            TaskEvent::Progress(_) => "task:progress",
            TaskEvent::Done(_) => "task:done",
            TaskEvent::Error(_) => "task:error",
            TaskEvent::Cancelled(_) => "task:cancelled",
        }
    }
}

struct TaskState {
    id: TaskId,
    pausable: bool,
    paused: AtomicBool,
    cancelled: AtomicBool,
    terminal: AtomicBool,
    /// task/cancel 的 cleanCache 参数：true 清除临时文件且不可续传；false 保留分片。
    clean_cache: AtomicBool,
}

struct TaskManagerInner {
    tasks: Mutex<HashMap<TaskId, Arc<TaskState>>>,
    emitter: RwLock<Option<Arc<dyn Fn(&TaskEvent) + Send + Sync>>>,
}

impl Default for TaskManagerInner {
    fn default() -> Self {
        Self {
            tasks: Mutex::new(HashMap::new()),
            emitter: RwLock::new(None),
        }
    }
}

/// 长任务管理器。克隆廉价（内部 Arc），可交给工作线程使用。
#[derive(Clone, Default)]
pub struct TaskManager {
    inner: Arc<TaskManagerInner>,
}

impl TaskManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置事件出口（由宿主层转发为 Tauri 事件）。
    pub fn set_emitter<F: Fn(&TaskEvent) + Send + Sync + 'static>(&self, f: F) {
        if let Ok(mut guard) = self.inner.emitter.write() {
            *guard = Some(Arc::new(f));
        }
    }

    fn emit(&self, event: TaskEvent) {
        if let Ok(guard) = self.inner.emitter.read() {
            if let Some(emitter) = guard.as_ref() {
                emitter(&event);
            }
        }
    }

    /// taskId 格式校验：UUID（36 位）。格式错按 INVALID_ARGUMENT（1.3 参数校验统一口径①）。
    pub fn validate_task_id(s: &str) -> bool {
        s.len() == 36 && Uuid::parse_str(s).is_ok()
    }

    /// 启动一个长任务并返回 taskId。任务体返回 Ok 时发 task:done（result 为其值），
    /// 返回 Err 时发 task:error（code 取 1.3.13 表内码）；被取消的任务不发 task:error。
    pub fn spawn<F>(&self, pausable: bool, body: F) -> TaskId
    where
        F: FnOnce(TaskCtl) -> Result<serde_json::Value, ApiError> + Send + 'static,
    {
        let id = Uuid::new_v4().to_string();
        let state = Arc::new(TaskState {
            id: id.clone(),
            pausable,
            paused: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            terminal: AtomicBool::new(false),
            clean_cache: AtomicBool::new(true),
        });
        self.inner.tasks.lock().unwrap().insert(id.clone(), state.clone());

        let mgr = self.clone();
        let st = state.clone();
        let tid = id.clone();
        thread::Builder::new()
            .name(format!("task-{}", &tid[..8.min(tid.len())]))
            .spawn(move || {
                let ctl = TaskCtl {
                    mgr: mgr.clone(),
                    state: st.clone(),
                    silent: false,
                };
                match body(ctl) {
                    Ok(result) => {
                        if !st.cancelled.load(Ordering::SeqCst) {
                            mgr.emit(TaskEvent::Done(TaskDonePayload {
                                task_id: tid.clone(),
                                result,
                            }));
                        }
                    }
                    Err(e) => {
                        // 取消不算失败：取消路径已发 task:cancelled，这里静默收尾。
                        if !st.cancelled.load(Ordering::SeqCst) {
                            mgr.emit(TaskEvent::Error(TaskErrorPayload {
                                task_id: tid.clone(),
                                code: e.code.as_str().to_string(),
                                message: e.message,
                            }));
                        }
                    }
                }
                st.terminal.store(true, Ordering::SeqCst);
            })
            .expect("任务线程创建失败");
        id
    }

    fn lookup(&self, task_id: &str) -> Result<Arc<TaskState>, ApiError> {
        if !Self::validate_task_id(task_id) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "taskId 格式非法",
            ));
        }
        self.inner
            .tasks
            .lock()
            .unwrap()
            .get(task_id)
            .cloned()
            .ok_or_else(|| ApiError::new(ErrorCode::InvalidArgument, "taskId 不存在或不属于本机"))
    }

    /// task/pause：保留已下载分片，可续传。
    pub fn pause(&self, task_id: &str) -> Result<(), ApiError> {
        let st = self.lookup(task_id)?;
        if st.cancelled.load(Ordering::SeqCst) {
            // 已进入 task:cancelled 终态：不把已取消任务重新挂起
            return Err(ApiError::new(ErrorCode::TaskCancelled, "任务已取消"));
        }
        if st.terminal.load(Ordering::SeqCst) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "任务已处于终态，无法暂停",
            ));
        }
        if !st.pausable {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "该任务 pausable=false，不支持暂停",
            ));
        }
        st.paused.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// task/cancel(taskId, cleanCache = true)。
    /// 已处于终态时二次 cancel 幂等返回 ok、不重复发事件。
    pub fn cancel(&self, task_id: &str, clean_cache: bool) -> Result<(), ApiError> {
        let st = self.lookup(task_id)?;
        if st.terminal.load(Ordering::SeqCst) {
            return Ok(());
        }
        st.clean_cache.store(clean_cache, Ordering::SeqCst);
        st.cancelled.store(true, Ordering::SeqCst);
        st.terminal.store(true, Ordering::SeqCst);
        st.paused.store(false, Ordering::SeqCst); // 唤醒可能正阻塞在暂停点的工作线程
        self.emit(TaskEvent::Cancelled(TaskCancelledPayload {
            task_id: task_id.to_string(),
            reason: TaskCancelReason::UserCancelled.as_str().to_string(),
        }));
        Ok(())
    }

    /// 应用退出时收尾：把仍在运行的任务全部标记取消（session_closed / app_exit）。
    pub fn cancel_all(&self, reason: TaskCancelReason) {
        let tasks: Vec<Arc<TaskState>> = {
            self.inner
                .tasks
                .lock()
                .unwrap()
                .values()
                .cloned()
                .collect()
        };
        for st in tasks {
            if st.terminal.load(Ordering::SeqCst) {
                continue;
            }
            st.cancelled.store(true, Ordering::SeqCst);
            st.terminal.store(true, Ordering::SeqCst);
            st.paused.store(false, Ordering::SeqCst);
            self.emit(TaskEvent::Cancelled(TaskCancelledPayload {
                task_id: st.id.clone(),
                reason: reason.as_str().to_string(),
            }));
        }
    }

    /// 运行中任务数（诊断用）。
    pub fn running_count(&self) -> usize {
        self.inner
            .tasks
            .lock()
            .unwrap()
            .values()
            .filter(|s| !s.terminal.load(Ordering::SeqCst))
            .count()
    }
}

/// 交给任务体的控制句柄：取消检查、暂停检查、进度上报。
pub struct TaskCtl {
    mgr: TaskManager,
    state: Arc<TaskState>,
    /// 静默副本：仍响应取消/暂停，但不再下发 task:progress（批量子下载用，避免进度口径打架）。
    silent: bool,
}

impl TaskCtl {
    /// 脱离任务管理器的同步控制句柄（不产生任务事件、永不取消；launch_game 自动补齐等同步阶段用）。
    pub fn detached() -> TaskCtl {
        let state = Arc::new(TaskState {
            id: Uuid::new_v4().to_string(),
            pausable: true,
            paused: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            terminal: AtomicBool::new(false),
            clean_cache: AtomicBool::new(true),
        });
        TaskCtl {
            mgr: TaskManager::new(),
            state,
            silent: true,
        }
    }

    /// 仅测试用：脱离任务管理器构造控制句柄（progress 走空发射器）。
    #[cfg(test)]
    pub fn test_ctl() -> TaskCtl {
        let mut ctl = Self::detached();
        ctl.silent = false;
        ctl
    }

    /// 同一任务的静默副本：checkpoint 行为一致，progress 不下发。
    pub fn quiet(&self) -> TaskCtl {
        TaskCtl {
            mgr: self.mgr.clone(),
            state: self.state.clone(),
            silent: true,
        }
    }

    pub fn task_id(&self) -> &TaskId {
        &self.state.id
    }

    /// task/cancel 的 cleanCache 取值（true=清除临时文件且不可续传）。
    pub fn clean_cache(&self) -> bool {
        self.state.clean_cache.load(Ordering::SeqCst)
    }

    pub fn is_cancelled(&self) -> bool {
        self.state.cancelled.load(Ordering::SeqCst)
    }

    /// 检查取消与暂停：
    /// - 已取消 → 返回 Err(TASK_CANCELLED)（任务体应尽快退出并自行清理）；
    /// - 已暂停 → 阻塞至恢复或取消。
    /// 下载/解压/安装等可暂停任务的循环体内都应周期性调用。
    pub fn checkpoint(&self) -> Result<(), ApiError> {
        loop {
            if self.state.cancelled.load(Ordering::SeqCst) {
                return Err(ApiError::new(ErrorCode::TaskCancelled, "任务已取消"));
            }
            if !self.state.paused.load(Ordering::SeqCst) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// 上报进度（done/total 绝对计数，speed 字节/秒）。
    pub fn progress(&self, phase: Phase, done: u64, total: u64, speed: u64) {
        if self.silent {
            return;
        }
        self.mgr.emit(TaskEvent::Progress(TaskProgressPayload {
            task_id: self.state.id.clone(),
            phase,
            done,
            total,
            speed,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn manager_with_channel() -> (TaskManager, mpsc::Receiver<TaskEvent>) {
        let mgr = TaskManager::new();
        let (tx, rx) = mpsc::channel();
        mgr.set_emitter(move |evt| {
            let _ = tx.send(evt.clone());
        });
        (mgr, rx)
    }

    fn recv_until<F: Fn(&TaskEvent) -> bool>(rx: &mpsc::Receiver<TaskEvent>, pred: F) -> TaskEvent {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(evt) if pred(&evt) => return evt,
                Ok(_) => continue,
                Err(_) if Instant::now() > deadline => panic!("等待任务事件超时"),
                Err(_) => continue,
            }
        }
    }

    #[test]
    fn spawn_reports_progress_and_done_with_result() {
        let (mgr, rx) = manager_with_channel();
        let id = mgr.spawn(true, |ctl| {
            ctl.progress(Phase::Download, 50, 100, 1024);
            ctl.checkpoint()?;
            Ok(serde_json::json!({ "javaId": "j-1" }))
        });
        let p = recv_until(&rx, |e| matches!(e, TaskEvent::Progress(_)));
        match p {
            TaskEvent::Progress(p) => {
                assert_eq!(p.task_id, id);
                assert_eq!(p.done, 50);
                assert_eq!(p.total, 100);
                assert_eq!(p.speed, 1024);
                assert_eq!(p.phase, Phase::Download);
            }
            _ => unreachable!(),
        }
        let d = recv_until(&rx, |e| matches!(e, TaskEvent::Done(_)));
        match d {
            TaskEvent::Done(d) => {
                assert_eq!(d.task_id, id);
                assert_eq!(d.result["javaId"], "j-1");
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn spawn_error_emits_task_error_with_table_code() {
        let (mgr, rx) = manager_with_channel();
        let id = mgr.spawn(true, |_| {
            Err(ApiError::new(ErrorCode::HashMismatch, "文件哈希不符"))
        });
        let e = recv_until(&rx, |e| matches!(e, TaskEvent::Error(_)));
        match e {
            TaskEvent::Error(e) => {
                assert_eq!(e.task_id, id);
                assert_eq!(e.code, "HASH_MISMATCH");
                assert!(e.message.contains("哈希"));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn cancel_emits_cancelled_and_worker_stops_without_error() {
        let (mgr, rx) = manager_with_channel();
        let id = mgr.spawn(true, |ctl| {
            loop {
                ctl.checkpoint()?;
                thread::sleep(Duration::from_millis(10));
            }
        });
        thread::sleep(Duration::from_millis(100));
        mgr.cancel(&id, true).unwrap();
        let c = recv_until(&rx, |e| matches!(e, TaskEvent::Cancelled(_)));
        match c {
            TaskEvent::Cancelled(c) => {
                assert_eq!(c.task_id, id);
                assert_eq!(c.reason, "user_cancelled");
            }
            _ => unreachable!(),
        }
        // 取消不算失败：此后不应再有该任务的 task:error / task:done
        thread::sleep(Duration::from_millis(300));
        while let Ok(evt) = rx.try_recv() {
            match evt {
                TaskEvent::Error(e) if e.task_id == id => panic!("取消任务不应发 task:error"),
                TaskEvent::Done(d) if d.task_id == id => panic!("取消任务不应发 task:done"),
                _ => {}
            }
        }
    }

    #[test]
    fn second_cancel_is_idempotent_without_duplicate_event() {
        let (mgr, rx) = manager_with_channel();
        let id = mgr.spawn(true, |ctl| {
            loop {
                ctl.checkpoint()?;
                thread::sleep(Duration::from_millis(10));
            }
        });
        thread::sleep(Duration::from_millis(100));
        mgr.cancel(&id, true).unwrap();
        recv_until(&rx, |e| matches!(e, TaskEvent::Cancelled(_)));
        // 二次 cancel：幂等 ok，不重复发事件
        mgr.cancel(&id, false).unwrap();
        thread::sleep(Duration::from_millis(200));
        let extra = rx.try_iter().filter(|e| matches!(e, TaskEvent::Cancelled(c) if c.task_id == id)).count();
        assert_eq!(extra, 0, "二次 cancel 不应重复发 task:cancelled");
    }

    #[test]
    fn pause_blocks_worker_until_resume() {
        let (mgr, rx) = manager_with_channel();
        let started = Arc::new(AtomicBool::new(false));
        let s2 = started.clone();
        let id = mgr.spawn(true, move |ctl| {
            s2.store(true, Ordering::SeqCst);
            loop {
                // 暂停期间 checkpoint 阻塞；取消时返回 Err(TASK_CANCELLED) 退出。
                ctl.checkpoint()?;
                thread::sleep(Duration::from_millis(10));
            }
        });
        // 等任务真正进入循环再暂停
        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "任务未启动");
            thread::sleep(Duration::from_millis(10));
        }
        mgr.pause(&id).unwrap();
        thread::sleep(Duration::from_millis(200));
        // 暂停中：任务仍处运行态，没有终态事件
        assert_eq!(mgr.running_count(), 1);
        assert!(rx
            .try_iter()
            .all(|e| !matches!(e, TaskEvent::Done(_) | TaskEvent::Cancelled(_))));
        // 取消会唤醒暂停中的任务
        mgr.cancel(&id, true).unwrap();
        recv_until(&rx, |e| matches!(e, TaskEvent::Cancelled(_)));
        assert_eq!(mgr.running_count(), 0);
    }

    #[test]
    fn pause_non_pausable_returns_invalid_argument() {
        let (mgr, _rx) = manager_with_channel();
        let id = mgr.spawn(false, |_| Ok(serde_json::json!({})));
        let err = mgr.pause(&id).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert!(err.message.contains("pausable=false"));
    }

    #[test]
    fn pause_cancelled_task_returns_task_cancelled() {
        let (mgr, rx) = manager_with_channel();
        let id = mgr.spawn(true, |ctl| {
            loop {
                ctl.checkpoint()?;
                thread::sleep(Duration::from_millis(10));
            }
        });
        thread::sleep(Duration::from_millis(100));
        mgr.cancel(&id, true).unwrap();
        recv_until(&rx, |e| matches!(e, TaskEvent::Cancelled(_)));
        let err = mgr.pause(&id).unwrap_err();
        assert_eq!(err.code, ErrorCode::TaskCancelled);
    }

    #[test]
    fn unknown_or_malformed_task_id_is_invalid_argument() {
        let (mgr, _rx) = manager_with_channel();
        assert_eq!(mgr.cancel("not-a-uuid", true).unwrap_err().code, ErrorCode::InvalidArgument);
        let missing = Uuid::new_v4().to_string();
        assert_eq!(mgr.cancel(&missing, true).unwrap_err().code, ErrorCode::InvalidArgument);
        assert_eq!(mgr.pause("").unwrap_err().code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn cancel_all_uses_given_reason() {
        let (mgr, rx) = manager_with_channel();
        let id = mgr.spawn(true, |ctl| {
            loop {
                ctl.checkpoint()?;
                thread::sleep(Duration::from_millis(10));
            }
        });
        thread::sleep(Duration::from_millis(100));
        mgr.cancel_all(TaskCancelReason::AppExit);
        let c = recv_until(&rx, |e| matches!(e, TaskEvent::Cancelled(_)));
        match c {
            TaskEvent::Cancelled(c) => {
                assert_eq!(c.task_id, id);
                assert_eq!(c.reason, "app_exit");
            }
            _ => unreachable!(),
        }
        assert_eq!(mgr.running_count(), 0);
    }
}
