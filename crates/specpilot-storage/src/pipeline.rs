//! 个人工作台的Rust CLI 模板。所有阶段材料来自固定入口，真实执行证据不能从 IPC 导入。
use crate::{approval::evidence, manuscript::digest, operation::Ticket, project::ProjectStore};
use serde::{Deserialize, Serialize};
use specpilot_core::{
    flow::{Flow, Life, ObservationSet, Proof},
    limits::{ARGUMENT_LIMIT, CASE_LIMIT, EDIT_LIMIT, OUTPUT_LIMIT, PROJECT_LIMIT, TASK_LIMIT},
    repair::*,
    Stage,
};
use specpilot_executor::rust_runner::{Case, Expectation, RustRunner, Verification};
use specpilot_workspace::{artifact, publish, Documents, Source, FILES};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// 项目中的Rust 模板。报告只由宿主生成。
#[derive(Serialize)]
pub struct Pipeline {
    /// 当前运行冻结的流程修订。
    pub template: i64,
    /// 当前项目可用或待清除的断点，不含正文。
    pub recovery: Option<crate::resume::Recovery>,
    /// 当前运行创建时的主图，独立于模板编辑器。
    pub graph: specpilot_core::recipe::Recipe,
    /// 按固定版本查找子流程，界面以调用路径区分同版的多次使用。
    pub library: specpilot_core::recipe::Library,
    /// 仅预览，不授予启动权限。
    pub route: specpilot_core::recipe::Route,
    /// 起草操作回传的运行引用，不允许跨项目或跨模板提交。
    pub scope: specpilot_core::audit::RunRef,
    /// 本阶段允许自动交接的固定输出编号，空集合沿用逐份编辑。
    pub drafts: Vec<usize>,
    /// 当前研发版本。
    pub version: i64,
    /// 活动运行号。
    pub run: i64,
    /// 当前待处理阶段。
    pub stage: Stage,
    /// 预期执行或审批的工作区摘要。
    pub revision: String,
    /// 文件名列表，8 为主入口，其后是只读清单及其他模块。
    pub names: Vec<String>,
    /// 为空时使用单文件模式，否则显示已解析的 Cargo 包名。
    pub package: Option<String>,
    /// 按固定编号排列的原文。
    pub files: Vec<String>,
    /// 超过窗口可编辑上限的文件编号与字节数，按编号升序。原文在此处仍然完整，
    /// 由桌面宿主在送往窗口前清空，内部比较与发布不受影响。
    pub oversized: Vec<(usize, usize)>,
    /// 当前允许显式发布的编号。
    pub editable: Vec<usize>,
    /// 需要逐项确认的编码任务。
    pub tasks: BTreeSet<String>,
    /// 重放修复记录后的状态。
    pub repair: State,
    /// 本次是否执行行为测试。
    pub behavior: bool,
    /// 完整行为计划已通过，避免误重放候选。
    pub ready: bool,
}

impl Pipeline {
    /// 超过窗口可编辑上限的正文不送入窗口，避免整份装入文本框卡住界面。
    ///
    /// 清空后的文本无法通过发布校验（空正文被拒），不会被误写回磁盘；编译、验证和
    /// 交付照常使用磁盘上的完整内容。只在送往窗口之前调用，内部比较仍使用完整原文。
    pub fn withhold_oversized(&mut self) {
        for &(index, _) in &self.oversized {
            self.files[index] = String::new();
        }
    }
}

/// 用户只提交写入或执行所需的业务意图，具体程序和路径由模板固定。
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Publication {
    /// 工作区版本。
    pub revision: String,
    /// 固定文件编号。
    pub index: usize,
    /// 经过人工核对的正文。
    pub body: String,
}

/// 执行前人工核对内容，不能填写测试结果。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    /// 与授权窗口匹配的摘要。
    pub revision: String,
    /// 人工核实的编码任务，必须与冻结清单完全一致。
    pub tasks: BTreeSet<String>,
    /// 代码、工时与非功能需求审阅意见，最多一份单份文本（256 KiB）。
    pub note: String,
    /// 修复时必须提交的根因编号。
    pub cause: String,
    /// 仅本次授权允许写入有效回复，旧客户端默认关闭。
    #[serde(default)]
    pub keep: bool,
    /// 为空从头执行，Continue 复用完整结果，其他值必须命中冻结计划。
    pub resume: Option<String>,
}

/// 散列主入口或整个 Cargo 工程，修复记录只保存定长标识与版本前缀。
fn source_digest(source: &Source) -> String {
    match source {
        Source::Single(body) => digest(body),
        Source::Cargo { .. } => {
            let mut key = String::from("cargo-v1:");
            for (name, body) in source.entries() {
                key.push_str(&digest(name));
                key.push_str(&digest(body));
            }
            format!("cargo-v1:{}", digest(&key))
        }
    }
}

/// 单文件继续使用旧摘要，多文件增加独立标识与定长的名称和内容摘要。
pub(crate) fn candidate(docs: &Documents, source: &Source) -> String {
    let parts = docs
        .0
        .iter()
        .map(String::as_str)
        .map(digest)
        .chain([source_digest(source)])
        .collect::<String>();
    digest(&parts)
}

/// 只重放由宿主追加的记录。
///
/// # Errors
/// 记录损坏时禁止重置剩余轮次。
fn replay(flow: &Flow) -> Result<Repair, String> {
    let mut repair = Repair::default();
    for change in &flow.repairs {
        repair.apply(repair.state().version, change)?;
    }
    Ok(repair)
}

/// 固定读取八份文档与完整模板源码。危险目录和链接不能当成未创建。
///
/// # Errors
/// 文件不安全、超出预算或正在被替换时拒绝执行。
pub(crate) fn load(root: &Path) -> Result<(Documents, Source), String> {
    let mut docs = Documents::default();
    for (index, body) in docs.0.iter_mut().enumerate() {
        *body = artifact(root, index).map_err(|_| format!("无法安全读取 {}。", FILES[index]))?;
    }
    // 八份文档合计与工程快照共用同一预算：单份文件放开后，避免八份超大文档同时进入内存。
    if docs.0.iter().map(String::len).sum::<usize>() > PROJECT_LIMIT {
        return Err(format!(
            "八份文档合计超过 {} MiB。",
            PROJECT_LIMIT / 1024 / 1024
        ));
    }
    Ok((docs, Source::load(root)?))
}

/// 仅接受七列冻结用例。参数直接传给已编译程序，无命令行拆词。条数不设上限。
///
/// # Errors
/// 缺少用例、字段、JSON 格式、超时或参数预算不符合模板时阻塞执行。
pub(crate) fn cases(docs: &Documents) -> Result<Vec<Case>, String> {
    let rows = docs.plan_rows();
    if rows.is_empty() {
        return Err("至少需要一条冻结用例。".into());
    }
    let mut plan = Vec::new();
    for row in rows {
        if row.len() != 7 {
            return Err("用例必须为七列。".into());
        }
        let args: Vec<String> = serde_json::from_str(&row[4])
            .map_err(|_| format!("{} 第五列应为 JSON 字符串数组。", row[0]))?;
        let expected: Expectation = serde_json::from_str(&row[5])
            .map_err(|_| format!("{} 第六列须提供 stdout、exit 和 ms。", row[0]))?;
        // 条数不设上限，用例数量只决定整轮耗时。参数不再按个数限制，统一由命令行
        // 长度预算约束；超出时操作系统本身也无法启动程序，提前给出明确原因。
        // 耗时上限由用例自己声明，运行器的硬超时跟随声明值，不再固定 10 秒。
        if row[4].len() > ARGUMENT_LIMIT
            || args.iter().any(|s| s.contains('\0'))
            || expected.ms == 0
            || expected.ms > CASE_LIMIT
            || expected.stdout.len() > OUTPUT_LIMIT
        {
            return Err(format!(
                "{} 的参数或断言超出模板范围：参数列最多 {} KiB，每例耗时上限至多 {} 分钟，标准输出至多 {} MiB。",
                row[0],
                ARGUMENT_LIMIT / 1024,
                CASE_LIMIT / 60_000,
                OUTPUT_LIMIT / 1024 / 1024
            ));
        }
        plan.push(Case {
            id: row[0].clone(),
            args,
            expected,
        });
    }
    Ok(plan)
}

/// 真实回归结果只能进入当前冻结的缺陷组。重复根因和熔断均沿用领域状态机。
///
/// # Errors
/// 无新变更、缺少根因、重复结算和不完整复现均拒绝。
fn settle_repair(
    flow: &mut Flow,
    result: &Verification,
    id: &str,
    patch: &str,
    review: &Review,
    docs: &Documents,
) -> Result<State, String> {
    let mut repair = replay(flow)?;
    let state = repair.state();
    let failed: BTreeSet<_> = result
        .results
        .iter()
        .filter(|(_, (_, ok))| !*ok)
        .map(|(k, _)| k.clone())
        .collect();
    let cases = result.results.keys().cloned().collect::<BTreeSet<_>>();
    let change = if state.phase == Phase::Empty {
        if failed.is_empty() {
            return Ok(state.clone());
        }
        let mut defects = BTreeMap::new();
        for row in docs.plan_rows() {
            if failed.contains(&row[0]) {
                defects.insert(
                    row[0].clone(),
                    Defect {
                        requirement: row[1].clone(),
                        expected: digest(&row[5]),
                        actual: format!("{id}/{}", row[0]),
                        execution: id.into(),
                    },
                );
            }
        }
        flow.failed_source = patch.into();
        Change::Discover(Discovery { cases, defects })
    } else {
        let mut origins = BTreeSet::new();
        for event in &flow.repairs {
            match event {
                Change::Discover(d) => origins.extend(d.defects.keys().cloned()),
                Change::Retest(r) => origins.extend(
                    r.results
                        .iter()
                        .filter(|(_, v)| matches!(v, Observation::Fail(_)))
                        .map(|(k, _)| k.clone()),
                ),
                Change::Guide(_) => {}
            }
        }
        let round = repair.next_round().ok_or("修复已暂停，请核对新指引。")?;
        let mut results = BTreeMap::new();
        for name in &cases {
            let reference = format!("{id}/{name}");
            results.insert(
                name.clone(),
                if failed.contains(name) {
                    Observation::Fail(reference)
                } else {
                    Observation::Pass(reference)
                },
            );
        }
        Change::Retest(Regression {
            id: id.into(),
            checks: Some(format!("{id}/review")),
            results,
            oscillation: None,
            fix: Fix {
                cycle: state.cycle,
                round,
                cause: review.cause.trim().into(),
                strategy: digest(&review.note),
                patch: patch.into(),
                plan: flow.frozen.clone(),
                cases,
                reproductions: origins.into_iter().map(|k| (k.clone(), k)).collect(),
            },
        })
    };
    repair.apply(repair.state().version, &change)?;
    flow.repairs.push(change);
    Ok(repair.state().clone())
}

/// 生成契约要求的实际范围和断言报告。失败时禁止出现可交付结论。
fn report(docs: &Documents, result: &Verification, id: &str) -> String {
    let mut body = format!("# SpecPilot · {id}\n\n");
    for row in docs.plan_rows() {
        if let Some((reading, ok)) = result.results.get(&row[0]) {
            let verdict = if *ok { "PASS" } else { "FAIL" };
            body.push_str(&format!(
                "| {} | {} | {verdict} | 退出 {} · {} ms · stdout 摘要 {} |\n",
                row[0],
                row[1],
                reading.code,
                reading.ms,
                digest(&String::from_utf8_lossy(&reading.output))
            ));
        }
    }
    let verdict = if result.results.values().all(|(_, ok)| *ok) {
        "全部通过，可交付"
    } else {
        "存在失败"
    };
    body.push_str(&format!("\n- **结论**：{verdict}\n"));
    body
}

impl ProjectStore {
    /// 读取活动运行的当前模板。目录和运行校验都在项目独占锁内。
    ///
    /// # Errors
    /// 无活动运行、修复记录损坏或输入文件异常时阻塞。
    pub fn pipeline(&self, root: &Path) -> Result<Pipeline, String> {
        let (version, current) = self.head().map_err(|_| "运行库不可用。")?;
        let flow = current
            .filter(|f| f.status == Life::Active)
            .ok_or("请创建或恢复研发运行。")?;
        let (docs, source) = load(root)?;
        let mut editable = match flow.stage {
            Stage::Design => vec![0, 2, 3, 4],
            Stage::Implementation => vec![5, 7, 8],
            _ => vec![],
        };
        let tasks = docs.coding_tasks();
        let revision = candidate(&docs, &source);
        let route = crate::recipe::evaluate(&flow.recipe, &flow.library, &docs, &source)?;
        let recovery = self.recovery(&flow, &revision, &route, &docs)?;
        let mut files = Vec::from(docs.0);
        let mut names = Vec::from(FILES.map(str::to_owned));
        let package = source.package()?;
        for (name, body) in source.entries() {
            if flow.stage == Stage::Implementation && names.len() > 8 && source.editable(name) {
                editable.push(names.len());
            }
            names.push(name.to_owned());
            files.push(body.to_owned());
        }
        // 超大正文只在送往窗口时清空，这里及发布路径的比较都使用完整原文。
        let oversized = files
            .iter()
            .enumerate()
            .filter(|(_, body)| body.len() > EDIT_LIMIT)
            .map(|(index, body)| (index, body.len()))
            .collect();
        Ok(Pipeline {
            scope: self.audit.scope(&flow),
            drafts: specpilot_core::authoring::plan(
                flow.stage,
                matches!(source, Source::Single(_)),
            )
            .iter()
            .map(|s| s.index)
            .collect(),
            recovery,
            route,
            template: flow.recipe.version,
            graph: flow.recipe.clone(),
            library: flow.library.clone(),
            version,
            run: flow.run,
            stage: flow.stage,
            revision,
            names,
            package,
            files,
            oversized,
            editable,
            tasks,
            repair: replay(&flow)?.state().clone(),
            ready: flow.proof.as_ref().is_some_and(|p| !p.results.is_empty()),
            behavior: flow.run_behavior(),
        })
    }

    /// 只写当前阶段白名单中的一个文件，工作区版本漂移时拒绝。记录版本摘要。
    ///
    /// # Errors
    /// 非法入口、文件变化或落盘失败必须重新读取。
    pub fn publish_artifact(
        &mut self,
        root: &Path,
        ticket: Ticket,
        change: Publication,
    ) -> Result<(), String> {
        let key = self
            .pending(&ticket.command, ticket.expected, &("publish", &change))
            .map_err(|_| "版本已变化。")?;
        let Some(key) = key else { return Ok(()) };
        self.apply_set(root, ticket, key, vec![change])
    }

    /// 仅在熔断或提前暂停后记录新的非空人工指引。不得移除既有失败集合。
    ///
    /// # Errors
    /// 版本过期、指引重复或当前没有暂停时拒绝。
    pub fn guide_pipeline(&mut self, ticket: Ticket, text: String) -> Result<(), String> {
        let Some(key) = self
            .pending(&ticket.command, ticket.expected, &("guide", &text))
            .map_err(|_| "运行已变化。")?
        else {
            return Ok(());
        };
        let mut flow = self
            .head()
            .map_err(|_| "运行库不可用。")?
            .1
            .filter(|f| f.status == Life::Active)
            .ok_or("需要活动运行。")?;
        let mut repair = replay(&flow)?;
        let change = Change::Guide(text);
        repair.apply(repair.state().version, &change)?;
        flow.repairs.push(change);
        self.record(
            &ticket.command,
            ticket.expected,
            &key,
            &flow,
            "已记录人工新指引",
            self.audit
                .local(&flow, specpilot_core::audit::Action::Guidance),
        )
        .map_err(|_| "新指引保存失败。".into())
    }
}

/// 持锁期间的执行上下文，窗口只能提交业务意图。
pub struct RunContext<'a> {
    /// 经选择器核对的项目根。
    pub root: &'a Path,
    /// 与开始事件共用锁的存储服务。
    pub store: &'a ProjectStore,
    /// 由开始事件产生的实际序号。
    pub attempt: i64,
}

/// 取得授权后执行当前节点。只有通过范围复核的观测能成为审批证据。
///
/// # Errors
/// 上游漂移、缺少人工复核、取消、编译或环境错误时不签发证明。
pub fn execute(
    context: RunContext<'_>,
    flow: &mut Flow,
    review: Review,
    cancel: &AtomicBool,
    mut log: impl FnMut(&str),
    host: &impl crate::nodes::NodeHost,
) -> Result<String, String> {
    let RunContext {
        root,
        store,
        attempt,
    } = context;
    let (mut docs, source) = load(root)?;
    let e = evidence(flow, &docs);
    let gate = docs.evaluate(&e);
    if !matches!(flow.stage, Stage::Implementation | Stage::Test)
        || !gate.passed(3)
        || candidate(&docs, &source) != review.revision
    {
        return Err("阶段或冻结版本已变化，请重新核对需求和设计。".into());
    }
    if flow.proof.as_ref().is_some_and(|p| !p.results.is_empty()) {
        return Err("已有候选，请验收或退回。".into());
    }
    if flow.stage == Stage::Test
        && flow
            .proof
            .as_ref()
            .is_none_or(|p| p.revision != review.revision)
    {
        return Err("编码审阅后文件已变化，请退回重新核对。".into());
    }
    // 审阅意见先单独核对长度，超限时给出明确原因，不与其他缺项混成一句。
    if review.note.len() > TASK_LIMIT {
        return Err("技术审阅意见超过 256 KiB，请精简后重试。".into());
    }
    if review.note.trim().is_empty()
        || review.tasks != docs.coding_tasks()
        || review.tasks.is_empty()
        || [0, 5, 7].iter().any(|i| docs.0[*i].trim().is_empty())
        || source.entries()[0].1.trim().is_empty()
    {
        return Err("需要完整代码、约束、说明、README、编码任务确认与人工审阅意见。".into());
    }
    let patch = source_digest(&source);
    let repair = replay(flow)?;
    if !matches!(repair.state().phase, Phase::Ready | Phase::Empty) {
        return Err("当前修复已关闭或暂停，请检查阶段与指引。".into());
    }
    if repair.state().phase == Phase::Ready
        && (review.cause.trim().is_empty()
            || patch == flow.failed_source
            || flow
                .repairs
                .iter()
                .any(|c| matches!(c,Change::Retest(r) if r.fix.patch==patch)))
    {
        return Err("请先修改源码并填写本轮修复根因。".into());
    }
    // 新执行成功结算后旧评审失效。外层在失败时丢弃候选，不污染原快照。
    flow.reviewed = None;
    let behavior = flow.run_behavior();
    let plan = cases(&docs)?;
    let route = crate::recipe::evaluate(&flow.recipe, &flow.library, &docs, &source)?;
    let mut route_summary = format!("流程 v{} · 预演 {}", flow.recipe.version, route.summary());
    if host.debugging() {
        route_summary.push_str(" · 逐节点调试");
    }
    log(&route_summary);
    if !route.allowed {
        return Err(format!("流程检查阻断执行，{route_summary}"));
    }
    let mut resume = crate::resume::Resume::begin(store, flow, &review, &route, &docs)?;
    if let Some(target) = &review.resume {
        route_summary.push_str(&format!("\n断点恢复 · {target}"));
    }
    use crate::{
        node_logs::{Issue, Journal},
        nodes::NodeState,
    };
    let mut journal = Journal::begin(store, flow.run, attempt, &route)?;
    let dispatched = crate::nodes::dispatch(
        &route,
        &docs,
        cancel,
        host,
        (&mut route_summary, &mut journal),
        resume.as_mut(),
        (root, &source),
    );
    if let Err(reason) = dispatched {
        journal.finish("Execute", NodeState::Blocked)?;
        return Err(format!("{route_summary} · 中止 · {reason}"));
    }
    // 派发之后的所有失败都随本次节点摘要记账，工作区损坏也不丢失模型调用记录。
    let reload = || load(root).map_err(|reason| format!("{route_summary} · {reason}"));
    if host.debugging() {
        let text = format!(
            "编译与单测 · 行为用例 {} 项\n材料摘要 {}",
            if behavior { plan.len() } else { 0 },
            review.revision
        );
        if let Err(reason) = host.inspect("Execute", &text, cancel) {
            journal.finish("Execute", NodeState::Blocked)?;
            return Err(format!("{route_summary} · {reason}"));
        }
    }
    if cancel.load(Ordering::Acquire) {
        journal.finish("Execute", NodeState::Cancelled)?;
        return Err("已取消本轮验证。".into());
    }
    if (host.debugging() || !route.jobs.is_empty())
        && reload().as_ref().ok() != Some(&(docs.clone(), source.clone()))
    {
        journal.finish("Execute", NodeState::Blocked)?;
        return Err(format!("{route_summary} · 材料已变化，未编译。"));
    }
    if !host.state("Execute", NodeState::Running) {
        journal.finish("Execute", NodeState::Cancelled)?;
        return Err(format!("{route_summary} · 窗口已关闭。"));
    }
    let started = std::time::Instant::now();
    let row = journal.entry("Execute")?;
    let verified = RustRunner::verify_observed(
        &source,
        if behavior { &plan } else { &[] },
        cancel,
        log,
        &mut row.codes,
    );
    row.ms = Some(started.elapsed().as_millis() as u64);
    row.issue = Some(if verified.is_err() {
        Issue::Execution
    } else {
        Issue::Assertions
    });
    // 根节点只报告真实执行器结果，发布报告与阶段推进仍由后面的复核决定。
    let (status, diagnostic) = match &verified {
        _ if cancel.load(Ordering::Acquire) => (NodeState::Cancelled, "已取消".into()),
        Err(reason) => (NodeState::Failed, reason.clone()),
        Ok(result) => {
            let failed = result
                .results
                .iter()
                .filter(|(_, (_, ok))| !ok)
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>();
            let mut summary = format!(
                "编译和单测退出码 {:?} · {} 项行为断言",
                result.commands,
                result.results.len()
            );
            if failed.is_empty() {
                (NodeState::Succeeded, summary)
            } else {
                summary.push_str(&format!(" · 未通过 {}", failed.join("、")));
                (NodeState::Failed, summary)
            }
        }
    };
    journal.finish("Execute", status)?;
    if !host.detail("Execute", Some(started.elapsed()), &diagnostic)
        || !host.state("Execute", status)
    {
        cancel.store(true, Ordering::Release);
    }
    let result = verified.map_err(|reason| format!("{route_summary} · {reason}"))?;
    if cancel.load(Ordering::Acquire) || reload()? != (docs.clone(), source.clone()) {
        return Err(format!(
            "{route_summary} · 执行已取消或材料发生变化，结果未采用。"
        ));
    }
    // 行为失败也属于完整执行，后续只能通过缺陷修复流程继续。
    if resume.is_some() {
        store.delete_resume()?;
    }
    let id = format!("run-{}-attempt-{attempt}", flow.run);
    let mut summary = format!(
        "{route_summary}\n{id} · 编译和单测退出码 {:?}\n审阅意见 · {}",
        result.commands,
        review.note.trim()
    );
    if behavior {
        let state = settle_repair(flow, &result, &id, &patch, &review, &docs)
            .map_err(|reason| format!("{route_summary} · {reason}"))?;
        let body = report(&docs, &result, &id);
        publish(root, 6, &docs.0[6], &body)
            .map_err(|_| format!("{route_summary} · 报告写入失败，请重新核对。"))?;
        docs.0[6] = body;
        let phase = match state.phase {
            Phase::Empty => "未发现缺陷",
            Phase::Ready => "等待修复",
            Phase::Pending => "等待补跑",
            Phase::Paused => "修复已暂停",
            Phase::Tripped => "修复已熔断",
            Phase::Closed => "回归已通过",
        };
        summary.push_str(&format!(
            "\n{} 项行为断言 · {phase} · 本周期失败 {} 轮",
            result.results.len(),
            state.failures
        ));
        if !state.failed.is_empty() {
            flow.proof = None;
            flow.observations = Some(ObservationSet {
                revision: candidate(&docs, &source),
                execution: id,
                results: result
                    .results
                    .into_iter()
                    .map(|(k, (_, pass))| (k, pass))
                    .collect(),
            });
            flow.handoff = None;
            flow.stage = Stage::Implementation;
            return Ok(format!("{summary}\n待修复 {:?}", state.failed));
        }
        if flow.stage != Stage::Test {
            flow.handoff = None;
        }
        flow.stage = Stage::Test;
    }
    let revision = candidate(&docs, &source);
    if reload()? != (docs.clone(), source) {
        return Err(format!("{route_summary} · 候选版本发生变化，请重新核对。"));
    }
    flow.observations = None;
    flow.proof = Some(Proof {
        revision,
        execution: id,
        commands: result.commands,
        tasks: review.tasks,
        results: result
            .results
            .into_iter()
            .map(|(k, (_, v))| (k, v))
            .collect(),
        review: review.note,
    });
    Ok(format!(
        "{summary}\n请到阶段审批核对{}。",
        if behavior {
            "交付候选"
        } else {
            "编码结果"
        }
    ))
}
