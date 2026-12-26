//! 流程节点和独立角色任务共享的声明式配置。这里不查找或运行任何 CLI。
use crate::limits::TASK_LIMIT;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
    /// DeepSeek Harness 无人值守模式，经官方 npm 入口启动。
    DeepSeek,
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
    /// 人工填写的任务，最多 [`TASK_LIMIT`] 字节。
    pub task: String,
    /// 发送前须逐次授权的附加材料。
    pub material: Material,
    /// 仅自定义实例携带完整声明，缺省时保持既有序列化结果和证据摘要。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<Box<crate::custom::Instance>>,
}

/// 独占本机操作，不接受文件名、参数、环境变量或可执行路径。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// 编译器静态检查并将警告当成错误。
    Check,
    /// 只编译正式目标。
    Build,
    /// 实际构建并运行单测。
    Test,
    /// 每次在原生对话框显示待确认事项。
    Approval(String),
}

/// 已经校验且配置完整的计划任务，不从 IPC 直接接收。
#[derive(Debug)]
pub enum Task {
    /// 支持按配额并发的角色调用。
    Agent(AgentSpec),
    /// 在协调线程独占执行的任务。
    Local(Action),
}

/// 已命中的节点。仅由领域层生成，不从 IPC 读取。
#[derive(Debug)]
pub struct Job {
    /// 当前运行图中的稳定标识。
    pub id: String,
    /// 需要作为正文传递的直接上游标识。
    pub sources: Vec<String>,
    /// 所有必须先完成的任务节点，包括经纯检查和子流程传递的依赖。
    pub after: BTreeSet<String>,
    /// 从当前实例到根图的各级并发配额，空路径表示整次运行。
    pub limits: Vec<(String, u8)>,
    /// 同一任务只能由一种执行器完成。
    pub task: Task,
}
impl Provider {
    /// 原生授权和审计共用的程序名。
    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Gemini => "Gemini CLI",
            Self::DeepSeek => "DeepSeek Harness",
        }
    }
    /// 唯一允许注入该模型进程的凭据名。
    pub fn key(self) -> &'static str {
        match self {
            Self::Codex => "OPENAI_API_KEY",
            Self::Claude => "ANTHROPIC_API_KEY",
            Self::Gemini => "GEMINI_API_KEY",
            Self::DeepSeek => "DEEPSEEK_API_KEY",
        }
    }
    /// 环境变量缺失时只读复用的本机配置来源，授权框据此如实说明解析顺序。
    pub fn local_config(self) -> &'static str {
        match self {
            Self::Codex => "Codex/CC Switch",
            Self::Claude => "Claude Code/CC Switch",
            Self::Gemini => "Gemini CLI/CC Switch",
            Self::DeepSeek => "DeepSeek Harness",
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

/// 同时获得执行资格的节点集合。预演只暴露标识，顺序与窗口时序无关。
#[derive(Debug, Serialize)]
pub struct Batch {
    /// 任务路径，执行时只能回查本次计划。
    pub nodes: Vec<String>,
}

impl Batch {
    /// 按拓扑顺序从就绪节点选取当前批次。先前批次全部结束后才释放配额。
    ///
    /// # Errors
    /// 身份重复、依赖缺失或配额使调度无法推进时拒绝整张图。
    pub(crate) fn compile(jobs: &[Job]) -> Result<Vec<Self>, String> {
        let mut done = BTreeSet::new();
        let mut batches = Vec::new();
        while done.len() < jobs.len() {
            let mut used = BTreeMap::new();
            let mut nodes = Vec::new();
            for job in jobs {
                if done.contains(&job.id) || !job.after.is_subset(&done) {
                    continue;
                }
                // 独占节点不能与角色任务同批，也不越过排在前面的待授权角色。
                if matches!(job.task, Task::Local(_)) {
                    if nodes.is_empty() {
                        nodes.push(job.id.clone());
                    }
                    break;
                }
                if job
                    .limits
                    .iter()
                    .any(|(scope, limit)| used.get(scope).unwrap_or(&0) >= limit)
                {
                    continue;
                }
                for (scope, _) in &job.limits {
                    *used.entry(scope.clone()).or_insert(0u8) += 1;
                }
                nodes.push(job.id.clone());
            }
            if nodes.is_empty() {
                return Err("存在无法调度的任务依赖或并发限制。".into());
            }
            done.extend(nodes.iter().cloned());
            batches.push(Self { nodes });
        }
        Ok(batches)
    }
}

/// 项目自定义角色。基础角色决定已有权限与指令，名称仅供识别，提示词复制成可编辑任务。
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// 项目列表中的显示名称。
    pub name: String,
    /// 同一套受控 CLI 协议，禁止路径或额外参数。
    pub provider: Provider,
    /// 复用作者和知识适用范围。
    pub role: Role,
    /// 套用时完整复制，后续独立编辑。
    pub prompt: String,
}

impl Profile {
    /// 角色提示词套用后成为任务正文，因此与单份文本共用上限；同时禁止空内容和名称换行。
    ///
    /// # Errors
    /// 不合法时返回不包含原文的可显示提示。
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty()
            || self.name.len() > 80
            || self.name.chars().any(char::is_control)
        {
            return Err("角色名称须为非空单行，最多 80 字节。".into());
        }
        if self.prompt.trim().is_empty()
            || self.prompt.len() > TASK_LIMIT
            || self.prompt.contains('\0')
        {
            return Err("角色提示词不能为空，最多 256 KiB。".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod provider_tests {
    use super::Provider;

    /// 四种执行器的持久化名称保持稳定：历史任务按存档里的名称还原，授权框与凭据提示各取其名。
    #[test]
    fn providers_round_trip_with_names_and_keys() {
        for (json, name, key) in [
            ("\"Codex\"", "Codex", "OPENAI_API_KEY"),
            ("\"Claude\"", "Claude Code", "ANTHROPIC_API_KEY"),
            ("\"Gemini\"", "Gemini CLI", "GEMINI_API_KEY"),
            ("\"DeepSeek\"", "DeepSeek Harness", "DEEPSEEK_API_KEY"),
        ] {
            let provider: Provider = serde_json::from_str(json).unwrap();
            assert_eq!(provider.name(), name);
            assert_eq!(provider.key(), key);
            assert_eq!(serde_json::to_string(&provider).unwrap(), json);
        }
        assert!(serde_json::from_str::<Provider>("\"Unknown\"").is_err());
    }
}
