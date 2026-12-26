//! 内置节点的唯一目录。编译期包含数据，运行时只对外提供不可变定义和受控任务。
use crate::{
    limits::TASK_LIMIT,
    node::{Action, Material, Task},
    recipe::{Kind, Step, When},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::OnceLock};

/// 区分同一类配置与其执行方式。窗口只能显示已有类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Panel {
    /// 只读事实。
    Check,
    /// 只读角色调用。
    Agent,
    /// 本地固定命令。
    Command,
    /// 原生人工确认。
    Approval,
    /// 冻结的较早模板。
    Subflow,
    /// 无出边的流程出口。
    Exit,
}

/// 同类节点共用配置和权限，实例按图内身份区分。
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    /// 不含实例编号的中文标题。
    title: String,
    /// 搜索与分类使用的业务分区。
    category: String,
    /// 用户可见的材料范围。
    input: String,
    /// 用户可见的结果类型。
    output: String,
    /// 不产生实际授权的操作说明。
    permission: String,
    /// 按添加优先级排列的全部合法身份。
    kinds: Vec<Kind>,
    /// 面板与任务构造使用同一类型。
    panel: Panel,
    /// 首个槽位的编辑初值，保存时仍必须校验用户输入。
    prototype: Step,
}

/// 拒绝发布不一致的目录，避免用错误面板解释冻结配置。
const INVALID: &str = "内置节点目录异常，请检查安装包。";

/// 解码一次随程序分发的定义，检查重复身份和配置面板。
///
/// # Errors
/// 内置资源缺损、标识冲突或面板与已有协议不兼容时拒绝整个目录。
pub fn definitions() -> Result<&'static [Definition], String> {
    static ITEMS: OnceLock<Result<Vec<Definition>, String>> = OnceLock::new();
    ITEMS.get_or_init(load).as_deref().map_err(Clone::clone)
}

/// 仅从构建产物读取注册表，不扫描用户目录。
///
/// # Errors
/// 任一身份与 Rust 允许的配置类型不匹配时失败。
fn load() -> Result<Vec<Definition>, String> {
    let items: Vec<Definition> =
        serde_json::from_str(include_str!("registry.json")).map_err(|_| INVALID)?;
    let mut seen = BTreeSet::new();
    for item in &items {
        if item.kinds.first() != Some(&item.prototype.kind)
            || item.title.is_empty()
            || item.category.is_empty()
        {
            return Err(INVALID.into());
        }
        for kind in &item.kinds {
            let panel = match kind {
                Kind::Agent(_) => Panel::Agent,
                Kind::Command(_) => Panel::Command,
                Kind::Approval(_) => Panel::Approval,
                Kind::Subflow(_) => Panel::Subflow,
                Kind::Execute | Kind::Block => Panel::Exit,
                Kind::Source | Kind::Docs | Kind::Cases | Kind::Cargo | Kind::Trace => Panel::Check,
            };
            if !seen.insert(*kind) || item.panel != panel {
                return Err(INVALID.into());
            }
        }
    }
    Ok(items)
}

/// 按完整身份查找定义，禁止保留未注册的编号。
///
/// # Errors
/// 未登记的编号和损坏的目录均拒绝。
pub(crate) fn lookup(kind: Kind) -> Result<&'static Definition, String> {
    definitions()?
        .iter()
        .find(|entry| entry.kinds.contains(&kind))
        .ok_or_else(|| "节点类型或编号未注册。".into())
}

impl Step {
    /// 统一校验身份、版本引用、参数互斥和可发送材料，图结构由调用者负责。
    ///
    /// # Errors
    /// 拒绝不属于面板的配置、失效引用和未满足约束的任务。
    pub(crate) fn validate_config(&self, version: i64) -> Result<(), String> {
        let definition = lookup(self.kind)?;
        match (definition.panel, &self.agent, &self.action, self.subflow) {
            (Panel::Check | Panel::Exit, None, None, None) => Ok(()),
            (Panel::Command, None, Some(Action::Check | Action::Build | Action::Test), None) => {
                Ok(())
            }
            (Panel::Approval, None, Some(Action::Approval(question)), None)
                if !question.trim().is_empty() && crate::human_text(question) =>
            {
                Ok(())
            }
            (Panel::Approval, _, _, _) => {
                Err("审批问题不能为空或超过 256 KiB，除换行外不能含控制符。".into())
            }
            (Panel::Subflow, None, None, Some(v)) if v > 0 && v < version => Ok(()),
            (Panel::Subflow, _, _, _) => Err("子流程只可引用本项目已保存的较早版本。".into()),
            (Panel::Agent, Some(config), None, None) => {
                if config.task.trim().is_empty()
                    || config.task.len() > TASK_LIMIT
                    || config.task.contains('\0')
                {
                    return Err("Agent 任务不能为空或超过 256 KiB。".into());
                }
                if config.custom.is_none()
                    && config.material == Material::Upstream
                    && (self.needs.is_empty()
                        || self.when != When::Passed
                        || !self.needs.iter().all(|k| matches!(k, Kind::Agent(_))))
                {
                    return Err(
                        "引用上游回复时须依赖至少一个 Agent 且仅在全部 Agent 通过时执行。".into(),
                    );
                }
                Ok(())
            }
            _ => Err(format!("{}的配置与节点类型不匹配。", definition.title)),
        }
    }

    /// 从已通过整图校验的节点生成调度任务。检查、出口和子图由图本身求值。
    ///
    /// # Errors
    /// 未登记或缺失必要配置时中止计划，避免静默跳过需要授权的操作。
    pub(crate) fn task(&self) -> Result<Option<Task>, String> {
        let task = match lookup(self.kind)?.panel {
            Panel::Agent => Task::Agent(self.agent.clone().ok_or("缺少角色配置。")?),
            Panel::Command | Panel::Approval => {
                Task::Local(self.action.clone().ok_or("缺少操作配置。")?)
            }
            Panel::Check | Panel::Exit | Panel::Subflow => return Ok(None),
        };
        Ok(Some(task))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 逐个恢复可添加实例，补齐编辑初值后验证面板与派发方式一致。
    #[test]
    fn registered_contracts() {
        let definitions = definitions().unwrap();
        assert_eq!(definitions.len(), 11);
        let mut seen = BTreeSet::new();
        for item in definitions {
            for kind in &item.kinds {
                assert!(seen.insert(*kind));
                let mut step = item.prototype.clone();
                step.kind = *kind;
                if let Some(agent) = &mut step.agent {
                    agent.task = "检查".into()
                }
                if let Some(Action::Approval(question)) = &mut step.action {
                    *question = "同意？".into()
                }
                step.validate_config(2).unwrap();
                assert_eq!(
                    step.task().unwrap().is_some(),
                    matches!(item.panel, Panel::Command | Panel::Agent | Panel::Approval)
                );
            }
        }
        assert_eq!(seen.len(), 27);
        for kind in [
            Kind::Agent(0),
            Kind::Agent(9),
            Kind::Command(5),
            Kind::Subflow(5),
            Kind::Approval(5),
        ] {
            assert!(lookup(kind).is_err())
        }
    }

    /// 即便直接提交草稿，合法类型也不能携带其他面板的执行能力。
    #[test]
    fn refuse_mixed_config() {
        let mut step = lookup(Kind::Source).unwrap().prototype.clone();
        step.action = Some(Action::Build);
        assert!(step.validate_config(2).is_err());
        step.kind = Kind::Command(1);
        step.subflow = Some(1);
        assert!(step.validate_config(2).is_err());
    }

    /// 审批问题是单份人工文本：可换行分段、可长于旧的 1024 字节；空白、超限与控制符拒绝。
    #[test]
    fn approval_question_is_human_text() {
        let definition = definitions()
            .unwrap()
            .iter()
            .find(|item| item.panel == Panel::Approval)
            .unwrap();
        let mut step = definition.prototype.clone();
        let long = format!("第一段核对要点\n第二段：{}", "问".repeat(70_000));
        for (text, valid) in [
            (long, true),
            (" \n ".into(), false),
            ("带\t制表符".into(), false),
            ("a".repeat(TASK_LIMIT + 1), false),
        ] {
            step.action = Some(Action::Approval(text));
            assert_eq!(step.validate_config(2).is_ok(), valid);
        }
    }
}
