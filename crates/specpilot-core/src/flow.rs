//! 研发运行只由已核验的事件推进。存储层负责版本、时间和命令去重。
use crate::{Stage, Strategy};
use serde::{Deserialize, Serialize};

/// 界面可以直接提出的操作，不包含阶段结论。
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Control {
    /// 新建时冻结当次策略。
    Create(Strategy),
    /// 暂停后保留原阶段。
    Pause,
    /// 解除暂停，外部任务仍需新授权。
    Resume,
    /// 永久停止本次运行。
    Stop,
}

/// 运行生命周期与所处阶段正交。
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Life {
    /// 等待当前节点操作。
    Active,
    /// 已暂停。
    Paused,
    /// 已停止。
    Stopped,
    /// 完成最终验收。
    Delivered,
}

/// 已经提交到项目库的研发状态。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Flow {
    /// 取自创建事件的项目内唯一序号。
    pub run: i64,
    /// 创建时确定，设置变化只影响新运行。
    pub strategy: Strategy,
    /// 创建时冻结的执行前检查图，旧运行按基础模板处理。
    #[serde(default)]
    pub recipe: crate::recipe::Recipe,
    /// 同次创建时解析的子流程闭包。旧运行没有子图。
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub library: crate::recipe::Library,
    /// 当前待处理阶段。
    pub stage: Stage,
    /// 暂停和结束状态。
    pub status: Life,
    /// 已经明确确认的需求摘要，旧运行默认没有资格。
    #[serde(default)]
    pub confirmed: String,
    /// 设计、任务和用例的冻结摘要。
    #[serde(default)]
    pub frozen: String,
    /// 本阶段附加评审同意的材料摘要。与运行内冻结模板共同决定是否需要再次审阅。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed: Option<String>,
    /// 正在执行的宿主任务名，仅作中断恢复标记。
    #[serde(default)]
    pub pending: String,
    /// 运行创建或显式更新时固定的项目知识上界。旧运行默认不注入。
    #[serde(default)]
    pub knowledge: i64,
    /// 最近一次已完成的作者或评审交接摘要。旧事件默认无可复用交接。
    #[serde(default)]
    pub handoff: Option<String>,
    /// 已观测失败的计划，仅供追踪矩阵展示，不能用于审批。旧运行默认缺失。
    #[serde(default)]
    pub observations: Option<ObservationSet>,
    /// 当前候选的构建与验收证明，旧运行默认空。
    #[serde(default)]
    pub proof: Option<Proof>,
    /// 当前冻结范围内的修复事件，恢复时重放领域状态机。
    #[serde(default)]
    pub repairs: Vec<crate::repair::Change>,
    /// 首次失败源码摘要，未修改的重跑不能冒充修复。
    #[serde(default)]
    pub failed_source: String,
}
impl Flow {
    /// 按上一状态和下一个事件序号判定转换。非法动作返回空，不更改原状态。
    pub fn transition(previous: Option<&Self>, seq: i64, control: Control) -> Option<Self> {
        if let Control::Create(strategy) = control {
            if previous.is_some_and(|f| matches!(f.status, Life::Active | Life::Paused)) {
                return None;
            }
            return Some(Self {
                run: seq,
                strategy,
                stage: Stage::Requirements,
                status: Life::Active,
                confirmed: String::new(),
                frozen: String::new(),
                reviewed: None,
                pending: String::new(),
                recipe: Default::default(),
                library: Default::default(),
                knowledge: 0,
                handoff: None,
                observations: None,
                proof: None,
                repairs: Vec::new(),
                failed_source: String::new(),
            });
        }
        let mut next = previous?.clone();
        next.status = match (next.status, control) {
            (Life::Active, Control::Pause) => Life::Paused,
            (Life::Paused, Control::Resume) => Life::Active,
            (Life::Paused | Life::Active, Control::Stop) => Life::Stopped,
            _ => return None,
        };
        Some(next)
    }
}

/// 每次审批只放行一个阶段。缺少前置确认或运行不活跃时不产生新状态。
impl Flow {
    /// 只有自动流且编码出口无附加评审时允许在编码阶段直接执行行为断言。
    pub fn run_behavior(&self) -> bool {
        self.stage == Stage::Test
            || (self.stage == Stage::Implementation
                && self.strategy == Strategy::Automatic
                && self.recipe.question(Stage::Implementation).is_none())
    }

    /// 返回当前材料尚缺的评审问题。材料发生变化后不能沿用旧结论。
    pub fn pending_review(&self, revision: &str) -> Option<&str> {
        self.recipe
            .question(self.stage)
            .filter(|_| self.reviewed.as_deref() != Some(revision))
    }

    /// 仅记录附加评审，决定不得直接推进阶段。问题缺失、内容不符或已完成时拒绝。
    pub fn review(&self, revision: &str, question: &str, accept: bool) -> Option<Self> {
        if self.status != Life::Active
            || !self.pending.is_empty()
            || revision.is_empty()
            || self.pending_review(revision) != Some(question)
        {
            return None;
        }
        let mut next = self.clone();
        next.reviewed = accept.then(|| revision.to_owned());
        Some(next)
    }

    /// 由宿主在复核门禁和当前修订后调用。人工决定与策略出口使用相同的检查点。
    pub fn approve(&self, revision: &str) -> Option<Self> {
        if self.status != Life::Active
            || !self.pending.is_empty()
            || revision.is_empty()
            || self.pending_review(revision).is_some()
        {
            return None;
        }
        let mut next = self.clone();
        next.handoff = None;
        next.reviewed = None;
        match self.stage {
            Stage::Requirements => {
                next.confirmed = revision.into();
                next.stage = Stage::Design;
            }
            Stage::Design if !self.confirmed.is_empty() => {
                next.frozen = revision.into();
                next.stage = Stage::Implementation;
            }
            Stage::Implementation if !self.frozen.is_empty() => next.stage = Stage::Test,
            Stage::Test if !self.frozen.is_empty() => next.status = Life::Delivered,
            _ => return None,
        }
        Some(next)
    }

    /// 人工退回保留运行号、策略和此前的事件，废止下游所有审批。
    pub fn revise(&self) -> Option<Self> {
        if self.status != Life::Active {
            return None;
        }
        let mut next = Self::transition(None, self.run, Control::Create(self.strategy))?;
        next.knowledge = self.knowledge;
        next.recipe = self.recipe.clone();
        next.library = self.library.clone();
        Some(next)
    }
}

/// 整轮真实行为观测，失败轮次同样绑定报告与源码。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservationSet {
    /// 八份文档与完整模板源码的摘要。
    pub revision: String,
    /// 含运行号和派发事件的审计编号。
    pub execution: String,
    /// 用例编号对应的实际判定。
    pub results: std::collections::BTreeMap<String, bool>,
}

/// 运行服务取得的执行证据，未执行的计划不能通过空集合推断成功。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    /// 绑定完整原文和源码的版本。
    pub revision: String,
    /// 当前真实尝试引用。
    pub execution: String,
    /// 编译与单元测试退出码。
    pub commands: std::collections::BTreeMap<String, i32>,
    /// 审阅时明确确认已完成的编码任务。
    pub tasks: std::collections::BTreeSet<String>,
    /// 实际运行过的行为判据。
    pub results: std::collections::BTreeMap<String, bool>,
    /// 人工代码与非功能项核对意见。
    pub review: String,
}
