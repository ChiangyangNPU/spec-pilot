//! 单节点自检的桌面命令。强引用只归当前任务，弱引用用于互斥和按编号取消。
//! 不向 WebView 暴露程序、参数、目录或环境变量。

use serde::Serialize;
use specpilot_executor::{execute_probe, Execution};
use specpilot_storage::{ProbeStore, Record, StoreError};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Arc, Mutex, Weak,
};
use tauri::{ipc::Channel, AppHandle, Manager, State};

/// 本轮观测和独立的持久化状态。落盘失败也应展示已经取得的系统结果。
#[derive(Serialize)]
pub(crate) struct ProbeResult {
    /// 延续已有的退出状态、耗时和诊断输出字段。
    #[serde(flatten)]
    execution: Execution,
    /// 只有终态和结束事件已一并提交才为真。
    saved: bool,
}

/// 将存储错误映射为可操作的提示，不向页面披露文件路径或底层 SQL。
fn storage_message(error: StoreError) -> String {
    match error {
        StoreError::Recovery => "请核对未完成的变更集。",
        StoreError::Busy => "其他窗口正在使用自检记录，请稍后重试。",
        StoreError::Unsupported => "自检记录格式不兼容，请保留原文件并核对应用版本。",
        StoreError::Unavailable => "无法访问自检记录，请检查本机存储和应用目录权限。",
    }
    .into()
}

/// 在后台线程从本地应用目录打开专用运行库，与用户偏好文件分开。
///
/// # Errors
///
/// 目录解析、版本验证、锁定或恢复失败时拒绝使用该库。
fn open_store(app: &AppHandle) -> Result<ProbeStore, String> {
    let directory = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "无法定位应用数据目录。")?;
    ProbeStore::open(&directory).map_err(storage_message)
}

/// 仅在用户查询时返回最近五次自检记录，持锁恢复未结算尝试。
///
/// # Errors
///
/// 历史暂不可用时提示稍后重试，不能将错误伪装成空记录。
#[tauri::command]
pub(crate) async fn probe_history(app: AppHandle) -> Result<Vec<Record>, String> {
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        open_store(&app)?.recent().map_err(storage_message)
    })
    .await
    .map_err(|_| "读取自检记录的任务未完成。".to_string())?;
    if let Err(error) = &outcome {
        crate::log_warn!("probe history query failed: {error}");
    }
    outcome
}

/// 每个桌面进程共用一份准入状态，阻塞等待期间不会持锁。
#[derive(Default)]
pub(crate) struct ProbeState {
    /// 下一个可用编号，仅在当前进程中有效。
    next_id: AtomicU32,
    /// 不延长任务生命周期，异常退出也允许后续重试。
    active: Mutex<Weak<Run>>,
}

/// 仅表示当前进程中的一次自检，不授予其他程序执行权限。
pub(crate) struct Run {
    /// 取消命令必须匹配当前运行的编号。
    pub(crate) id: u32,
    /// 仅执行库可以据此停止子进程，用户点击不等于停止完成。
    pub(crate) cancelled: AtomicBool,
}

impl ProbeState {
    /// 为本次执行取得独占资格，任务结束后自动释放。
    ///
    /// # Errors
    ///
    /// 已有任务或并发状态损坏时拒绝新请求。
    pub(crate) fn begin(&self) -> Result<Arc<Run>, String> {
        let mut active = self.active.lock().map_err(|_| "请重启应用后重试。")?;
        if active.upgrade().is_some() {
            return Err("已有自检正在运行，请稍后重试。".into());
        }
        let run = Arc::new(Run {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            cancelled: AtomicBool::new(false),
        });
        *active = Arc::downgrade(&run);
        Ok(run)
    }

    /// 仅撤销仍在运行的同一请求。过期编号返回 false，允许用户等待实际结束结果。
    ///
    /// # Errors
    ///
    /// 锁损坏时无法可靠取消，不向界面承诺已终止。
    pub(crate) fn cancel(&self, id: u32) -> Result<bool, String> {
        let active = self.active.lock().map_err(|_| "无法确认自检状态。")?;
        let Some(run) = active.upgrade().filter(|run| run.id == id) else {
            return Ok(false);
        };
        run.cancelled.store(true, Ordering::Release);
        Ok(true)
    }
}

/// 先向窗口发送可取消编号，再在阻塞线程池登记尝试、执行并保存观测值。
///
/// # Errors
///
/// 并发冲突、无法登记、编号发送失败或后台任务中断时返回提示。正常的非零退出保留在观测值中。
#[tauri::command]
pub(crate) async fn run_probe(
    app: AppHandle,
    state: State<'_, ProbeState>,
    on_started: Channel<u32>,
) -> Result<ProbeResult, String> {
    let run = state.begin()?;
    let run_id = run.id;
    on_started
        .send(run.id)
        .map_err(|_| "无法通知窗口，自检未启动。")?;
    crate::log_info!("probe run started: run={run_id}");
    // 登记失败就不执行，避免产生无法追踪的新尝试。执行结束后即使写盘失败也保留观测。
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let attempt = open_store(&app)?.start().map_err(|error| {
            let message = storage_message(error);
            crate::log_warn!("probe attempt register failed: run={run_id}, error={message}");
            message
        })?;
        let execution = execute_probe(&run.cancelled);
        let elapsed_ms = started.elapsed().as_millis();
        // 落库失败不影响把系统观测返回界面，但必须在日志中留下可排查痕迹。
        let saved = match attempt.finish(&execution) {
            Ok(()) => true,
            Err(error) => {
                crate::log_warn!(
                    "probe result persist failed: run={run_id}, elapsed_ms={elapsed_ms}, error={}",
                    storage_message(error)
                );
                false
            }
        };
        crate::log_info!(
            "probe run finished: run={run_id}, saved={saved}, elapsed_ms={elapsed_ms}"
        );
        Ok(ProbeResult { execution, saved })
    })
    .await
    .map_err(|error| {
        crate::log_error!("probe background task aborted: run={run_id}, error={error}");
        "自检意外中断，未能确认结果。".to_string()
    })?;
    if let Err(error) = &outcome {
        crate::log_warn!("probe run failed: run={run_id}, error={error}");
    }
    outcome
}

/// 提交本次取消意图，返回值只表示编号是否仍然有效。
///
/// # Errors
///
/// 状态不可用时仍以原始执行请求的结果为准。
#[tauri::command]
pub(crate) fn cancel_probe(state: State<'_, ProbeState>, id: u32) -> Result<bool, String> {
    let result = state.cancel(id);
    match &result {
        Ok(matched) => {
            crate::log_info!("probe cancel requested: id={id}, active_run_matched={matched}")
        }
        Err(error) => crate::log_warn!("probe cancel failed: id={id}, error={error}"),
    }
    result
}

#[cfg(test)]
mod tests {
    //! 不启动窗口，验证跨请求隔离。
    use super::*;

    /// 前一轮结束前不得重入，旧取消请求不能影响重试。
    #[test]
    fn cancellation_only_affects_current_run() {
        let state = ProbeState::default();
        let first = state.begin().unwrap();
        let id = first.id;
        assert!(state.begin().is_err());
        assert!(state.cancel(id).unwrap());
        assert!(first.cancelled.load(Ordering::Acquire));
        drop(first);
        assert!(!state.cancel(id).unwrap());
        let second = state.begin().unwrap();
        assert!(!state.cancel(id).unwrap());
        assert!(!second.cancelled.load(Ordering::Acquire));
    }
}
