//! 用有界会合验证真实线程重叠。测试不启动模型，也不依赖某一线程先获得 CPU。
use super::*;
use specpilot_core::recipe::{Library, Recipe};
use std::{
    sync::{atomic::AtomicUsize, Mutex},
    time::Instant,
};

/// 首批两项并发，第三项必须等两者都交接完才可授权。
fn graph() -> Route {
    let recipe:Recipe=serde_json::from_str(r#"{"version":1,"parallel":2,"steps":[
        {"kind":{"Agent":1},"needs":[],"when":"Passed","agent":{"provider":"Claude","role":"Analyst","material":"Task","task":"问题一"}},
        {"kind":{"Agent":2},"needs":[],"when":"Passed","agent":{"provider":"Gemini","role":"Tester","material":"Task","task":"问题二"}},
        {"kind":{"Agent":3},"needs":[{"Agent":1},{"Agent":2}],"when":"Passed","agent":{"provider":"Codex","role":"General","material":"Upstream","task":"汇总"}},
        {"kind":"Execute","needs":[{"Agent":3}],"when":"Passed"}
    ]}"#).unwrap();
    recipe.expand(&Library::new(), |_| true).unwrap()
}

/// 本批次由测试驱动的外部条件。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scenario {
    /// 两项都可交接。
    Success,
    /// 第二份授权被拒绝。
    Refused,
    /// 第一项失败，第二项仍须结束。
    Failure,
    /// 两项进入运行后用户撤销。
    Cancel,
    /// 某一路输出失去监督。
    Disconnect,
}

/// 每条会话可单独观测自己的取消位，调度器仍须等待整批退出。
struct Host<'a> {
    /// 测试注入的情形。
    mode: Scenario,
    /// 与实际窗口操作相同的根取消位。
    parent: &'a AtomicBool,
    /// 首批进入执行器的数量。
    started: AtomicUsize,
    /// 释放执行器的数量。
    ended: AtomicUsize,
    /// 用于验证终态和汇合时序。
    states: Mutex<BTreeMap<String, NodeState>>,
    /// 授权拒绝不应产生伪造的运行时间。
    details: Mutex<Vec<(String, Option<Duration>, String)>>,
}

impl NodeHost for Host<'_> {
    type Permit = String;
    /// 保存各节点最后一次调度通知。
    fn state(&self, id: &str, state: NodeState) -> bool {
        self.states.lock().unwrap().insert(id.into(), state);
        true
    }

    /// 保存每条诊断，便于核对真实线程结果与窗口事件的一致性。
    fn detail(&self, id: &str, elapsed: Option<Duration>, summary: &str) -> bool {
        self.details
            .lock()
            .unwrap()
            .push((id.into(), elapsed, summary.into()));
        true
    }
    /// 第二个授权未完成时不应有任务运行。汇总授权时两项必须已经结束。
    ///
    /// # Errors
    /// 指定拒绝场景返回模拟授权错误。
    fn authorize(&self, call: &Invocation) -> Result<String, String> {
        if call.id == "Agent(3)" {
            assert_eq!(self.ended.load(Ordering::Acquire), 2);
            assert!(call.prompt.contains("第一份建议") && call.prompt.contains("第二份建议"));
        } else {
            assert_eq!(self.started.load(Ordering::Acquire), 0);
        }
        if self.mode == Scenario::Refused && call.id == "Agent(2)" {
            return Err("拒绝授权".into());
        }
        Ok(call.prompt.clone())
    }

    /// 首批都进入后才可退出，串行实现会在有界等待后失败。
    ///
    /// # Errors
    /// 超时、取消或指定失败场景返回原因。
    fn run(&self, permit: String, call: Invocation, stop: &AtomicBool) -> Result<String, String> {
        assert_eq!(permit, call.prompt);
        if call.id == "Agent(3)" {
            return Ok("已汇总".into());
        }
        assert!(!std::ptr::eq(stop, self.parent));
        let first = call.id == "Agent(1)";
        self.started.fetch_add(1, Ordering::AcqRel);
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.started.load(Ordering::Acquire) != 2 {
            if Instant::now() >= deadline {
                return Err("两项未能重叠执行。".into());
            }
            thread::sleep(Duration::from_millis(1));
        }
        if matches!(self.mode, Scenario::Cancel | Scenario::Disconnect) {
            if first {
                let flag = if self.mode == Scenario::Cancel {
                    self.parent
                } else {
                    stop
                };
                flag.store(true, Ordering::Release)
            }
            while !stop.load(Ordering::Acquire) {
                if Instant::now() >= deadline {
                    return Err("取消未传播。".into());
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
        self.ended.fetch_add(1, Ordering::AcqRel);
        if first && self.mode == Scenario::Failure {
            return Err("模拟失败".into());
        }
        Ok(if first {
            "第一份建议"
        } else {
            "第二份建议"
        }
        .into())
    }
}

/// 对所有汇合路径检查终态、未启动任务、退出数量和审计脱敏。
#[test]
fn authorizations_join_and_cancel() {
    use NodeState::*;
    use Scenario::*;
    for mode in [Success, Refused, Failure, Cancel, Disconnect] {
        let cancel = AtomicBool::new(false);
        let host = Host {
            mode,
            parent: &cancel,
            started: AtomicUsize::new(0),
            ended: AtomicUsize::new(0),
            states: Mutex::default(),
            details: Mutex::default(),
        };
        let mut audit = String::new();
        let dir = tempfile::tempdir().unwrap();
        let mut db = crate::project::ProjectStore::open(dir.path(), dir.path()).unwrap();
        db.workflow(
            Some(crate::workflow::Request {
                command: "new".into(),
                expected: 0,
                control: specpilot_core::flow::Control::Create(specpilot_core::Strategy::Automatic),
            }),
            None,
        )
        .unwrap();
        let mut journal = Journal::begin(&db, 1, 1, &graph()).unwrap();
        let result = dispatch(
            &graph(),
            &Documents::default(),
            &cancel,
            &host,
            (&mut audit, &mut journal),
            None,
            (
                std::path::Path::new("."),
                &specpilot_workspace::Source::Single(String::new()),
            ),
        );
        assert_eq!(result.is_ok(), mode == Success, "{mode:?} {result:?}");
        assert_eq!(
            host.ended.load(Ordering::Acquire),
            if mode == Refused { 0 } else { 2 }
        );
        let states = host.states.lock().unwrap();
        let expected = match mode {
            Success => [Succeeded, Succeeded, Succeeded],
            Refused => [Blocked, Failed, Blocked],
            Failure => [Failed, Succeeded, Blocked],
            Cancel | Disconnect => [Cancelled, Cancelled, Blocked],
        };
        assert_eq!(
            [states["Agent(1)"], states["Agent(2)"], states["Agent(3)"]],
            expected
        );
        let details = host.details.lock().unwrap();
        assert_eq!(
            details.iter().filter(|d| d.1.is_some()).count(),
            if mode == Refused {
                0
            } else if mode == Success {
                3
            } else {
                2
            }
        );
        if mode == Failure {
            assert!(details
                .iter()
                .any(|d| d.0 == "Agent(1)" && d.2 == "模拟失败"));
        }
        assert!(!audit.contains("建议"));
    }
}
