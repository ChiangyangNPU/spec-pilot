//! 本次调试的暂停与继续协议。控制命令不取得项目锁，不负责生成授权或执行证据。
use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc, Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};

/// 页面只能指定待停路径，执行顺序和输入来自冻结图。
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DebugPlan {
    /// 本次实际计划上由用户勾选的路径，空集合仍在首步暂停。
    pub(crate) points: BTreeSet<String>,
}

impl DebugPlan {
    /// 就绪检查由标准执行链负责，这里只验证路径确实在本次计划内。
    ///
    /// # Errors
    /// 草稿、旧模板或未命中路径均不能当作可执行断点。
    pub(crate) fn validate(&self, route: &specpilot_core::recipe::Route) -> Result<(), String> {
        if self
            .points
            .iter()
            .any(|id| id != "Execute" && !route.batches.iter().any(|b| b.nodes.contains(id)))
        {
            return Err("断点已不在当前执行计划中，请刷新。".into());
        }
        Ok(())
    }
}

/// 统一按 Unicode 字符截取，明确提示超限，真实下游仍使用完整原文。
pub(crate) fn preview(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(8192).collect();
    if chars.next().is_some() {
        out.push_str("\n…仅显示前 8192 个字符")
    }
    out
}

/// 单个可消费的暂停号与回复通道。发送后立即从控制器移除。
struct Waiting {
    /// 当前尝试内单调递增。
    pause: u32,
    /// 真表示完成一个节点后再停，假表示运行到指定断点。
    reply: mpsc::Sender<bool>,
}

/// 只有执行线程和当前命令短暂持有强引用，退出后旧窗口不再有控制权。
pub(crate) struct Controller {
    /// 本进程流水线尝试编号。
    run: u32,
    /// 冻结且经过宿主验证的断点。
    pub(crate) plan: DebugPlan,
    /// 下个节点是否暂停。
    step: AtomicBool,
    /// 防止重复点击越过下一暂停点。
    next: AtomicU32,
    /// 等待时只持有接收端，确保取消和控制命令不会死锁。
    waiting: Mutex<Option<Waiting>>,
}

impl Controller {
    /// 逐步或命中断点时先登记再通知，最多等待十分钟。未命中时也记录输入。
    ///
    /// # Errors
    /// 取消、通道失效、并发等待或超时均阻止当前节点开始。
    pub(crate) fn before(
        &self,
        id: &str,
        cancel: &AtomicBool,
        notify: impl FnOnce(Option<u32>) -> bool,
    ) -> Result<(), String> {
        if cancel.load(Ordering::Acquire) {
            return Err("调试已取消。".into());
        }
        if !self.step.load(Ordering::Acquire) && !self.plan.points.contains(id) {
            return notify(None)
                .then_some(())
                .ok_or_else(|| "调试窗口已关闭。".into());
        }
        let pause = self.next.fetch_add(1, Ordering::Relaxed);
        let (reply, rx) = mpsc::channel();
        {
            let mut slot = self.waiting.lock().map_err(|_| "调试状态异常。")?;
            if slot.is_some() {
                return Err("已有未结束的调试暂停。".into());
            }
            *slot = Some(Waiting { pause, reply });
        }
        let started = Instant::now();
        let sent = notify(Some(pause));
        let outcome = loop {
            if !sent {
                break Err("调试窗口已关闭。".into());
            }
            if cancel.load(Ordering::Acquire) {
                break Err("调试已取消。".into());
            }
            if started.elapsed() >= Duration::from_secs(600) {
                break Err("暂停超过十分钟，调试已停止。".into());
            }
            match rx.recv_timeout(Duration::from_millis(80)) {
                Ok(step) => {
                    self.step.store(step, Ordering::Release);
                    break Ok(());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break Err("调试控制已中断。".into()),
            }
        };
        self.waiting.lock().map_err(|_| "调试状态异常。")?.take();
        outcome
    }

    /// 只消费匹配的暂停号，旧操作和重复点击返回假，不能预先投递后续授权。
    fn resume(&self, run: u32, pause: u32, step: bool) -> bool {
        if self.run != run {
            return false;
        }
        let Ok(mut slot) = self.waiting.lock() else {
            return false;
        };
        slot.take_if(|w| w.pause == pause)
            .is_some_and(|w| w.reply.send(step).is_ok())
    }
}

/// 桌面进程只记录当前调试器的弱引用，生命周期受流水线准入控制。
#[derive(Default)]
pub(crate) struct DebugState(Mutex<Weak<Controller>>);
impl DebugState {
    /// 在取得唯一运行资格后创建控制器，默认在首个未复用节点前暂停。
    ///
    /// # Errors
    /// 控制锁损坏时不允许调试。
    pub(crate) fn start(&self, run: u32, plan: DebugPlan) -> Result<Arc<Controller>, String> {
        let controller = Arc::new(Controller {
            run,
            plan,
            step: AtomicBool::new(true),
            next: AtomicU32::new(1),
            waiting: Mutex::default(),
        });
        *self.0.lock().map_err(|_| "无法初始化调试器。")? = Arc::downgrade(&controller);
        Ok(controller)
    }
}

/// 解开当前调度等待。控制器过期、状态损坏或票据复用都返回假。
#[tauri::command]
pub(crate) fn debug_resume(
    state: tauri::State<'_, DebugState>,
    run: u32,
    pause: u32,
    step: bool,
) -> bool {
    state
        .0
        .lock()
        .ok()
        .and_then(|weak| weak.upgrade())
        .is_some_and(|controller| controller.resume(run, pause, step))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证首步、单步、跳转至断点、过期与重复控制及取消，运行编号零同样有效。
    #[test]
    fn controls_are_scoped() {
        let state = DebugState::default();
        let plan = DebugPlan {
            points: BTreeSet::from(["Execute".into()]),
        };
        let controller = state.start(0, plan).unwrap();
        let cancel = AtomicBool::new(false);
        for (id, expected, step) in [
            ("A", Some(1), true),
            ("B", Some(2), false),
            ("C", None, false),
            ("Execute", Some(3), true),
        ] {
            // 模拟在窗口收到通知后回传控制，检验登记时序和一次性约束。
            controller
                .before(id, &cancel, |pause| {
                    assert_eq!(pause, expected);
                    if let Some(n) = pause {
                        assert!(!controller.resume(1, n, step));
                        assert!(!controller.resume(0, n - 1, step));
                        assert!(controller.resume(0, n, step));
                        assert!(!controller.resume(0, n, step));
                    }
                    true
                })
                .unwrap();
        }
        assert!(controller.before("D", &cancel, |_| false).is_err());
        assert!(controller
            .before("E", &cancel, |_| {
                cancel.store(true, Ordering::Release);
                true
            })
            .is_err());
        assert!(!controller.resume(0, 5, true));
        drop(controller);
        assert!(state.0.lock().unwrap().upgrade().is_none());
        assert!(preview(&"文".repeat(8193)).contains("仅显示"));
    }
}
