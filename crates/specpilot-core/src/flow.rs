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
    /// 当前待处理阶段。
    pub stage: Stage,
    /// 暂停和结束状态。
    pub status: Life,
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
