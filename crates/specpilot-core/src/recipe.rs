//! 无副作用的流程图编译和条件求值。类型唯一，节点编号与界面排列顺序无关。
use crate::node::{Action, AgentSpec, Batch, Job, Material};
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
    /// 固定模式的本机操作。
    Command(u8),
    /// 必须由用户当次确认的步骤。
    Approval(u8),
    /// 同图内可重复调用一个历史版本，按调用位置区分。
    Subflow(u8),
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
    /// 仅用于命令和审批，旧模板不包含此字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
    /// 项目内显式引用的已发布版本，不能内嵌图或指向路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subflow: Option<i64>,
    /// 无序的直接上游。
    pub needs: Vec<Kind>,
    /// 无依赖时只允许默认条件。
    pub when: When,
}

/// 旧模板不隐式增加并发请求或费用。
fn serial() -> u8 {
    1
}

/// 插入固定阶段出口之前的单次本机评审。配置不能更换阶段顺序或关闭门禁。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageReview {
    /// 评审所绑定的阶段材料。
    pub stage: crate::Stage,
    /// 与模板一起冻结的单行问题，不解释为可执行指令。
    pub question: String,
}

/// 不可变的项目模板快照。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// 保存时是上版号，冻结时是实际版本。
    pub version: i64,
    /// 用户可选的单行名称。身份只由版号决定，空名称保留旧记录的编码。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 当前实例内同时运行的最大角色任务数，范围 1 至 4。
    #[serde(default = "serial")]
    pub parallel: u8,
    /// 每个阶段最多一项。无评审的旧图维持原序列化结果和断点摘要。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<StageReview>,
    /// 节点与边，不包含任何命令行。
    pub steps: Vec<Step>,
}

/// 创建运行时冻结的全部子流程版本。重复引用只存一份定义。
pub type Library = BTreeMap<i64, Recipe>;

/// 一次预检的拓扑顺序和放行条件。
#[derive(Serialize, Debug)]
pub struct Route {
    /// 仅允许继续原有验证流程。
    pub allowed: bool,
    /// 已命中的任务仅供宿主派发，界面预演不接收材料。
    #[serde(skip)]
    pub jobs: Vec<Job>,
    /// 仅根图生成发送计划，不含提示正文。
    pub batches: Vec<Batch>,
    /// 命中的子流程按调用位置展示，包含引用号和各自的预演。
    pub children: Vec<(u8, i64, Route)>,
    /// 按依赖排列的每个结果，空值表示未命中条件。
    pub outcomes: Vec<(Kind, Option<bool>)>,
}
impl Default for Recipe {
    /// v0 保留原有入口检查，便于历史运行继续。
    fn default() -> Self {
        Self {
            version: 0,
            name: String::new(),
            parallel: serial(),
            reviews: Vec::new(),
            steps: vec![
                Step {
                    kind: Kind::Source,
                    agent: None,
                    action: None,
                    subflow: None,
                    needs: vec![],
                    when: When::Passed,
                },
                Step {
                    kind: Kind::Execute,
                    agent: None,
                    action: None,
                    subflow: None,
                    needs: vec![Kind::Source],
                    when: When::Passed,
                },
            ],
        }
    }
}
impl Recipe {
    /// 在根模板中按固定阶段查找附加问题。旧图没有额外停点。
    pub fn question(&self, stage: crate::Stage) -> Option<&str> {
        self.reviews
            .iter()
            .find(|item| item.stage == stage)
            .map(|item| item.question.as_str())
    }

    /// 校验依赖并计算稳定拓扑顺序，允许界面先放出口后添检查。
    ///
    /// # Errors
    /// 拒绝重复节点、终点出边、孤立检查、环、悬空引用及无效出口。
    pub fn validate(&self) -> Result<Vec<&Step>, String> {
        use Kind::*;
        if self.name.chars().count() > 80
            || self.name.chars().any(char::is_control)
            || self.name.trim() != self.name
        {
            return Err("模板名称须为单行，去除首尾空白后最多 80 个字符。".into());
        }
        if !(1..=4).contains(&self.parallel) {
            return Err("Agent 并发上限须在 1 至 4 之间。".into());
        }
        for (i, item) in self.reviews.iter().enumerate() {
            let question = &item.question;
            if self.reviews[..i]
                .iter()
                .any(|seen| seen.stage == item.stage)
            {
                return Err("每个阶段只能配置一次附加评审。".into());
            }
            if question.is_empty()
                || question.trim() != question
                || question.chars().count() > 160
                || question.chars().any(char::is_control)
            {
                return Err("评审问题须为 1 至 160 个字符的单行文字，首尾不能留空。".into());
            }
        }
        let kinds: BTreeSet<_> = self.steps.iter().map(|s| s.kind).collect();
        if self.version < 0 || kinds.len() != self.steps.len() || !kinds.contains(&Execute) {
            return Err("节点不能重复，必须保留执行出口。".into());
        }
        let mut used = BTreeSet::new();
        for s in &self.steps {
            s.validate_config(self.version)?;
            if let Some(instance) = s.agent.as_ref().and_then(|a| a.custom.as_deref()) {
                instance.verify(s, &self.steps)?;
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
                if matches!(k, Subflow(_)) {
                    return true;
                }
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
    /// 从项目级版本读取器收集引用闭包，重复引用仍按调用次数检查展开预算。
    ///
    /// # Errors
    /// 严格递减的版本关系、每层图结构、深度、节点总量或历史记录任一异常即拒绝。
    pub fn resolve(
        &self,
        mut fetch: impl FnMut(i64) -> Result<Recipe, String>,
    ) -> Result<Library, String> {
        let mut library = Library::new();
        let mut remaining = 64usize;
        let mut pending = vec![(self.clone(), 0)];
        while let Some((graph, depth)) = pending.pop() {
            if depth > 3 {
                return Err("子流程最多嵌套 3 层。".into());
            }
            remaining = remaining
                .checked_sub(graph.steps.len())
                .ok_or("流程展开不能超过 64 个节点。")?;
            graph.validate()?;
            if depth > 0 && !graph.reviews.is_empty() {
                return Err(
                    "含阶段评审的模板不能作为编译前子流程，请复制并移除评审后再引用。".into(),
                );
            }
            for version in graph.steps.iter().filter_map(|step| step.subflow) {
                if let std::collections::btree_map::Entry::Vacant(slot) = library.entry(version) {
                    let child = fetch(version)?;
                    if child.version != version {
                        return Err("子流程版本不匹配。".into());
                    }
                    slot.insert(child);
                }
                pending.push((library[&version].clone(), depth + 1));
            }
        }
        Ok(library)
    }

    /// 使用已冻结的版本集合和同一组本地事实生成执行计划。即使被跳过的子图也要先核对。
    ///
    /// # Errors
    /// 损坏的快照、悬空引用、深度或展开超限不允许生成部分计划。
    pub fn expand(
        &self,
        library: &Library,
        mut check: impl FnMut(Kind) -> bool,
    ) -> Result<Route, String> {
        let verified = self.resolve(|v| {
            library
                .get(&v)
                .cloned()
                .ok_or_else(|| format!("缺少冻结子流程 v{v}。"))
        })?;
        let mut plan = self.plan(&verified, "", &mut check)?;
        if plan.allowed {
            plan.batches = Batch::compile(&plan.jobs)?;
        }
        Ok(plan)
    }

    /// 为已验证的图计算本地条件。子出口只返回布尔值，所有可执行任务合并到根计划一次派发。
    ///
    /// # Errors
    /// 子图失效时不能将其解释为跳过。
    fn plan(
        &self,
        library: &Library,
        prefix: &str,
        check: &mut impl FnMut(Kind) -> bool,
    ) -> Result<Route, String> {
        let sorted = self.validate()?;
        let mut children = BTreeMap::new();
        for step in &sorted {
            if let (Kind::Subflow(slot), Some(version)) = (step.kind, step.subflow) {
                let path = format!("{prefix}子流程{slot}@v{version}/");
                let child = library[&version].plan(library, &path, check)?;
                children.insert(slot, (version, child));
            }
        }
        // 每个调用仅使用其独立结果。父图即便选择 Finished 也不能吞掉子图阻断。
        let mut plan = route(&sorted, |kind| match kind {
            Kind::Subflow(slot) => children[&slot].1.allowed,
            other => check(other),
        });
        let mut prior: BTreeMap<Kind, BTreeSet<String>> = BTreeMap::new();
        for (step, (_, result)) in sorted.iter().zip(&plan.outcomes) {
            // 纯检查不占用并发名额，仍要传递之前尚未实际执行的角色依赖。
            let mut upstream: BTreeSet<String> = step
                .needs
                .iter()
                .flat_map(|k| prior[k].iter().cloned())
                .collect();
            if result.is_none() {
                prior.insert(step.kind, upstream);
                continue;
            }
            if let Kind::Subflow(slot) = step.kind {
                let (version, mut child) = children.remove(&slot).ok_or("子流程缺失。")?;
                plan.allowed &= child.allowed;
                for job in &mut child.jobs {
                    job.after.extend(upstream.iter().cloned());
                }
                upstream.extend(child.jobs.iter().map(|job| job.id.clone()));
                plan.jobs.append(&mut child.jobs);
                plan.children.push((slot, version, child));
            }
            if let Some(task) = step.task()? {
                // 自定义任务只传递显式命名的回复，额外依赖仍参与调度顺序。
                let sources =
                    if let Some(instance) = step.agent.as_ref().and_then(|a| a.custom.as_deref()) {
                        instance
                            .bindings
                            .iter()
                            .map(|b| format!("{prefix}Agent({})", b.slot))
                            .collect()
                    } else if step
                        .agent
                        .as_ref()
                        .is_some_and(|spec| spec.material == Material::Upstream)
                    {
                        step.needs
                            .iter()
                            .map(|k| format!("{prefix}{k:?}"))
                            .collect()
                    } else {
                        vec![]
                    };
                let id = format!("{prefix}{:?}", step.kind);
                plan.jobs.push(Job {
                    id: id.clone(),
                    after: std::mem::take(&mut upstream),
                    limits: vec![],
                    sources,
                    task,
                });
                upstream.insert(id);
            }
            prior.insert(step.kind, upstream);
        }
        for job in &mut plan.jobs {
            job.limits.push((prefix.to_owned(), self.parallel));
        }
        Ok(plan)
    }
}

impl Route {
    /// 时间线记录实际命中的子流程及其检查路径，不含任务和回复正文。
    pub fn summary(&self) -> String {
        let mut line = format!("{:?}", self.outcomes);
        for (slot, version, child) in &self.children {
            line.push_str(&format!("\n子流程{slot}@v{version} [{}]", child.summary()));
        }
        line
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
            matches!(
                step.kind,
                Kind::Execute | Kind::Block | Kind::Agent(_) | Kind::Command(_) | Kind::Approval(_)
            ) || check(step.kind)
        });
        facts.insert(step.kind, result);
        outcomes.push((step.kind, result));
    }
    Route {
        allowed: facts.get(&Kind::Execute) == Some(&Some(true))
            && facts.get(&Kind::Block) != Some(&Some(true)),
        outcomes,
        jobs: vec![],
        batches: vec![],
        children: vec![],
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
            action: None,
            subflow: None,
            needs: vec![Source],
            when: Passed,
        });
        r.steps[1].needs = vec![Docs];
        r.steps[1].when = Finished;
        r.steps.push(Step {
            kind: Block,
            agent: None,
            action: None,
            subflow: None,
            needs: vec![Source, Docs],
            when: Failed,
        });
        assert!(r.expand(&Library::new(), |_| true).unwrap().allowed);
        for failure in [Source, Docs] {
            assert!(!r.expand(&Library::new(), |k| k != failure).unwrap().allowed);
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

#[cfg(test)]
mod subflow_tests {
    use super::*;
    /// 生成逐层引用的版本定义，重复调用便于覆盖展开上限。
    fn nested(v: i64, n: u8) -> Recipe {
        let mut graph = Recipe {
            version: v,
            ..Default::default()
        };
        if v > 1 {
            for i in 1..=n {
                let kind = Kind::Subflow(i);
                graph.steps.push(Step {
                    kind,
                    agent: None,
                    action: None,
                    subflow: Some(v - 1),
                    needs: vec![],
                    when: When::Passed,
                });
                graph.steps[1].needs.push(kind);
            }
        }
        graph
    }

    /// 不允许自引用、错版引用、丢失历史、过深嵌套或重复调用绕过总预算。
    #[test]
    fn bounded_resolution() {
        let mut root = nested(2, 1);
        assert!(root.expand(&Library::new(), |_| panic!()).is_err());
        assert!(root.resolve(|_| Ok(Recipe::default())).is_err());
        root.steps[2].subflow = Some(2);
        assert!(root.resolve(|_| panic!()).is_err());
        assert!(nested(4, 1).resolve(|v| Ok(nested(v, 1))).is_ok());
        assert!(nested(5, 1)
            .resolve(|v| Ok(nested(v, 1)))
            .unwrap_err()
            .contains("3 层"));
        assert!(nested(4, 4)
            .resolve(|v| Ok(nested(v, 4)))
            .unwrap_err()
            .contains("64"));
    }
}
