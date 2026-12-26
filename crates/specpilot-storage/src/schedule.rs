//! 串行调度一个有界作者任务。每次派发独立结算，未完成的文本不能参与后续交接。
use crate::{collaboration::Assignment, operation::Ticket, project::ProjectStore};
use serde::Serialize;
use specpilot_core::flow::Life;
use std::sync::atomic::{AtomicBool, Ordering};

/// 仅返回已完成的候选和仍适用于它的评审。中止不丢失本次先前的完整结果。
#[derive(Serialize, Default)]
pub struct Schedule {
    /// 已结算成功的轮次，最多三轮。
    pub completed: usize,
    /// 最近一次作者完整回复。
    pub candidate: Option<String>,
    /// 尚未用于修订的评审意见。
    pub feedback: Option<String>,
    /// 中止原因，不含模型原文。
    pub stopped: Option<String>,
}

/// 每个边界都核对同一取消位，特别是原生授权框关闭之后。
///
/// # Errors
/// 用户或输出通道已取消时拒绝进入下一步。
pub(crate) fn running(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("调度已取消。".into())
    } else {
        Ok(())
    }
}

impl ProjectStore {
    /// 锁内调度起草、评审、修订。授权回调取得实际提示，执行回调只返回已完成的回复。
    ///
    /// # Errors
    /// 初始任务、事件版本或运行无效时拒绝。中途停止原因随已完成结果一并返回。
    pub fn schedule(
        &mut self,
        ticket: Ticket,
        mut job: Assignment,
        cancel: &AtomicBool,
        mut authorize: impl FnMut(&str, &str) -> Result<(), String>,
        mut execute: impl FnMut(usize, String) -> Result<String, String>,
    ) -> Result<Schedule, String> {
        let (mut version, flow) = self.head().map_err(|_| "无法读取运行。")?;
        let mut flow = flow
            .filter(|f| f.status == Life::Active && f.pending.is_empty())
            .ok_or("需要活动运行。")?;
        if version != ticket.expected
            || job.candidate.is_some()
            || job.feedback.is_some()
            || ticket.command.len() > 76
            || ticket.command.is_empty()
        {
            return Err("请从当前活动运行的新任务开始调度。".into());
        }
        self.resolve_knowledge(&mut job)?;
        let mut result = Schedule::default();
        for step in 1..=3 {
            let label = format!("连续任务 {step}/3 · {}", job.label());
            let token = Ticket {
                command: format!("{}-{step}", ticket.command),
                expected: version,
            };
            // 原生授权框展示的提示词必须原样送入执行器。中途失败统一收敛至同一返回点。
            let dispatch = || -> Result<String, String> {
                running(cancel)?;
                job.validate(&flow)?;
                let prompt = job.prompt()?;
                authorize(&label, &prompt)?;
                running(cancel)?;
                let mut reply = None;
                self.agent_operation(token, &label, &job, |current| {
                    running(cancel)?;
                    job.validate(current)?;
                    let text = execute(step, prompt)?;
                    running(cancel)?;
                    job.settle(current, &text)?;
                    reply = Some(text);
                    Ok("会话已完成".into())
                })?;
                let (next, current) = self.head().map_err(|_| "无法核对结算版本。")?;
                version = next;
                flow = current.ok_or("缺少结算状态。")?;
                reply.ok_or("缺少完整回复。".into())
            };
            match dispatch() {
                Ok(text) => {
                    if step == 2 {
                        job.feedback = Some(text)
                    } else {
                        job.candidate = Some(text);
                        job.feedback = None
                    }
                    result.completed = step;
                }
                Err(message) => {
                    result.stopped = Some(message);
                    break;
                }
            }
        }
        result.candidate = job.candidate;
        result.feedback = job.feedback;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{collaboration::Role, workflow::Request};
    use specpilot_core::limits::PROMPT_LIMIT;
    use specpilot_core::{flow::Control, Strategy};

    /// 每一步都需要独立授权，拒绝或取消后保留上轮交接，不再发送下一条提示。
    #[test]
    fn bounded_dispatch() {
        for stop in 0..=4 {
            let dir = tempfile::tempdir().unwrap();
            let mut store = ProjectStore::open(dir.path(), dir.path()).unwrap();
            store
                .workflow(
                    Some(Request {
                        command: "start".into(),
                        expected: 0,
                        control: Control::Create(Strategy::Automatic),
                    }),
                    None,
                )
                .unwrap();
            let job = || Assignment {
                provider: Default::default(),
                role: Role::Developer,
                task: "核对输入".into(),
                candidate: None,
                feedback: None,
                references: vec![],
                knowledge: vec![],
            };
            let ticket = || Ticket {
                expected: 1,
                command: "run".into(),
            };
            let cancel = AtomicBool::new(false);
            let mut calls = 0;
            let mut prompts = Vec::new();
            let result = store
                .schedule(
                    ticket(),
                    job(),
                    &cancel,
                    |_, prompt| {
                        prompts.push(prompt.to_owned());
                        if prompts.len() == stop {
                            return Err("拒绝".into());
                        }
                        if stop == 4 && prompts.len() == 2 {
                            cancel.store(true, Ordering::Release)
                        }
                        Ok(())
                    },
                    |step, prompt| {
                        calls += 1;
                        assert_eq!(step, calls);
                        if step > 1 {
                            assert!(prompt.contains("原稿"))
                        }
                        if step == 3 {
                            assert!(prompt.contains("意见"))
                        }
                        Ok(["原稿", "意见", "修订"][step - 1].into())
                    },
                )
                .unwrap();
            assert_eq!(calls, [3, 0, 1, 2, 1][stop]);
            assert_eq!(result.completed, calls);
            let history = store.workflow(None, None).unwrap();
            for (index, entry) in history.events.iter().rev().skip(2).step_by(2).enumerate() {
                let audit = entry.audit.as_ref().unwrap();
                assert_eq!(
                    audit.actor,
                    specpilot_core::audit::Actor::Agent {
                        provider: job().provider,
                        role: Role::Developer,
                        reviewing: index == 1
                    }
                );
                assert_eq!(audit.action, specpilot_core::audit::Action::Settlement);
                assert!(!serde_json::to_string(audit).unwrap().contains("原稿"));
            }
            assert_eq!(result.stopped.is_some(), stop != 0);
            assert_eq!(result.feedback.is_some(), calls == 2);
            assert_eq!(store.head().unwrap().0, 1 + calls as i64 * 2);
            if calls > 0 {
                assert!(store
                    .schedule(ticket(), job(), &cancel, |_, _| panic!(), |_, _| panic!())
                    .is_err())
            }
        }
    }

    /// 超长的第一轮回复可以人工核对，但不能被静默截断后继续发送。
    #[test]
    fn oversized_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::open(dir.path(), dir.path()).unwrap();
        store
            .workflow(
                Some(Request {
                    command: "start".into(),
                    expected: 0,
                    control: Control::Create(Strategy::Automatic),
                }),
                None,
            )
            .unwrap();
        let job = Assignment {
            provider: Default::default(),
            role: Role::Tester,
            task: "计划".into(),
            candidate: None,
            feedback: None,
            references: vec![],
            knowledge: vec![],
        };
        let result = store
            .schedule(
                Ticket {
                    command: "task".into(),
                    expected: 1,
                },
                job,
                &AtomicBool::new(false),
                |_, _| Ok(()),
                |_, _| Ok("长".repeat(PROMPT_LIMIT / 3 + 1)),
            )
            .unwrap();
        assert_eq!(result.completed, 1);
        assert!(result
            .stopped
            .as_deref()
            .is_some_and(|m| m.contains("超过 1 MiB")));
        assert!(result.candidate.is_some(), "超长候选仍交还人工核对");
    }

    /// 一万汉字的候选和评审意见可以走完起草、评审、修订三轮，提示随轮次带上已有材料。
    #[test]
    fn long_texts_complete_three_rounds() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::open(dir.path(), dir.path()).unwrap();
        store
            .workflow(
                Some(Request {
                    command: "start".into(),
                    expected: 0,
                    control: Control::Create(Strategy::Automatic),
                }),
                None,
            )
            .unwrap();
        let job = Assignment {
            provider: Default::default(),
            role: Role::Analyst,
            task: "起草需求".into(),
            candidate: None,
            feedback: None,
            references: vec![],
            knowledge: vec![],
        };
        let sizes = std::cell::RefCell::new(Vec::new());
        let result = store
            .schedule(
                Ticket {
                    command: "long".into(),
                    expected: 1,
                },
                job,
                &AtomicBool::new(false),
                |_, prompt| {
                    sizes.borrow_mut().push(prompt.len());
                    Ok(())
                },
                |step, _| Ok(["需", "评", "稿"][step - 1].repeat(10_000)),
            )
            .unwrap();
        assert_eq!(result.completed, 3, "三轮都应完成：{:?}", result.stopped);
        assert_eq!(
            result.candidate.as_deref(),
            Some("稿".repeat(10_000).as_str())
        );
        assert_eq!(result.feedback, None);
        let sizes = sizes.into_inner();
        assert!(sizes[1] > 30_000, "评审提示带上三万字节候选");
        assert!(sizes[2] > 60_000, "修订提示带上候选与评审意见");
    }
}
