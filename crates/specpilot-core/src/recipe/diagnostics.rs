//! 模板结构检查与合成事实推演。沿用正式编译和调度规则，只返回标识、文案和计数。
use super::{route, Kind, Recipe, Step, When};
use serde::Serialize;
use std::collections::BTreeSet;

/// 组合索引的低位对应首个检查，子图沿用相同的条件值。
const INPUTS: [Kind; 5] = [
    Kind::Source,
    Kind::Docs,
    Kind::Cases,
    Kind::Cargo,
    Kind::Trace,
];

/// 一条可供编辑器定位的问题。可读消息与操作提示均为纯文本。
#[derive(Debug, Serialize)]
pub struct Finding {
    /// 根图节点，图级问题为空。
    pub node: Option<Kind>,
    /// 与正式校验一致的失败原因，或推演未覆盖的条件。
    pub message: String,
    /// 可执行的修正建议，不含任务正文。
    pub hint: &'static str,
}

/// 单个假设输入下的根图命中列表，禁止把命中解释为节点已经执行。
#[derive(Debug, Serialize)]
pub struct Scenario {
    /// 所有条件和已命中子图共同决定的路由。
    pub allowed: bool,
    /// 按稳定拓扑顺序排列的根图命中节点。
    pub hits: Vec<Kind>,
    /// 可派发计划中的批次数，被阻断时为零。
    pub batches: usize,
}

/// 仅当所有组合推演完整时提供场景。此时列表中的发现均为建议。
#[derive(Debug, Serialize)]
pub struct Diagnosis {
    /// 结构错误或未命中建议。
    pub findings: Vec<Finding>,
    /// 固定的布尔输入顺序。
    pub inputs: [Kind; 5],
    /// 索引为五位输入掩码，空向量表示未完成推演。
    pub scenarios: Vec<Scenario>,
}

/// 从组合数字读取五个布尔事实。其他类型的结果由路由或已解析的子流程提供。
fn fact(bits: usize, kind: Kind) -> bool {
    INPUTS
        .iter()
        .position(|k| *k == kind)
        .is_some_and(|index| bits & (1 << index) != 0)
}

/// 按根节点及建议生成一项报告。子图内部的同名节点不能映射到根图。
fn issue(node: Option<Kind>, message: impl Into<String>, hint: &'static str) -> Finding {
    Finding {
        node,
        message: message.into(),
        hint,
    }
}

/// 在有界图中沿上游反查起点，只标记真正位于环中的节点，忽略下游被动等待者。
fn cyclic(steps: &[Step], start: &Step) -> bool {
    let mut stack = start.needs.clone();
    let mut visited = BTreeSet::new();
    while let Some(kind) = stack.pop() {
        if kind == start.kind {
            return true;
        }
        if visited.insert(kind) {
            if let Some(parent) = steps.iter().find(|s| s.kind == kind) {
                stack.extend(&parent.needs)
            }
        }
    }
    false
}

impl Recipe {
    /// 收集彼此独立的配置和连线错误，编译入口统一在此处校验，避免编辑器和执行器分歧。
    ///
    /// # Errors
    /// 返回非空问题列表。有结构错误的图不会进入拓扑求值。
    pub(super) fn compile(&self) -> Result<Vec<&Step>, Vec<Finding>> {
        use Kind::*;
        let mut errors = Vec::new();
        if self.name.chars().count() > 80
            || self.name.chars().any(char::is_control)
            || self.name.trim() != self.name
        {
            errors.push(issue(
                None,
                "模板名称须为单行，去除首尾空白后最多 80 个字符。",
                "缩短模板名称并移除控制字符。",
            ));
        }
        if !(1..=4).contains(&self.parallel) {
            errors.push(issue(
                None,
                "Agent 并发上限须在 1 至 4 之间。",
                "在模板工具栏调整并发数。",
            ));
        }
        if self.reviews.len() > 4
            || self.steps.len() > 64
            || self.steps.iter().any(|s| s.needs.len() > 64)
        {
            return Err(vec![issue(
                None,
                "模板超过四个阶段或 64 个节点的范围。",
                "移除重复评审、节点或依赖。",
            )]);
        }
        for (i, item) in self.reviews.iter().enumerate() {
            let question = &item.question;
            if self.reviews[..i]
                .iter()
                .any(|seen| seen.stage == item.stage)
            {
                errors.push(issue(
                    None,
                    "每个阶段只能配置一次附加评审。",
                    "合并该阶段的评审问题。",
                ));
            }
            if question.is_empty() || question.trim() != question || !crate::human_text(question) {
                errors.push(issue(
                    None,
                    "评审问题须为不超过 256 KiB 的文字，可换行分段，首尾不能留空。",
                    "请检查阶段卡片中的问题。",
                ));
            }
        }
        let kinds: BTreeSet<_> = self.steps.iter().map(|s| s.kind).collect();
        if self.version < 0 || kinds.len() != self.steps.len() || !kinds.contains(&Execute) {
            errors.push(issue(
                None,
                "节点不能重复，必须保留执行出口。",
                "请核对版本、节点编号和执行出口。",
            ));
        }
        let mut used = BTreeSet::new();
        for s in &self.steps {
            let node = Some(s.kind);
            if let Err(reason) = s.validate_config(self.version) {
                errors.push(issue(node, reason, "检查该节点的参数、材料或引用版本。"));
            } else if let Some(instance) = s.agent.as_ref().and_then(|a| a.custom.as_deref()) {
                if let Err(reason) = instance.verify(s, &self.steps) {
                    errors.push(issue(node, reason, "重新核对自定义节点参数并应用映射。"));
                }
            }
            let deps: BTreeSet<_> = s.needs.iter().copied().collect();
            if deps.len() != s.needs.len()
                || !deps.is_subset(&kinds)
                || deps.contains(&Execute)
                || deps.contains(&Block)
            {
                errors.push(issue(
                    node,
                    "依赖需要指向不同的检查节点。",
                    "移除重复、缺失或指向出口的依赖。",
                ));
            }
            if deps.is_empty() && (s.when != When::Passed || matches!(s.kind, Execute | Block)) {
                errors.push(issue(
                    node,
                    "出口和条件分支需要前置检查。",
                    "勾选上游依赖，普通起点可改用全部通过。",
                ));
            }
            used.extend(deps);
        }
        for step in &self.steps {
            if !matches!(step.kind, Execute | Block) && !used.contains(&step.kind) {
                errors.push(issue(
                    Some(step.kind),
                    "请将每个检查连接到后续节点。",
                    "在后续节点的依赖中勾选本节点，或移除本节点。",
                ));
            }
        }
        // 无效引用会使拓扑排序无法推进，须区别于真实环。正常图不增加逐节点查环成本。
        let mut sorted = Vec::new();
        let mut done = BTreeSet::new();
        while sorted.len() < kinds.len() {
            let Some(next) = self
                .steps
                .iter()
                .find(|s| !done.contains(&s.kind) && s.needs.iter().all(|k| done.contains(k)))
            else {
                for s in self
                    .steps
                    .iter()
                    .filter(|s| !done.contains(&s.kind) && cyclic(&self.steps, s))
                {
                    errors.push(issue(
                        Some(s.kind),
                        "存在循环依赖，请检查连线。",
                        "断开环内一条依赖，让流程可以从起点推进。",
                    ));
                }
                break;
            };
            done.insert(next.kind);
            sorted.push(next);
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        // 编译时尚未解析子图，沿用原有的子出口通过假设。完整推演另行按真实子图展开。
        if !(0..32).any(|bits| route(&sorted, |k| matches!(k, Subflow(_)) || fact(bits, k)).allowed)
        {
            return Err(vec![issue(
                Some(Execute),
                "所有路径都被阻断，请检查出口条件。",
                "检查执行和阻断出口是否同时命中，或上游条件是否互斥。",
            )]);
        }
        Ok(sorted)
    }

    /// 先收集根图错误，再通过项目只读回调解析子流程，逐一模拟五项事实。
    /// 任一子图或批次失败均返回诊断信息，不展示不完整的统计。
    pub fn diagnose(&self, fetch: impl FnMut(i64) -> Result<Recipe, String>) -> Diagnosis {
        let mut report = Diagnosis {
            inputs: INPUTS,
            findings: Vec::new(),
            scenarios: Vec::new(),
        };
        if let Err(errors) = self.compile() {
            report.findings = errors;
            return report;
        }
        let library = match self.resolve(fetch) {
            Ok(library) => library,
            Err(reason) => {
                report.findings.push(issue(
                    None,
                    reason,
                    "逐个查看引用的历史模板，核对嵌套深度和总节点数。",
                ));
                return report;
            }
        };
        let mut reached = BTreeSet::new();
        for bits in 0..32 {
            match self.planned(&library, |kind| fact(bits, kind)) {
                Ok(plan) => {
                    let hits: Vec<_> = plan
                        .outcomes
                        .into_iter()
                        .filter_map(|(k, value)| value.map(|_| k))
                        .collect();
                    reached.extend(hits.iter().copied());
                    report.scenarios.push(Scenario {
                        allowed: plan.allowed,
                        hits,
                        batches: plan.batches.len(),
                    });
                }
                Err(reason) => {
                    report.scenarios.clear();
                    report
                        .findings
                        .push(issue(None, reason, "请核对任务输入映射与并行依赖。"));
                    return report;
                }
            }
        }
        if !report.scenarios.iter().any(|s| s.allowed) {
            report.findings.push(issue(
                Some(Kind::Execute),
                "展开子流程后没有组合能够放行。",
                "检查父子流程条件是否可以同时满足。",
            ));
        }
        for step in &self.steps {
            if !reached.contains(&step.kind) {
                report.findings.push(issue(
                    Some(step.kind),
                    "32 种假设中均未命中。",
                    "检查上游条件和跳过路径是否符合预期。",
                ));
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::super::Library;
    use super::*;
    use Kind::*;

    /// 缺少上游、无效配置和孤立节点并列，保存错误与诊断首项必须一致。
    #[test]
    fn multiple_issues_match_validation() {
        let mut graph = Recipe::default();
        graph.steps[1].needs.clear();
        graph.steps.push(Step {
            kind: Approval(1),
            agent: None,
            action: None,
            subflow: None,
            needs: vec![],
            when: When::Passed,
        });
        let report = graph.diagnose(|_| panic!("错误根图不能读取历史"));
        assert!(report.scenarios.is_empty());
        assert_eq!(report.findings[0].message, graph.validate().unwrap_err());
        for kind in [Source, Execute, Approval(1)] {
            assert!(report
                .findings
                .iter()
                .any(|f| f.node == Some(kind) && !f.hint.is_empty()));
        }
    }

    /// 两节点成环时，依赖它们的执行出口没有参与循环，不能误标。
    #[test]
    fn cycle_members_only() {
        let mut graph = Recipe::default();
        graph.steps.push(Step {
            kind: Docs,
            needs: vec![Source],
            ..graph.steps[0].clone()
        });
        graph.steps[0].needs = vec![Docs];
        let report = graph.diagnose(|_| unreachable!());
        assert_eq!(
            report
                .findings
                .iter()
                .filter_map(|f| f.node)
                .collect::<Vec<_>>(),
            [Source, Docs]
        );
    }

    /// 阶段评审问题是单份人工文本：可换行分段、可长于旧的 160 个字符；首尾空白、
    /// 超限与控制符仍作为结构错误报出。
    #[test]
    fn stage_review_question_is_human_text() {
        let mut graph = Recipe::default();
        let long = format!("第一段问题\n第二段：{}", "问".repeat(70_000));
        graph.reviews = vec![crate::recipe::StageReview {
            stage: crate::Stage::Design,
            question: long,
        }];
        assert!(graph.validate().is_ok(), "{:?}", graph.validate().err());
        for bad in [
            "问题\n ".to_owned(),
            "带\t制表符".to_owned(),
            "a".repeat(crate::limits::TASK_LIMIT + 1),
        ] {
            graph.reviews[0].question = bad;
            assert!(graph.validate().unwrap_err().contains("评审问题"));
        }
    }

    /// 对照同一份子流程的真实展开结果，子图阻断不得因父出口选择全部已执行而被忽略。
    #[test]
    fn simulated_routes_match_expansion() {
        let mut root = Recipe {
            version: 2,
            ..Default::default()
        };
        let mut child = Recipe {
            version: 1,
            ..Default::default()
        };
        child.steps[0].kind = Docs;
        child.steps[1].needs = vec![Docs];
        root.steps.push(Step {
            kind: Subflow(1),
            subflow: Some(1),
            ..root.steps[0].clone()
        });
        root.steps[1].needs.push(Subflow(1));
        root.steps[1].when = When::Finished;
        let missing = root.diagnose(|_| Err("历史不可读".into()));
        assert!(missing.scenarios.is_empty());
        assert_eq!(missing.findings[0].message, "历史不可读");
        let report = root.diagnose(|_| Ok(child.clone()));
        let library = Library::from([(1, child)]);
        assert_eq!(report.scenarios.len(), 32);
        assert!(report.findings.is_empty());
        for (bits, s) in report.scenarios.iter().enumerate() {
            let plan = root.expand(&library, |k| fact(bits, k)).unwrap();
            assert_eq!(s.allowed, bits & 2 != 0);
            assert_eq!(s.allowed, plan.allowed);
            assert_eq!(s.batches, plan.batches.len());
            assert_eq!(
                s.hits,
                plan.outcomes
                    .into_iter()
                    .filter_map(|(k, v)| v.map(|_| k))
                    .collect::<Vec<_>>()
            );
        }
    }

    /// 两个独立受控命令仍须串行授权。推演只计计划批次，阻断组合没有待执行批次。
    #[test]
    fn exclusive_batches() {
        let mut graph = Recipe {
            parallel: 4,
            ..Default::default()
        };
        for slot in [1, 2] {
            let kind = Command(slot);
            graph.steps.push(Step {
                kind,
                action: Some(crate::node::Action::Check),
                needs: vec![Source],
                ..graph.steps[0].clone()
            });
            graph.steps[1].needs.push(kind);
        }
        let report = graph.diagnose(|_| unreachable!());
        assert_eq!(report.scenarios[0].batches, 0);
        assert_eq!(report.scenarios[31].batches, 2);
    }

    /// 子图与根图要求同一事实一真一假时，静态结构可保存，实际组合均被拦截。
    #[test]
    fn incompatible_conditions_are_advisory() {
        let mut root = Recipe {
            version: 2,
            ..Default::default()
        };
        let mut child = Recipe {
            version: 1,
            ..Default::default()
        };
        child.steps[1].when = When::Failed;
        root.steps.push(Step {
            kind: Subflow(1),
            subflow: Some(1),
            ..root.steps[0].clone()
        });
        root.steps[1].needs.push(Subflow(1));
        let report = root.diagnose(|_| Ok(child.clone()));
        assert!(root.validate().is_ok());
        assert_eq!(report.scenarios.len(), 32);
        assert!(report.scenarios.iter().all(|s| !s.allowed));
        assert!(report.findings.iter().any(|f| f.node == Some(Execute)));
    }
}
