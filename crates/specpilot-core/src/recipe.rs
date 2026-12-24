//! 无副作用的流程图编译和条件求值。类型唯一，节点编号与界面排列顺序无关。
use crate::node::{AgentSpec, Job, Material};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// 稳定的节点身份，同时限定可调用的业务能力。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Kind {
    /// 入口源码非空。
    Source,
    /// 开发说明与使用指南齐全。
    Docs,
    /// 行为断言计划可解析。
    Cases,
    /// 项目为 Cargo 工程。
    Cargo,
    /// 每项编码任务有对应的源码标注。
    Trace,
    /// 图内独立编号的角色任务。
    Agent(u8),
    /// 继续原有受控执行。
    Execute,
    /// 主动拒绝本次执行。
    Block,
}

/// 多上游节点的汇合条件。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum When {
    /// 所有依赖检查均成功。
    Passed,
    /// 任一依赖返回失败。
    Failed,
    /// 所有依赖均有结果。
    Finished,
}

/// 节点以业务类型引用任意排列的前置检查。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// 同一张图内唯一。
    pub kind: Kind,
    /// 只在角色节点存在，旧图默认缺省。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentSpec>,
    /// 无序的直接上游。
    pub needs: Vec<Kind>,
    /// 无依赖时只允许默认条件。
    pub when: When,
}

/// 不可变的项目模板快照。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// 保存时是上版号，冻结时是实际版本。
    pub version: i64,
    /// 节点与边，不包含任何命令行。
    pub steps: Vec<Step>,
}

/// 一次预检的拓扑顺序和放行条件。
#[derive(Serialize, Debug)]
pub struct Route {
    /// 仅允许继续原有验证流程。
    pub allowed: bool,
    /// 已命中的角色任务仅供宿主派发，界面预演不接收材料。
    #[serde(skip)]
    pub jobs: Vec<Job>,
    /// 按依赖排列的每个结果，空值表示未命中条件。
    pub outcomes: Vec<(Kind, Option<bool>)>,
}
impl Default for Recipe {
    /// v0 保留原有入口检查，便于历史运行继续。
    fn default() -> Self {
        Self {
            version: 0,
            steps: vec![
                Step {
                    kind: Kind::Source,
                    agent: None,
                    needs: vec![],
                    when: When::Passed,
                },
                Step {
                    kind: Kind::Execute,
                    agent: None,
                    needs: vec![Kind::Source],
                    when: When::Passed,
                },
            ],
        }
    }
}
impl Recipe {
    /// 校验依赖并计算稳定拓扑顺序，允许界面先放出口后添检查。
    ///
    /// # Errors
    /// 拒绝重复节点、终点出边、孤立检查、环、悬空引用及无效出口。
    pub fn validate(&self) -> Result<Vec<&Step>, String> {
        use Kind::*;
        let kinds: BTreeSet<_> = self.steps.iter().map(|s| s.kind).collect();
        if self.version < 0 || kinds.len() != self.steps.len() || !kinds.contains(&Execute) {
            return Err("节点不能重复，必须保留执行出口。".into());
        }
        let mut used = BTreeSet::new();
        for s in &self.steps {
            match (s.kind, &s.agent) {
                (Agent(1..=8), Some(config)) => {
                    if config.task.trim().is_empty()
                        || config.task.len() > 2048
                        || config.task.contains('\0')
                    {
                        return Err("Agent 任务不能为空或超过 2048 字节。".into());
                    }
                    if config.material == Material::Upstream
                        && (s.needs.is_empty()
                            || s.when != When::Passed
                            || !s.needs.iter().all(|k| matches!(k, Agent(_))))
                    {
                        return Err(
                            "引用上游回复时须依赖至少一个 Agent 且仅在全部 Agent 通过时执行。"
                                .into(),
                        );
                    }
                }
                (Agent(_), _) | (_, Some(_)) => return Err("Agent 编号或配置无效。".into()),
                _ => {}
            }
            let deps: BTreeSet<_> = s.needs.iter().copied().collect();
            if deps.len() != s.needs.len()
                || !deps.is_subset(&kinds)
                || deps.contains(&Execute)
                || deps.contains(&Block)
            {
                return Err("依赖需要指向不同的检查节点。".into());
            }
            if deps.is_empty() && (s.when != When::Passed || matches!(s.kind, Execute | Block)) {
                return Err("出口和条件分支需要前置检查。".into());
            }
            used.extend(deps);
        }
        if kinds
            .difference(&used)
            .any(|k| !matches!(k, Execute | Block))
        {
            return Err("请将每个检查连接到后续节点。".into());
        }
        let mut sorted = Vec::new();
        let mut done = BTreeSet::new();
        while sorted.len() < kinds.len() {
            let next = self
                .steps
                .iter()
                .find(|s| !done.contains(&s.kind) && s.needs.iter().all(|k| done.contains(k)))
                .ok_or("存在循环依赖，请检查连线。")?;
            done.insert(next.kind);
            sorted.push(next);
        }
        // 穷举至多五个布尔检查，避免保存所有输入都会被阻断的图。
        if !(0..32).any(|bits| {
            route(&sorted, |k| {
                let Some(index) = [Source, Docs, Cases, Cargo, Trace]
                    .iter()
                    .position(|test| *test == k)
                else {
                    return false;
                };
                bits & (1 << index) != 0
            })
            .allowed
        }) {
            return Err("所有路径都被阻断，请检查出口条件。".into());
        }
        Ok(sorted)
    }
    /// 对固定输入按依赖执行检查，跳过的节点不产生检查事实。
    ///
    /// # Errors
    /// 图无效时不会调用外部检查函数。
    pub fn evaluate(&self, check: impl FnMut(Kind) -> bool) -> Result<Route, String> {
        let sorted = self.validate()?;
        let mut plan = route(&sorted, check);
        for (step, (_, result)) in sorted.iter().zip(&plan.outcomes) {
            if let Some(spec) = step.agent.as_ref().filter(|_| result.is_some()) {
                let sources = if spec.material == Material::Upstream {
                    step.needs.iter().map(|k| format!("{k:?}")).collect()
                } else {
                    vec![]
                };
                plan.jobs.push(Job {
                    id: format!("{:?}", step.kind),
                    sources,
                    spec: spec.clone(),
                });
            }
        }
        Ok(plan)
    }
}

/// 对已排序图求值。阻断优先，执行节点本身不在此启动程序。
fn route(steps: &[&Step], mut check: impl FnMut(Kind) -> bool) -> Route {
    let mut facts = BTreeMap::new();
    let mut outcomes = Vec::new();
    for step in steps {
        let hit = match step.when {
            When::Passed => step.needs.iter().all(|k| facts.get(k) == Some(&Some(true))),
            When::Failed => step
                .needs
                .iter()
                .any(|k| facts.get(k) == Some(&Some(false))),
            When::Finished => step
                .needs
                .iter()
                .all(|k| matches!(facts.get(k), Some(Some(_)))),
        };
        let result = hit.then(|| {
            matches!(step.kind, Kind::Execute | Kind::Block | Kind::Agent(_)) || check(step.kind)
        });
        facts.insert(step.kind, result);
        outcomes.push((step.kind, result));
    }
    Route {
        allowed: facts.get(&Kind::Execute) == Some(&Some(true))
            && facts.get(&Kind::Block) != Some(&Some(true)),
        outcomes,
        jobs: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 多依赖失败分支优先且不可经跳过节点间接放行，拒绝环与永不可达的出口。
    #[test]
    fn branches() {
        use Kind::*;
        use When::*;
        let mut r = Recipe::default();
        r.steps.push(Step {
            kind: Docs,
            agent: None,
            needs: vec![Source],
            when: Passed,
        });
        r.steps[1].needs = vec![Docs];
        r.steps[1].when = Finished;
        r.steps.push(Step {
            kind: Block,
            agent: None,
            needs: vec![Source, Docs],
            when: Failed,
        });
        assert!(r.evaluate(|_| true).unwrap().allowed);
        for failure in [Source, Docs] {
            assert!(!r.evaluate(|k| k != failure).unwrap().allowed);
        }
        r.steps[3].when = Finished;
        assert!(r.validate().is_err());
        r.steps[0].needs.push(Docs);
        assert!(r.validate().unwrap_err().contains("循环"));
        r.steps[0].needs = vec![Cargo];
        assert!(r.validate().is_err());
        r.steps.push(r.steps[0].clone());
        assert!(r.validate().is_err());
    }
}
