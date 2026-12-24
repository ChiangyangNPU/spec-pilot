//! 固定阶段的候选生成顺序。只有已发布的上游和同组早先完成的文件可以成为输入。
use crate::{node::Role, Stage};

/// 单个阶段作者任务。文件编号沿用文档契约，8 表示单文件入口。
pub struct DraftStep {
    /// 固定输出，窗口与模型均不能修改。
    pub index: usize,
    /// 本轮负责的作者。
    pub role: Role,
    /// 当前目标之外需要附带的材料，按声明顺序发送。
    pub inputs: &'static [usize],
    /// 目标格式与责任约束。
    pub instruction: &'static str,
}

/// 只在有固定材料范围的设计或单文件编码阶段提供整组任务。需求沿用编辑器，测试由执行器产出。
pub fn plan(stage: Stage, single: bool) -> &'static [DraftStep] {
    match stage {
        Stage::Design => &[
            DraftStep {
                index: 0,
                role: Role::Architect,
                inputs: &[1],
                instruction: "明确 Rust CLI 的环境限制、构建方式和必须通过的检查。",
            },
            DraftStep {
                index: 2,
                role: Role::Architect,
                inputs: &[0, 1],
                instruction: "以 | M-1 | 模块 | 和 | IF-1 | M-1 | CLI | 定义模块及接口。在「## 需求覆盖」下逐行用 | FR-1 | M-1 | 关联每条 FR 与 NFR。",
            },
            DraftStep {
                index: 3,
                role: Role::Architect,
                inputs: &[0, 1, 2],
                instruction: "给出九列任务表，每项有可测判据和工时，例如 | T1 | 编码 | 内容 | M-1 | 判据 | 1 | 0.5 | 无 | 待实现 |。",
            },
            DraftStep {
                index: 4,
                role: Role::Tester,
                inputs: &[0, 1, 2, 3],
                instruction: r#"生成七列用例，例如 | TC-1 | FR-1、AC-1、IF-1 | 本机 | 执行 | [] | {"stdout":"","exit":2,"ms":2000} | 退出不符 |。在「## 需求覆盖矩阵」下逐行关联每条 FR、NFR 与用例。"#,
            },
        ],
        Stage::Implementation if single => &[
            DraftStep {
                index: 8,
                role: Role::Developer,
                inputs: &[0, 1, 2, 3, 4, 6],
                instruction: "实现或修复标准库单文件 Rust CLI，遵守冻结用例。为每个编码任务写独立行注释 // specpilot: T1，编写中文 Rustdoc 和 #[test] 单测，禁止警告。",
            },
            DraftStep {
                index: 5,
                role: Role::Developer,
                inputs: &[1, 2, 3, 4, 8],
                instruction: "说明实际实现、任务对应、单测和限制，不能声称已执行测试。",
            },
            DraftStep {
                index: 7,
                role: Role::Developer,
                inputs: &[0, 1, 4, 8, 5],
                instruction: "提供构建、运行指南、示例和人工验收步骤，不虚构测试结果。",
            },
        ],
        _ => &[],
    }
}
