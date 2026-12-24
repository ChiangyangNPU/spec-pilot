//! 一次授权对应一对起止事件。跨进程项目锁覆盖整个外部任务，重开只记录中断。
use crate::{audit::Event, collaboration::Assignment, project::ProjectStore, StoreError};
use serde::Deserialize;
use specpilot_core::audit::{Action, Actor};
use specpilot_core::flow::{Flow, Life};

/// 由当前运行页面发起的一次外部操作。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    /// 绑定所见运行及阶段。
    pub expected: i64,
    /// 重试不得复用已派发请求。
    pub command: String,
}

impl ProjectStore {
    /// 在项目独占锁内派发任务。回调只能返回可审计的摘要，不允许返回项目正文。
    ///
    /// # Errors
    /// 版本冲突、重复请求、未激活、回调失败和记账失败均不报告完成。
    pub fn operation(
        &mut self,
        ticket: Ticket,
        label: &str,
        execute: impl FnOnce(&mut Flow) -> Result<String, String>,
    ) -> Result<String, String> {
        self.operation_with_store(ticket, label, |flow, _| execute(flow))
    }

    /// 使用已授权的实际任务确定回复来源。模型只返回文本，不能指定主体或审批动作。
    ///
    /// # Errors
    /// 请求过期、任务失败或无法结算时返回错误，已经登记的任务不得重发。
    pub fn agent_operation(
        &mut self,
        ticket: Ticket,
        label: &str,
        job: &Assignment,
        execute: impl FnOnce(&mut Flow) -> Result<String, String>,
    ) -> Result<String, String> {
        let actor = Actor::Agent {
            provider: job.provider,
            role: job.role,
            reviewing: job.reviewing(),
        };
        self.dispatch(ticket, label, actor, |flow, _| execute(flow))
    }

    /// 为需要持久化断点的操作提供同一持锁连接，禁止后台线程另开项目。
    ///
    /// # Errors
    /// 开始或结束版本冲突、回调失败和记账失败都会返回错误。
    pub fn operation_with_store(
        &mut self,
        ticket: Ticket,
        label: &str,
        execute: impl FnOnce(&mut Flow, &Self) -> Result<String, String>,
    ) -> Result<String, String> {
        self.dispatch(ticket, label, Actor::Runtime, execute)
    }

    /// 在同一把项目锁内记录授权与执行结果。自动推进后仍按原阶段记账。
    ///
    /// # Errors
    /// 授权记录失败时不执行任务，执行失败时结算原快照并返回错误。
    fn dispatch(
        &mut self,
        ticket: Ticket,
        label: &str,
        actor: Actor,
        execute: impl FnOnce(&mut Flow, &Self) -> Result<String, String>,
    ) -> Result<String, String> {
        let expected = ticket.expected;
        let key = self
            .pending(&ticket.command, expected, &("operation", label))
            .map_err(|_| "运行已变化，请刷新。")?
            .ok_or("此任务已派发，不能重放。")?;
        let mut flow = self
            .head()
            .map_err(|_| "无法读取运行。")?
            .1
            .filter(|f| f.status == Life::Active && f.pending.is_empty())
            .ok_or("需要活动运行。")?;
        flow.pending = label.into();
        self.record(
            &ticket.command,
            expected,
            &key,
            &flow,
            &format!("{label} · 开始"),
            self.audit.local(&flow, Action::Dispatch),
        )
        .map_err(|_| "任务未能登记。")?;
        let stage = flow.stage;
        let mut candidate = flow.clone();
        let result = execute(&mut candidate, self);
        if result.is_ok() {
            flow = candidate;
        }
        let summary = match &result {
            Ok(msg) => msg.as_str(),
            Err(message) => message.as_str(),
        };
        self.settle(
            expected + 1,
            flow,
            summary,
            Event {
                stage,
                actor,
                action: Action::Settlement,
                archive: None,
            },
        )
        .map_err(|_| "任务结算失败，请核对实际状态。")?;
        result
    }

    /// 结束事件使用外部命令无法构造的保留编号。
    ///
    /// # Errors
    /// 同一开始事件只允许结算一次。
    fn settle(
        &mut self,
        version: i64,
        mut flow: Flow,
        summary: &str,
        event: Event,
    ) -> Result<(), StoreError> {
        let label = std::mem::take(&mut flow.pending);
        self.record(
            &format!("end:{version}"),
            version,
            "internal",
            &flow,
            &format!("{label} · {summary}"),
            event,
        )
    }

    /// 已重新取得文件锁才能判定上一个宿主已退出。
    ///
    /// # Errors
    /// 无法核验历史或写入中断时拒绝打开。
    pub(crate) fn recover_operation(&mut self) -> Result<(), StoreError> {
        let (version, current) = self.head()?;
        if let Some(flow) = current.filter(|f| !f.pending.is_empty()) {
            let event = Event {
                stage: flow.stage,
                actor: Actor::Runtime,
                action: Action::Interrupted,
                archive: None,
            };
            self.settle(version, flow, "上次运行中断，未重放任务", event)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::Request;
    use specpilot_core::{flow::Control, Strategy};
    /// 模拟开始后崩溃。下次打开仅追加中断记录，重复请求不再触发回调。
    #[test]
    fn recover_pending() {
        let dir = tempfile::tempdir().unwrap();
        let open = || ProjectStore::open(dir.path(), dir.path()).unwrap();
        let mut store = open();
        let mut flow = store
            .workflow(
                Some(Request {
                    expected: 0,
                    command: "start".into(),
                    control: Control::Create(Strategy::Automatic),
                }),
                None,
            )
            .unwrap()
            .current
            .unwrap();
        flow.pending = "Agent".into();
        store
            .record(
                "a",
                1,
                "a",
                &flow,
                "开始",
                store.audit.local(&flow, Action::Dispatch),
            )
            .unwrap();
        drop(store);
        let mut store = open();
        assert_eq!(store.head().unwrap().0, 3);
        let history = store.workflow(None, None).unwrap();
        let audit = history.events[0].audit.as_ref().unwrap();
        assert_eq!(audit.actor, Actor::Runtime);
        assert_eq!(audit.action, Action::Interrupted);
        let ticket = || Ticket {
            command: "b".into(),
            expected: 3,
        };
        store
            .operation(ticket(), "Agent", |_| Ok("取消".into()))
            .unwrap();
        assert!(store.operation(ticket(), "Agent", |_| panic!()).is_err());
        assert_eq!(store.head().unwrap().0, 5);
    }
}
