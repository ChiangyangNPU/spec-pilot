//! 运行、行动者和产物的共同契约。领域层只核对事件语义，身份由持锁项目服务签发。
use crate::{
    flow::{Control, Flow, Life},
    node::{Provider, Role},
    Stage,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// 运行的跨项目引用。事件序号或模板号单独使用都可能在另一项目中重复。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunRef {
    /// 本机项目库随机编号，不包含目录或账户信息。
    pub project: String,
    /// 本项目内创建事件的序号。
    pub run: i64,
    /// 创建时冻结的根模板版本，零为内置模板。
    pub template: i64,
}

/// 只记录本次动作的实际主体。评审任务和人类决定采用不同类型。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Actor {
    /// 此项目的本机操作者，不作为远程认证凭证。
    Local {
        /// 在本机项目库首次初始化时生成。
        id: String,
    },
    /// 已经授权的角色任务。
    Agent {
        /// 使用的实际 CLI 协议。
        provider: Provider,
        /// 被起草或评审的作者角色。
        role: Role,
        /// 是否为独立评审轮。
        reviewing: bool,
    },
    /// 编排服务执行、恢复或记录任务中断。
    Runtime,
}

/// 单份产物的字节级修订，不包含正文和绝对路径。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    /// 合同文件名或工作区解析出的项目相对路径。
    pub name: String,
    /// 原始 UTF-8 字节的 SHA-256 小写十六进制摘要。
    pub revision: String,
    /// 同一份正文的字节长度，未生成的合同文件记零。
    pub bytes: usize,
}

/// 追加到运行历史的事实，审批只接收用户意图，不能从 IPC 指定此枚举。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Action {
    /// 生命周期操作。
    Control {
        /// 原始控制意图。
        control: Control,
    },
    /// 人工确认、冻结、验收或退回。
    Decision {
        /// 是否接受当前阶段的材料。
        accept: bool,
        /// 所见材料的组合摘要。
        revision: String,
        /// 和所见正文同序的文件修订。
        files: Vec<Artifact>,
    },
    /// 冻结模板追加的评审，始终保留在当前阶段。
    Review {
        /// 与冻结版本逐字核对的问题。
        question: String,
        /// 是否接受该问题所对应的材料。
        accept: bool,
        /// 当次检查点修订。
        revision: String,
        /// 评审实际涉及的文件。
        files: Vec<Artifact>,
    },
    /// 正式发布已复读的变更集。
    Publication {
        /// 只包含实际改写的文件。
        files: Vec<Artifact>,
    },
    /// 应用新知识版本。
    Knowledge,
    /// 熔断后补充人工指引。
    Guidance,
    /// 本机用户授权启动任务。
    Dispatch,
    /// 任务已返回，具体执行证明仍由门禁核验。
    Settlement,
    /// 恢复时发现任务未结算。
    Interrupted,
}

/// 同一个运行事件的结构化审计。阶段指动作发生前，Flow 保存动作后的状态。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    /// 格式版本，未知版本不能被当成旧事件。
    pub format: u8,
    /// 项目内事件序号。
    pub seq: i64,
    /// 审批与回放共用的运行引用。
    pub scope: RunRef,
    /// 本次动作开始时的阶段。
    pub stage: Stage,
    /// 实际操作者。
    pub actor: Actor,
    /// 动作和证据。
    pub action: Action,
}

/// 核对持久化摘要的长度与编码，拒绝截断值和非规范大小写。
pub fn valid_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// 产物清单必须来自不同的项目相对路径，不能在时间线中夹带外部路径。
fn valid_files(files: &[Artifact]) -> bool {
    let mut seen = BTreeSet::new();
    for file in files {
        if file.name.contains(['\\', ':'])
            || file
                .name
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
            || !seen.insert(&file.name)
            || !valid_hex(&file.revision, 64)
        {
            return false;
        }
    }
    !files.is_empty()
}

/// 需求、设计与候选分别对应一份、五份、八份加源码的修订清单。
fn matches_material(stage: Stage, revision: &str, files: &[Artifact]) -> bool {
    let size = match stage {
        Stage::Requirements => files.len() == 1 && files[0].revision == revision,
        Stage::Design => files.len() == 5,
        Stage::Implementation | Stage::Test => files.len() >= 9,
    };
    size && valid_hex(revision, 64) && valid_files(files)
}

impl Audit {
    /// 按同一行的运行快照和项目身份复核来源与结果。拒绝将服务结算或模型输出解释为签收。
    pub fn matches(&self, seq: i64, flow: &Flow, project: &str, local: &str) -> bool {
        if self.format != 1
            || self.seq != seq
            || !(1..=seq).contains(&flow.run)
            || self.scope.project != project
            || self.scope.run != flow.run
            || self.scope.template != flow.recipe.version
            || self.scope.template < 0
        {
            return false;
        }
        let human = matches!(&self.actor, Actor::Local {id} if id == local);
        match &self.action {
            Action::Review {
                question,
                accept,
                revision,
                files,
            } => {
                human
                    && flow.status == Life::Active
                    && flow.stage == self.stage
                    && flow.recipe.question(self.stage) == Some(question.as_str())
                    && flow.reviewed.as_ref() == accept.then_some(revision)
                    && matches_material(self.stage, revision, files)
            }
            Action::Decision {
                accept,
                revision,
                files,
            } => {
                if !human
                    || !matches_material(self.stage, revision, files)
                    || flow.reviewed.is_some()
                {
                    return false;
                }
                if !accept {
                    return flow.stage == Stage::Requirements
                        && flow.status == Life::Active
                        && flow.confirmed.is_empty()
                        && flow.frozen.is_empty();
                }
                match self.stage {
                    Stage::Requirements => {
                        flow.stage == Stage::Design
                            && flow.confirmed == *revision
                            && flow.status == Life::Active
                    }
                    Stage::Design => {
                        flow.stage == Stage::Implementation
                            && flow.frozen == *revision
                            && flow.status == Life::Active
                    }
                    Stage::Implementation => {
                        flow.stage == Stage::Test
                            && flow.status == Life::Active
                            && flow.proof.as_ref().is_some_and(|p| p.revision == *revision)
                    }
                    Stage::Test => {
                        flow.stage == Stage::Test
                            && flow.status == Life::Delivered
                            && flow.proof.as_ref().is_some_and(|p| p.revision == *revision)
                    }
                }
            }
            Action::Settlement => {
                matches!(self.actor, Actor::Agent { .. } | Actor::Runtime)
                    && flow.pending.is_empty()
                    && flow.status == Life::Active
            }
            Action::Interrupted => {
                self.actor == Actor::Runtime
                    && self.stage == flow.stage
                    && flow.pending.is_empty()
                    && flow.status == Life::Active
            }
            _ if !human || self.stage != flow.stage => false,
            Action::Control { control } => match control {
                Control::Create(strategy) => {
                    flow.run == seq && *strategy == flow.strategy && flow.status == Life::Active
                }
                Control::Pause => flow.status == Life::Paused,
                Control::Resume => flow.status == Life::Active,
                Control::Stop => flow.status == Life::Stopped,
            },
            Action::Publication { files } => valid_files(files) && flow.status == Life::Active,
            Action::Dispatch => !flow.pending.is_empty() && flow.status == Life::Active,
            Action::Knowledge | Action::Guidance => flow.status == Life::Active,
        }
    }
}
