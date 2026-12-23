//! 单节点自检的桌面命令。强引用只归当前任务，弱引用用于互斥和按编号取消。
//! 不向 WebView 暴露程序、参数、目录或环境变量。

use specpilot_executor::{execute_probe, Execution};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Arc, Mutex, Weak,
};
use tauri::{ipc::Channel, State};

/// 每个桌面进程共用一份准入状态，阻塞等待期间不会持锁。
#[derive(Default)]
pub(crate) struct ProbeState {
    /// 下一个可用编号，仅在当前进程中有效。
    next_id: AtomicU32,
    /// 不延长任务生命周期，异常退出也允许后续重试。
    active: Mutex<Weak<Run>>,
}

/// 仅表示当前进程中的一次自检，不授予其他程序执行权限。
struct Run {
    /// 取消命令必须匹配当前运行的编号。
    id: u32,
    /// 仅执行库可以据此停止子进程，用户点击不等于停止完成。
    cancelled: AtomicBool,
}

impl ProbeState {
    /// 为本次执行取得独占资格，任务结束后自动释放。
    ///
    /// # Errors
    ///
    /// 已有任务或并发状态损坏时拒绝新请求。
    fn begin(&self) -> Result<Arc<Run>, String> {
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
    fn cancel(&self, id: u32) -> Result<bool, String> {
        let active = self.active.lock().map_err(|_| "无法确认自检状态。")?;
        let Some(run) = active.upgrade().filter(|run| run.id == id) else {
            return Ok(false);
        };
        run.cancelled.store(true, Ordering::Release);
        Ok(true)
    }
}

/// 先向窗口发送可取消编号，再在阻塞线程池等待观测值。
///
/// # Errors
///
/// 并发冲突、编号发送失败或后台任务中断时返回提示。正常的非零退出保留在观测值中。
#[tauri::command]
pub(crate) async fn run_probe(
    state: State<'_, ProbeState>,
    on_started: Channel<u32>,
) -> Result<Execution, String> {
    let run = state.begin()?;
    on_started
        .send(run.id)
        .map_err(|_| "无法通知窗口，自检未启动。")?;
    tauri::async_runtime::spawn_blocking(move || execute_probe(&run.cancelled))
        .await
        .map_err(|_| "自检意外中断，未能确认结果。".into())
}

/// 提交本次取消意图，返回值只表示编号是否仍然有效。
///
/// # Errors
///
/// 状态不可用时仍以原始执行请求的结果为准。
#[tauri::command]
pub(crate) fn cancel_probe(state: State<'_, ProbeState>, id: u32) -> Result<bool, String> {
    state.cancel(id)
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
