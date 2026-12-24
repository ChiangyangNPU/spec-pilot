//! 按阶段绑定输入。审批命令与读取使用相同核对逻辑，前端不能提交通过结果。
use crate::pipeline::candidate;
use crate::{manuscript::digest, project::ProjectStore, StoreError};
use serde::{Deserialize, Serialize};
use specpilot_core::{
    flow::{Flow, Life},
    stage_exit, Decision, Stage,
};
use specpilot_workspace::{documents, CaseResult, Documents, Evidence, Source, FILES};
use std::path::Path;

/// 人工意图，不能指定操作者、出口或通过的规则。
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Vote {
    /// 幂等键。
    pub command: String,
    /// 看到的研发事件版本。
    pub expected: i64,
    /// 显示的输入版本。
    pub revision: String,
    /// 通过或退回。
    pub accept: bool,
    /// 本机审阅意见。
    pub note: String,
}

/// 面向当前运行的阶段审阅快照。
#[derive(Serialize)]
pub struct Checkpoint {
    /// 当前运行号。
    pub run: i64,
    /// 审批比较版本。
    pub version: i64,
    /// 实际检查的出口。
    pub stage: Stage,
    /// 与本次决定绑定的输入摘要。
    pub revision: String,
    /// 需要人工审阅的正式文件。
    pub material: String,
    /// 按规则定位的问题。
    pub issues: Vec<String>,
    /// 已通过结构检查后的操作含义。
    pub action: &'static str,
}

/// 固定按文件位置编码，避免简单拼接使两个输入集合混淆。
pub(crate) fn freeze(docs: &Documents) -> String {
    let mut defined = Documents::default();
    defined.0[..=4].clone_from_slice(&docs.0[..=4]);
    defined.revision()
}

/// 在本次快照内解析已有批准。后续文档生成不应使未变更的需求失效。
pub(crate) fn evidence(flow: &Flow, docs: &Documents) -> Evidence {
    let mut e = Evidence {
        revision: docs.revision(),
        ..Default::default()
    };
    if !docs.0[1].is_empty() && flow.confirmed == digest(&docs.0[1]) {
        e.confirmation = flow.confirmed.clone();
        if flow.frozen == freeze(docs) {
            e.review = flow.frozen.clone();
            e.frozen = flow.frozen.clone();
        }
    }
    e
}

/// 读取与当前正式文档和实际源码匹配的运行证据，供预检与审批共用。
pub fn verified(flow: &Flow, docs: &Documents, source: &Source) -> Evidence {
    let mut e = evidence(flow, docs);
    let input = candidate(docs, source);
    // 只接纳本次运行已签发且仍与源码和文档逐字一致的证明。
    if let Some(proof) = flow.proof.as_ref().filter(|p| {
        p.revision == input
            && source
                .entries()
                .first()
                .is_some_and(|(_, body)| !body.is_empty())
            && !p.review.trim().is_empty()
            && !e.frozen.is_empty()
    }) {
        e.code = proof.revision.clone();
        e.completed = proof.tasks.clone();
        e.required = ["build", "compile-tests", "unit"].map(String::from).into();
        e.commands = proof.commands.clone();
        for (name, passed) in &proof.results {
            e.results.insert(
                name.clone(),
                CaseResult {
                    passed: *passed,
                    execution: proof.execution.clone(),
                },
            );
        }
        if !proof.results.is_empty() {
            e.reconciliation = proof.execution.clone();
        }
    }
    e
}

/// 只排除本次即将由人工产生的证据。缺少上游或真实执行记录始终阻止审批。
fn inspect(flow: &Flow, version: i64, docs: &Documents, source: &Source) -> Checkpoint {
    let input = candidate(docs, source);
    let e = verified(flow, docs, source);
    let report = docs.evaluate(&e);
    let (gate, revision, files) = match flow.stage {
        Stage::Requirements => (1, digest(&docs.0[1]), 1..=1),
        Stage::Design => (3, freeze(docs), 0..=4),
        Stage::Implementation => (4, input, 0..=7),
        Stage::Test => (6, input, 0..=7),
    };
    let mut issues = Vec::new();
    for i in &report.issues {
        let pending = matches!(
            (flow.stage, i.rule),
            (Stage::Requirements, "approval") | (Stage::Design, "review" | "freeze")
        );
        if i.gate <= gate && !pending {
            issues.push(format!(
                "G{} · {} 行 {} · {}",
                i.gate, FILES[i.file], i.line, i.hint
            ));
        }
    }
    if flow.stage == Stage::Design {
        if docs.0[0].trim().is_empty() {
            issues.push("请先发布 docs/00-constitution.md 项目约束。".into())
        }
        if let Err(message) = crate::pipeline::cases(docs) {
            issues.push(message)
        }
    }
    let action = match stage_exit(flow.stage, flow.strategy, issues.is_empty()) {
        Decision::AwaitRequirementsConfirmation => "确认需求、待办与环境",
        Decision::AwaitAcceptance => "验收候选版本",
        Decision::AwaitStageApproval => "审阅并批准本阶段",
        Decision::WaitForStart => "审阅并启动下一阶段",
        Decision::Continue => "完成技术审阅并继续",
        Decision::Blocked => "请先处理阻塞项",
    };
    let mut material = String::new();
    for index in files {
        material.push_str(&format!("{}\n{}\n\n", FILES[index], docs.0[index]));
    }
    if matches!(flow.stage, Stage::Implementation | Stage::Test) {
        for (name, body) in source.entries() {
            material.push_str(&format!("{name}\n{body}\n\n"));
        }
    }
    Checkpoint {
        run: flow.run,
        version,
        stage: flow.stage,
        revision,
        material,
        issues,
        action,
    }
}

/// 需求和设计审批不依赖源码，后两阶段必须能完整读取所见工程。
///
/// # Errors
/// 需要源码时，不支持的清单或路径异常不能视为空文件。
fn stage_source(root: &Path, flow: &Flow) -> Result<Source, StoreError> {
    if matches!(flow.stage, Stage::Implementation | Stage::Test) {
        Source::load(root).map_err(|_| StoreError::Unsupported)
    } else {
        Ok(Source::Single(String::new()))
    }
}

impl ProjectStore {
    /// 点读一个验收事件，验证终态和签收摘要。不会查询工作树或返回其他项目内容。
    ///
    /// # Errors
    /// 事件缺失、类型错误或历史副本变化时拒绝。
    pub fn delivery(&self, event: i64) -> Result<String, StoreError> {
        let (flow, docs, source) = self.archived(event)?;
        Ok(inspect(&flow, event, &docs, &source).material)
    }

    /// 矩阵与归档查看共用同一份已核验的历史输入，拒绝回退到工作树。
    ///
    /// # Errors
    /// 非验收事件、材料损坏或证明不匹配时拒绝。
    pub(crate) fn archived(&self, event: i64) -> Result<(Flow, Documents, Source), StoreError> {
        let (json, state): (String, String) = self.db.query_row(
            "SELECT files,state FROM deliveries JOIN workflow ON seq=event WHERE event=?",
            [event],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (texts, source): ([String; 8], Source) =
            serde_json::from_str(&json).map_err(|_| StoreError::Unsupported)?;
        let flow: Flow = serde_json::from_str(&state).map_err(|_| StoreError::Unsupported)?;
        let docs = Documents(texts);
        if flow.status != Life::Delivered
            || !docs.evaluate(&verified(&flow, &docs, &source)).passed(6)
        {
            return Err(StoreError::Unsupported);
        }
        Ok((flow, docs, source))
    }

    /// 查看或提交检查点。提交后返回最新检查点，终态和非活动运行返回空。
    ///
    /// # Errors
    /// 缺少意见、版本漂移、门禁未通过或无活动运行时拒绝提交。
    pub fn checkpoint(
        &mut self,
        root: &Path,
        vote: Option<Vote>,
    ) -> Result<Option<Checkpoint>, StoreError> {
        let (version, flow) = self.head()?;
        let active = flow.filter(|flow| flow.status == Life::Active);
        if let Some(v) = vote {
            if let Some(key) = self.pending(&v.command, v.expected, &("vote", &v))? {
                let flow = active.ok_or(StoreError::Busy)?;
                let docs = documents(root);
                let source = stage_source(root, &flow)?;
                let point = inspect(&flow, version, &docs, &source);
                let note = v.note.trim();
                if note.is_empty()
                    || note.len() > 2048
                    || point.revision != v.revision
                    || (v.accept && !point.issues.is_empty())
                {
                    return Err(StoreError::Unsupported);
                }
                let (next, label) = if v.accept {
                    (flow.approve(&v.revision), point.action)
                } else {
                    (flow.revise(), "退回需求")
                };
                if docs != documents(root) || source != stage_source(root, &flow)? {
                    return Err(StoreError::Busy);
                }
                let detail = format!(
                    "本机用户 · {:?} · {label} · {}\n{note}",
                    flow.stage, v.revision
                );
                let archive = if v.accept && flow.stage == Stage::Test {
                    Some(
                        serde_json::to_string(&(docs.0, source))
                            .map_err(|_| StoreError::Unsupported)?,
                    )
                } else {
                    None
                };
                self.record_with_archive(
                    &v.command,
                    version,
                    &key,
                    &next.ok_or(StoreError::Unsupported)?,
                    &detail,
                    archive,
                )?;
            }
            return self.checkpoint(root, None);
        }
        active
            .map(|flow| {
                Ok(inspect(
                    &flow,
                    version,
                    &documents(root),
                    &stage_source(root, &flow)?,
                ))
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::Request;
    use specpilot_core::{flow::Control, Strategy};
    /// 旧输入、空意见及未经执行的候选不能凭点击签收。
    #[test]
    fn bind_and_revoke() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut store = ProjectStore::open(root, root).unwrap();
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
        let srs="## 功能需求\n| FR-1 | 输出 | 必须 | AC-1 返回结果 |\n## 非功能需求\n| NFR-1 | 时延 | 1 秒 | AC-2 计时 |\n## 待确认问题\n无";
        specpilot_workspace::publish_requirement(root, "", srs).unwrap();
        let point = store.checkpoint(root, None).unwrap().unwrap();
        assert!(point.issues.is_empty());
        let vote = |note: &str| {
            Some(Vote {
                expected: 1,
                command: "yes".into(),
                note: note.into(),
                revision: point.revision.clone(),
                accept: true,
            })
        };
        assert!(store.checkpoint(root, vote(" ")).is_err());
        specpilot_workspace::publish_requirement(root, srs, "修改").unwrap();
        assert!(store.checkpoint(root, vote("已核对")).is_err());
        specpilot_workspace::publish_requirement(root, "修改", srs).unwrap();
        let design = store.checkpoint(root, vote("已核对")).unwrap().unwrap();
        assert_eq!(design.stage, Stage::Design);
        assert!(!design.issues.is_empty());
        store.checkpoint(root, vote("已核对")).unwrap();
        assert_eq!(store.head().unwrap().0, 2);
        specpilot_workspace::publish_requirement(root, srs, &format!("{srs}\n变更")).unwrap();
        let stale = store.checkpoint(root, None).unwrap().unwrap();
        assert!(stale.issues.iter().any(|i| i.contains("确认与环境")));
        let vote = |accept| {
            Some(Vote {
                command: "review".into(),
                expected: 2,
                revision: stale.revision.clone(),
                note: "重审".into(),
                accept,
            })
        };
        assert!(store.checkpoint(root, vote(true)).is_err());
        assert_eq!(
            store.checkpoint(root, vote(false)).unwrap().unwrap().stage,
            Stage::Requirements
        );
        assert!(store.head().unwrap().1.unwrap().confirmed.is_empty());
    }
}
