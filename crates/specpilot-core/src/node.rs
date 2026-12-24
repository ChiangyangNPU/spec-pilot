//! 流程节点和独立角色任务共享的声明式配置。这里不查找或运行任何 CLI。
use serde::{Deserialize, Serialize};

/// 窗口只能选择已知协议，历史任务按 Codex 解释。
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provider {
    /// 双向 App Server。
    #[default]
    Codex,
    /// Claude Code 无工具打印模式。
    Claude,
    /// Gemini CLI 非交互模式。
    Gemini,
}

/// 负责产出候选的角色。独立评审由材料结构触发，不允许自行指定评审结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Role {
    /// 保留通用问答。
    General,
    /// 梳理范围和验收标准。
    Analyst,
    /// 建立设计和接口约束。
    Architect,
    /// 实现或修复指定模块。
    Developer,
    /// 分析边界条件和测试判据。
    Tester,
}

/// 节点可以显式请求的材料，路径由项目服务确定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Material {
    /// 仅配置中的任务。
    Task,
    /// 已确认的需求。
    Requirements,
    /// 已冻结的设计。
    Design,
    /// 当前图内直接依赖的完整回复。
    Upstream,
}

/// 项目模板中的只读角色任务。工具、路径、环境变量与命令均不接受配置。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSpec {
    /// 本次运行固定的协议。
    pub provider: Provider,
    /// 生成角色指令的业务身份。
    pub role: Role,
    /// 人工填写的任务，最多 2048 字节。
    pub task: String,
    /// 发送前须逐次授权的附加材料。
    pub material: Material,
}

/// 已命中的节点。仅由领域层生成，不从 IPC 读取。
#[derive(Debug)]
pub struct Job {
    /// 当前运行图中的稳定标识。
    pub id: String,
    /// 需要作为正文传递的直接上游标识。
    pub sources: Vec<String>,
    /// 冻结的任务配置。
    pub spec: AgentSpec,
}
impl Provider {
    /// 原生授权和审计共用的程序名。
    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Gemini => "Gemini CLI",
        }
    }
    /// 唯一允许注入该模型进程的凭据名。
    pub fn key(self) -> &'static str {
        match self {
            Self::Codex => "OPENAI_API_KEY",
            Self::Claude => "ANTHROPIC_API_KEY",
            Self::Gemini => "GEMINI_API_KEY",
        }
    }
}

impl Role {
    /// 返回本机事件使用的稳定中文名称。
    pub fn name(self) -> &'static str {
        match self {
            Self::General => "通用助手",
            Self::Analyst => "需求分析师",
            Self::Architect => "架构师",
            Self::Developer => "开发工程师",
            Self::Tester => "测试工程师",
        }
    }

    /// 指定产出责任，确保每轮新上下文也有一致的工作约束。
    pub fn responsibility(self) -> &'static str {
        match self {
            Self::General => "直接回答任务，说明不确定的内容。",
            Self::Analyst => "列明功能与非功能范围、可测验收条件和未决问题，禁止代替用户确认。",
            Self::Architect => "明确模块责任、接口、失败路径和需求映射，核对跨模块约束。",
            Self::Developer => "严格按接口与用例实现，保留中文文档注释，不声称未经执行的结果。",
            Self::Tester => "独立推导正反例、边界、期望输出和退出码，指出未覆盖需求。",
        }
    }
}
