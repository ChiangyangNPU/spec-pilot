//! 项目锁内读取随机标识，统一生成与校验审计。身份和正文归档都不从窗口反序列化。
use crate::StoreError;
use rusqlite::Connection;
use specpilot_core::{
    audit::{valid_hex, Action, Actor, Audit, RunRef},
    flow::Flow,
    Stage,
};

/// 本机库内稳定的标识，仅在首次初始化时分配。
pub(crate) struct Identity {
    /// 用于区分不同项目中相同序号的运行。
    project: String,
    /// 本地操作的主体，不代表登录用户。
    pub(crate) operator: String,
    /// 升级前最后一个允许缺少结构化记录的事件。
    pub(crate) legacy: i64,
}

/// 一次写入的事实与可选交付副本。由项目服务在复核输入后构造。
pub(crate) struct Event {
    /// 行动发生前的阶段。
    pub(crate) stage: Stage,
    /// 实际主体。
    pub(crate) actor: Actor,
    /// 受领域规则限制的变更。
    pub(crate) action: Action,
    /// 只在最终签收时一起写入交付表。
    pub(crate) archive: Option<String>,
}

impl Identity {
    /// 在迁移事务中核对身份与历史边界。已有库丢失身份时不能重新生成。
    ///
    /// # Errors
    /// 缺行、非法编号、历史截断或审计列与旧记录边界不符时拒绝打开。
    pub(crate) fn read(db: &Connection) -> Result<Self, StoreError> {
        let value = db.query_row(
            "SELECT project,operator,legacy FROM project_identity WHERE id=1
             AND legacy <= (SELECT coalesce(max(seq),0) FROM workflow)
             AND NOT EXISTS(SELECT 1 FROM workflow WHERE (seq<=legacy) != (audit IS NULL))",
            [],
            |row| {
                Ok(Self {
                    project: row.get(0)?,
                    operator: row.get(1)?,
                    legacy: row.get(2)?,
                })
            },
        )?;
        if !valid_hex(&value.project, 32)
            || !valid_hex(&value.operator, 32)
            || value.operator == value.project
            || value.legacy < 0
        {
            return Err(StoreError::Unsupported);
        }
        Ok(value)
    }

    /// 组合当前项目标识和已冻结的运行，避免信任调用者提供的编号。
    pub(crate) fn scope(&self, flow: &Flow) -> RunRef {
        RunRef {
            project: self.project.clone(),
            run: flow.run,
            template: flow.recipe.version,
        }
    }

    /// 从操作前快照签发本机事件。创建运行时使用刚建立的首阶段。
    pub(crate) fn local(&self, flow: &Flow, action: Action) -> Event {
        Event {
            stage: flow.stage,
            actor: Actor::Local {
                id: self.operator.clone(),
            },
            action,
            archive: None,
        }
    }

    /// 在提交前复核新事件。关联的交付正文单独交给事务，不复制到审计列。
    ///
    /// # Errors
    /// 主体和动作不相容、签收副本缺失或序号无效时拒绝写入。
    pub(crate) fn encode(
        &self,
        seq: i64,
        flow: &Flow,
        event: Event,
    ) -> Result<(String, Option<String>), StoreError> {
        let audit = Audit {
            format: 1,
            seq,
            scope: self.scope(flow),
            stage: event.stage,
            actor: event.actor,
            action: event.action,
        };
        let delivered = matches!(audit.action, Action::Decision { accept: true, .. })
            && audit.stage == Stage::Test;
        if seq <= self.legacy
            || delivered != event.archive.is_some()
            || !audit.matches(seq, flow, &self.project, &self.operator)
        {
            return Err(StoreError::Unsupported);
        }
        Ok((
            serde_json::to_string(&audit).map_err(|_| StoreError::Unsupported)?,
            event.archive,
        ))
    }

    /// 从同一行读取事后状态和事前事实。仅对迁移前的行返回空审计。
    ///
    /// # Errors
    /// 拒绝未知格式、事件串用、身份错配或截断内容。
    pub(crate) fn decode(
        &self,
        seq: i64,
        state: String,
        raw: Option<String>,
    ) -> Result<(Flow, Option<Audit>), StoreError> {
        let flow = serde_json::from_str::<Flow>(&state).map_err(|_| StoreError::Unsupported)?;
        if !(1..=seq).contains(&flow.run) {
            return Err(StoreError::Unsupported);
        }
        let audit = match raw {
            None if seq <= self.legacy => None,
            Some(text) if seq > self.legacy => {
                let value =
                    serde_json::from_str::<Audit>(&text).map_err(|_| StoreError::Unsupported)?;
                if !value.matches(seq, &flow, &self.project, &self.operator) {
                    return Err(StoreError::Unsupported);
                }
                Some(value)
            }
            _ => return Err(StoreError::Unsupported),
        };
        Ok((flow, audit))
    }
}
