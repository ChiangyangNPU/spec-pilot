//! SpecPilot 共享的阶段出口规则。
//!
//! 本库只做确定性判定。宿主负责核对真实证据、处理未决事项和记录人工决定。
//! 这里不依赖窗口、语言环境、文件系统或具体的 Agent。

#![deny(missing_docs)]
pub mod audit;
pub mod authoring;
pub mod custom;
pub mod diff;
pub mod flow;
pub mod limits;
pub mod node;
pub mod recipe;
pub mod registry;
pub mod repair;
pub mod team;
pub mod template;

/// 单份人工文本的通用格式规则：不超过 [`limits::TASK_LIMIT`]，除换行外不含控制符，
/// 也不含双向排版控制符。
///
/// 换行用于分段。网页输入框按规范把回车归一为换行，其他来源带回车、制表符的文本一律
/// 拒绝，服务端因此只需保存一种换行；双向控制符会改变显示顺序、掩盖真实内容。是否允许
/// 首尾空白由调用者按各自场景判断。
pub fn human_text(text: &str) -> bool {
    text.len() <= limits::TASK_LIMIT
        && !text.chars().any(|c| {
            (c.is_control() && c != '\n')
                || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

#[cfg(test)]
mod text_tests {
    use super::human_text;
    /// 换行放行，回车、制表符与双向控制符拒绝；长度以字节计，恰好一份单份文本仍可接受。
    #[test]
    fn human_text_accepts_paragraphs_only() {
        assert!(human_text("第一段\n第二段"));
        assert!(human_text(&"长".repeat(crate::limits::TASK_LIMIT / 3)));
        for bad in ["回车\r换行", "制表\t符", "\u{202e}伪装", "空\0字符"] {
            assert!(!human_text(bad), "{bad:?}");
        }
        assert!(!human_text(&"a".repeat(crate::limits::TASK_LIMIT + 1)));
    }
}

/// 通过门禁后，设计和编码两个中间阶段的推进方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Strategy {
    /// 允许衔接下一阶段，仍受强制人工检查点限制。
    Automatic,
    /// 先审查本阶段产物，由人批准后放行。
    StageReview,
    /// 停在当前边界，等待用户主动启动下一步。
    SingleStep,
}

/// 产物已准备检查的阶段，顺序与产品四阶段契约一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Stage {
    /// 需求规格由用户确认后才可进入设计。
    Requirements,
    /// 设计与任务准备。
    Design,
    /// 实现和编码自检。
    Implementation,
    /// 测试与最终交付核对。
    Test,
}

/// 一次出口判定的建议动作。返回值本身不会推进运行或授予权限。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// 门禁未通过，先处理缺失证据或失败项。
    Blocked,
    /// 等待用户确认当前需求版本。
    AwaitRequirementsConfirmation,
    /// 等待针对当前阶段产物的显式批准。
    AwaitStageApproval,
    /// 暂停，等待用户主动发起下一阶段。
    WaitForStart,
    /// 允许调用方继续检查下一阶段的启动条件。
    Continue,
    /// 等待用户完成交付验收。
    AwaitAcceptance,
}

/// 根据已结束的 `stage`、当前运行的 `strategy` 和门禁结果计算出口。
///
/// 调用方须先处理未决事项。`gate_passed` 来自实际验证，预览可显式传入假设值。
/// 门禁失败优先于审批和自动继续，需求确认与最终验收不受策略覆盖。
///
/// # Examples
///
/// ```
/// use specpilot_core::{stage_exit, Decision, Stage, Strategy};
/// assert_eq!(stage_exit(Stage::Design, Strategy::Automatic, false), Decision::Blocked);
/// ```
pub fn stage_exit(stage: Stage, strategy: Strategy, gate_passed: bool) -> Decision {
    if !gate_passed {
        return Decision::Blocked;
    }
    match stage {
        Stage::Requirements => Decision::AwaitRequirementsConfirmation,
        Stage::Test => Decision::AwaitAcceptance,
        Stage::Design | Stage::Implementation => match strategy {
            Strategy::Automatic => Decision::Continue,
            Strategy::StageReview => Decision::AwaitStageApproval,
            Strategy::SingleStep => Decision::WaitForStart,
        },
    }
}

#[cfg(test)]
mod tests {
    //! 穷举所有阶段、策略和门禁结果，防止策略扩大实际权限。

    use super::*;

    /// 三种策略遇到门禁失败都停下，成功后仍保留首尾两个检查点。
    #[test]
    fn all_strategies_respect_gates_and_human_checkpoints() {
        for strategy in [
            Strategy::Automatic,
            Strategy::StageReview,
            Strategy::SingleStep,
        ] {
            for stage in [
                Stage::Requirements,
                Stage::Design,
                Stage::Implementation,
                Stage::Test,
            ] {
                assert_eq!(stage_exit(stage, strategy, false), Decision::Blocked);
            }
            assert_eq!(
                stage_exit(Stage::Requirements, strategy, true),
                Decision::AwaitRequirementsConfirmation
            );
            assert_eq!(
                stage_exit(Stage::Test, strategy, true),
                Decision::AwaitAcceptance
            );
        }
    }

    /// 只有通过门禁的中间阶段才允许策略决定推进方式。
    #[test]
    fn strategy_controls_the_intermediate_phases() {
        for stage in [Stage::Design, Stage::Implementation] {
            assert_eq!(
                stage_exit(stage, Strategy::Automatic, true),
                Decision::Continue
            );
            assert_eq!(
                stage_exit(stage, Strategy::StageReview, true),
                Decision::AwaitStageApproval
            );
            assert_eq!(
                stage_exit(stage, Strategy::SingleStep, true),
                Decision::WaitForStart
            );
        }
    }
}
