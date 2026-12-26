//! 在全新临时副本中跑真实编译、单测、断言、修复与验收。测试绝不改写样例原件。
use specpilot_core::{
    flow::{Control, Life},
    repair::Phase,
    Stage, Strategy,
};
use specpilot_storage::{
    approval::Vote,
    node_logs::Filter,
    nodes::{Invocation, NodeHost, NodeState},
    operation::Ticket,
    pipeline::{execute, Publication, Review, RunContext},
    project::ProjectStore,
    workflow::Request,
};
use specpilot_workspace::{artifact, publish};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

/// 准备完整级契约和真实源码，报告必须由运行器产生。
fn start_project(root: &Path, strategy: Strategy) -> ProjectStore {
    let example = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/rust-echo");
    for i in [0, 1, 2, 3, 4, 5, 7, 8] {
        publish(root, i, "", &artifact(&example, i).unwrap()).unwrap()
    }
    let mut store = ProjectStore::open(root, root).unwrap();
    store
        .workflow(
            Some(Request {
                command: "start".into(),
                expected: 0,
                control: Control::Create(strategy),
            }),
            None,
        )
        .unwrap();
    store
}

/// 无额外前置评审的运行可直接冻结样例设计。
fn prepare(root: &Path, strategy: Strategy) -> ProjectStore {
    let mut store = start_project(root, strategy);
    approve(root, &mut store);
    approve(root, &mut store);
    store
}

/// 明确审批当前读取的版本；若缺少门禁证据，直接报告完整问题清单。
fn approve(root: &Path, store: &mut ProjectStore) {
    let point = store.checkpoint(root, None).unwrap().unwrap();
    assert!(point.issues.is_empty(), "{:?}", point.issues);
    store
        .checkpoint(
            root,
            Some(Vote {
                review: None,
                scope: point.scope.clone(),
                accept: true,
                command: format!("vote-{}", point.version),
                expected: point.version,
                revision: point.revision,
                note: "测试用户核对当前输入和输出".into(),
            }),
        )
        .unwrap();
}

/// 测试只允许显式配置模拟服务，普通执行绝不连接真实模型。
#[derive(Default)]
struct FakeNodes {
    /// 是否请求逐节点真实派发。
    debug: bool,
    /// 记录调试通道的输入、成功输出与先后顺序。
    frames: std::sync::Mutex<Vec<(String, String)>>,
    /// 仅在调试暂停时改动源码，复核失败必须发生在授权之前。
    edit_on_pause: Option<PathBuf>,
    /// 记录原生确认顺序，拒绝时不能有后续调用。
    actions: std::sync::Mutex<Vec<String>>,
    /// 记录实际获准发送的提示，供核对交接来源。
    sent: std::sync::Mutex<Vec<String>>,
    /// 当前测试选择的断点策略。
    keep: bool,
    /// 继续或按指定任务重新执行。
    resume: Option<String>,
    /// 模拟登记之后、第二轮授权时宿主中断。
    interrupt: bool,
    /// 仅拒绝某个节点，其余任务正常返回。
    reject: Option<String>,
    /// 模拟用户拒绝本轮。
    deny: bool,
    /// 为映射测试区分不同上游的真实返回内容。
    distinguish: bool,
    /// 模拟无效或超限输出。
    reply: Option<String>,
    /// 在模型运行期间外部修改正式文件的临时目录。
    drift: Option<PathBuf>,
}
impl NodeHost for FakeNodes {
    type Permit = ();
    /// 只有调试相关回归改变派发策略。
    fn debugging(&self) -> bool {
        self.debug
    }
    /// 在派发前记录真实输入，可模拟外部编辑打断本轮。
    ///
    /// # Errors
    /// 夹具文件不可访问时测试失败。
    fn inspect(&self, id: &str, input: &str, _: &AtomicBool) -> Result<(), String> {
        self.frames.lock().unwrap().push((id.into(), input.into()));
        if let Some(root) = &self.edit_on_pause {
            let old = artifact(root, 8).unwrap();
            publish(root, 8, &old, &format!("{old}\n")).unwrap();
        }
        Ok(())
    }
    /// 只用于验证调试窗口可见的成功输出，不参与运行结论。
    fn result(&self, id: &str, text: &str) -> bool {
        self.frames
            .lock()
            .unwrap()
            .push((format!("out:{id}"), text.into()));
        true
    }
    /// 以测试用户确认临时目录内的固定命令，模拟拒绝和确认中材料漂移。
    ///
    /// # Errors
    /// 只要配置拒绝此标识，独占任务都应中止。
    fn decide(&self, id: &str, _action: &specpilot_core::node::Action) -> Result<(), String> {
        self.actions.lock().unwrap().push(id.into());
        if let Some(root) = &self.drift {
            let old = artifact(root, 8).unwrap();
            publish(root, 8, &old, &format!("{old}\n")).unwrap();
        }
        if self.reject.as_deref() == Some(id) {
            Err("拒绝审批".into())
        } else {
            Ok(())
        }
    }
    /// 测试授权由本例固定，拒绝后不得继续派发。
    ///
    /// # Errors
    /// 模拟用户拒绝。
    fn authorize(&self, call: &Invocation) -> Result<(), String> {
        if self.interrupt && call.id == "Agent(2)" {
            panic!("模拟宿主中断");
        }
        if self.deny || self.reject.as_ref() == Some(&call.id) {
            Err("拒绝".into())
        } else {
            Ok(())
        }
    }
    /// 只记录提示，返回不应进入审计的识别文本。
    ///
    /// # Errors
    /// 测试锁异常时返回错误。
    fn run(&self, _: (), call: Invocation, _: &AtomicBool) -> Result<String, String> {
        self.sent.lock().map_err(|_| "锁损坏")?.push(call.prompt);
        if let Some(root) = &self.drift {
            let old = artifact(root, 8).unwrap();
            publish(root, 8, &old, &format!("{old}\n")).unwrap();
        }
        if self.distinguish {
            return Ok(format!("私有回复-{}", call.id));
        }
        Ok(self.reply.clone().unwrap_or_else(|| "本轮私有答复".into()))
    }
}

/// 只用当前预期版本启动，保留编译诊断便于定位平台差异。
///
/// # Errors
/// 返回真实运行服务的失败原因。
fn verify(root: &Path, store: &mut ProjectStore, cancel: bool) -> Result<String, String> {
    verify_with(
        root,
        store,
        cancel,
        &FakeNodes {
            deny: true,
            ..Default::default()
        },
    )
}

/// 使用测试宿主运行实际编译，确保 Agent 条件无法取代真实命令。
///
/// # Errors
/// 节点或编译失败时沿用生产错误。
fn verify_with(
    root: &Path,
    store: &mut ProjectStore,
    cancel: bool,
    host: &FakeNodes,
) -> Result<String, String> {
    // 真实程序的首次启动和本机构建共享资源，避免并发测试互相挤占冻结用例的时延预算。
    // 锁只作用于测试进程，进入被测命令前取得，不改变产品的计时、用例或验收条件。
    static EXECUTION: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = EXECUTION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let p = store.pipeline(root)?;
    let review = Review {
        revision: p.revision,
        keep: host.keep,
        resume: host.resume.clone(),
        tasks: p.tasks,
        note: "核对两条行为路径与时延".into(),
        cause: "输出错误".into(),
    };
    store.operation_with_store(
        Ticket {
            command: format!("verify-{}", p.version),
            expected: p.version,
        },
        "测试",
        |flow, store| {
            execute(
                RunContext {
                    root,
                    store,
                    attempt: p.version + 1,
                },
                flow,
                review,
                &AtomicBool::new(cancel),
                |line| eprintln!("{line}"),
                host,
            )
        },
    )
}

/// 正常退出但错误输出必须产生缺陷。修复后重启仍可验收，代码漂移必须阻止旧审批。
#[test]
fn fail_repair_accept() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut store = prepare(root, Strategy::Automatic);
    let source = artifact(root, 8).unwrap();
    let wrong = source.replace("{value}", "bad{value}");
    publish(root, 8, &source, &wrong).unwrap();
    assert!(verify(root, &mut store, true).is_err());
    assert!(artifact(root, 6).unwrap().is_empty());
    verify(root, &mut store, false).unwrap();
    let p = store.pipeline(root).unwrap();
    assert_eq!(p.repair.phase, Phase::Ready);
    assert_eq!(p.stage, Stage::Implementation);
    assert!(artifact(root, 6).unwrap().contains("FAIL"));
    let failure = store.trace(root, None).unwrap();
    assert_eq!(failure.rows[0].cases["TC-1"], Some(false));
    assert_eq!(failure.rows[1].cases["TC-2"], Some(true));
    assert!(failure.execution.is_some());
    assert!(!store
        .checkpoint(root, None)
        .unwrap()
        .unwrap()
        .issues
        .is_empty());
    assert!(verify(root, &mut store, false).is_err());
    let p = store.pipeline(root).unwrap();
    store
        .publish_artifact(
            root,
            Ticket {
                expected: p.version,
                command: "fix".into(),
            },
            Publication {
                index: 8,
                revision: p.revision,
                body: source.clone(),
            },
        )
        .unwrap();
    verify(root, &mut store, false).unwrap();
    drop(store);
    let mut store = ProjectStore::open(root, root).unwrap();
    assert_eq!(store.pipeline(root).unwrap().repair.phase, Phase::Closed);
    let point = store.checkpoint(root, None).unwrap().unwrap();
    assert_eq!(point.stage, Stage::Test);
    assert!(point.issues.is_empty(), "{:?}", point.issues);
    publish(root, 8, &source, &wrong).unwrap();
    assert!(store
        .checkpoint(
            root,
            Some(Vote {
                review: None,
                scope: point.scope.clone(),
                accept: true,
                command: "late".into(),
                expected: point.version,
                revision: point.revision,
                note: "迟到".into()
            })
        )
        .is_err());
    publish(root, 8, &wrong, &source).unwrap();
    // 模拟正文归档写入失败。审批审计与交付状态必须一起回滚，允许以同一命令重试。
    let folder = std::fs::read_dir(root.join("projects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let db = rusqlite::Connection::open(folder.join("runs.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_archive BEFORE INSERT ON deliveries BEGIN SELECT RAISE(ABORT,'reject'); END;").unwrap();
    let point = store.checkpoint(root, None).unwrap().unwrap();
    assert!(store
        .checkpoint(
            root,
            Some(Vote {
                review: None,
                scope: point.scope,
                accept: true,
                command: format!("vote-{}", point.version),
                expected: point.version,
                revision: point.revision,
                note: "测试用户核对当前输入和输出".into()
            })
        )
        .is_err());
    assert_eq!(store.head().unwrap().0, point.version);
    assert!(store.delivery(point.version + 1).is_err());
    db.execute_batch("DROP TRIGGER reject_archive").unwrap();
    approve(root, &mut store);
    assert_eq!(store.head().unwrap().1.unwrap().status, Life::Delivered);
    // 同一次运行的失败观测和修复证明会重复出现在快照里，验收后仍只显示两个样本。
    let dashboard = store
        .dashboard(root, specpilot_storage::dashboard::Scope::All)
        .unwrap();
    assert_eq!((dashboard.runs, dashboard.delivered), (1, 1));
    assert_eq!(dashboard.current.unwrap().completed, 4);
    assert_eq!(dashboard.trend.len(), 2);
    assert!(dashboard.trend[0].failed > 0);
    assert_eq!(dashboard.trend[1].failed, 0);
    assert!(dashboard
        .timings
        .iter()
        .any(|group| group.kind == "根验证" && group.count >= 2));
    assert!(store.pipeline(root).is_err());
    let event = store.head().unwrap().0;
    publish(root, 8, &source, &wrong).unwrap();
    let live = store.trace(root, None).unwrap();
    assert!(live.execution.is_none());
    assert_eq!(live.rows[0].cases["TC-1"], None);
    let past = store.trace(root, Some(event)).unwrap();
    assert!(past.issues.is_empty());
    assert_eq!(past.rows[2].cases.len(), 2);
    assert_eq!(past.rows[0].cases["TC-1"], Some(true));
    assert!(past.rows[0].gaps.is_empty());
    assert!(store.trace(root, Some(event - 1)).is_err());
    let history = store.delivery(event).unwrap();
    assert!(history.contains(&source));
    assert!(!history.contains(&wrong));
    assert!(store.delivery(event - 1).is_err());
    db.execute(
        "UPDATE workflow SET audit=json_set(audit,'$.action.files[0].bytes',99999) WHERE seq=?",
        [event],
    )
    .unwrap();
    assert!(store.delivery(event).is_err());
}

/// 按最新显示的问题作答。重发同一份票不会代替正式批准或多记一次。
fn answer(root: &Path, store: &mut ProjectStore, stage: Stage, accept: bool) {
    let seen = store.checkpoint(root, None).unwrap().unwrap();
    assert_eq!(seen.stage, stage);
    assert!(seen.issues.is_empty(), "{:?}", seen.issues);
    assert!(seen.review.is_some());
    let vote = |question: Option<String>| {
        Some(Vote {
            review: question,
            scope: seen.scope.clone(),
            command: format!("review-{}", seen.version),
            expected: seen.version,
            accept,
            revision: seen.revision.clone(),
            note: "本次核对意见".into(),
        })
    };
    if accept {
        assert!(store.checkpoint(root, vote(None)).is_err());
    }
    assert!(store
        .checkpoint(root, vote(Some("其他问题".into())))
        .is_err());
    for _ in 0..2 {
        let next = store
            .checkpoint(root, vote(seen.review.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(next.version, seen.version + 1);
        assert_eq!(next.stage, stage);
        assert_eq!(next.review.is_none(), accept);
        assert!(store.delivery(next.version).is_err());
    }
}

/// 配置全部阶段并发布另一模板。真实单测与行为验证必须分开，附加问题不代替正式审批。
#[test]
fn stage_reviews_bind_frozen_inputs() {
    use specpilot_core::limits::TASK_LIMIT;
    use specpilot_core::recipe::{Recipe, StageReview};
    use Stage::*;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    // 问题可换行分段、可长于旧的 160 个字符，四个阶段全部照常保存与执行。
    let graph = Recipe {
        reviews: [Requirements, Design, Implementation, Test]
            .into_iter()
            .map(|stage| StageReview {
                stage,
                question: format!("{stage:?} 阶段是否兼容？\n第二段：{}", "字".repeat(200)),
            })
            .collect(),
        ..Default::default()
    };
    let invalid = [
        String::new(),
        " 空格".to_owned(),
        "空格 ".to_owned(),
        "带\t制表符".to_owned(),
        "a".repeat(TASK_LIMIT + 1),
    ];
    for invalid in invalid {
        let mut bad = graph.clone();
        bad.reviews[1].question = invalid;
        assert!(db.recipe(root, Some(bad), true).is_err());
    }
    let mut duplicate = graph.clone();
    duplicate.reviews.push(graph.reviews[0].clone());
    assert!(db.recipe(root, Some(duplicate), false).is_err());
    db.recipe(root, Some(graph), true).unwrap();
    assert!(db.recipe(root, Some(parent(1, 1)), true).is_err());
    drop(db);
    let mut store = start_project(root, Strategy::Automatic);
    store
        .recipe(
            root,
            Some(Recipe {
                version: 1,
                ..Default::default()
            }),
            true,
        )
        .unwrap();
    answer(root, &mut store, Requirements, true);
    approve(root, &mut store);
    answer(root, &mut store, Design, false);
    let original = artifact(root, 2).unwrap();
    let updated = format!("{original}\n");
    publish(root, 2, &original, &updated).unwrap();
    answer(root, &mut store, Design, true);
    drop(store);
    let mut store = ProjectStore::open(root, root).unwrap();
    let point = store.checkpoint(root, None).unwrap().unwrap();
    assert_eq!(point.scope.template, 1);
    assert!(point.review.is_none());
    publish(root, 2, &updated, &original).unwrap();
    answer(root, &mut store, Design, true);
    approve(root, &mut store);
    assert!(!store.pipeline(root).unwrap().behavior);
    verify(root, &mut store, false).unwrap();
    assert!(artifact(root, 6).unwrap().is_empty());
    answer(root, &mut store, Implementation, true);
    approve(root, &mut store);
    assert!(store.pipeline(root).unwrap().behavior);
    verify(root, &mut store, false).unwrap();
    answer(root, &mut store, Test, true);
    approve(root, &mut store);
    let timeline = store.workflow(None, None).unwrap();
    assert_eq!(timeline.current.unwrap().status, Life::Delivered);
    assert!(store.delivery(timeline.version).is_ok());
    let count = timeline
        .events
        .iter()
        .filter(|e| {
            matches!(
                e.audit.as_ref().unwrap().action,
                specpilot_core::audit::Action::Review { .. }
            )
        })
        .count();
    assert_eq!(count, 6);
}

/// 返回与所见运行和正式材料绑定的单次起草请求，不授予写盘权限。
fn draft_request(
    p: &specpilot_storage::pipeline::Pipeline,
) -> specpilot_storage::drafts::DraftRequest {
    specpilot_storage::drafts::DraftRequest {
        scope: p.scope.clone(),
        revision: p.revision.clone(),
        provider: specpilot_core::node::Provider::Codex,
    }
}

/// 使用固定作者回复验证正式文档与内存候选的边界，显式批准本组差异后才发布。
fn draft_and_publish(root: &Path, store: &mut ProjectStore, bodies: &[String], repair: bool) {
    let p = store.pipeline(root).unwrap();
    let mut approvals = Vec::new();
    // 逐份记录用户看到的精确材料，便于核对前轮到后轮的传递。
    let authorize = |_: &str, prompt: &str| {
        approvals.push(prompt.to_owned());
        Ok(())
    };
    let batch = store
        .draft_stage(
            root,
            Ticket {
                command: format!("draft-{}", p.version),
                expected: p.version,
            },
            draft_request(&p),
            &AtomicBool::new(false),
            authorize,
            |i, _| Ok(bodies[i - 1].clone()),
        )
        .unwrap();
    assert_eq!(approvals.len(), bodies.len());
    assert_eq!(batch.version, p.version + 2 * bodies.len() as i64);
    assert_eq!(store.pipeline(root).unwrap().files, p.files);
    if repair {
        assert!(approvals[0].contains("FAIL"));
    }
    let marker = if p.stage == Stage::Design {
        "本次架构约束"
    } else {
        "本次开发入口"
    };
    assert!(approvals[1].contains(marker));
    assert!(!batch.changes.is_empty());
    store
        .publish_set(
            root,
            Ticket {
                command: format!("apply-{}", batch.version),
                expected: batch.version,
            },
            batch.changes,
        )
        .unwrap();
}

/// 从确认需求开始验证设计、编码、失败归因、修复、真实回归和重启后签收副本。
#[test]
fn automatic_drafts_follow_contracts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut store = start_project(root, Strategy::Automatic);
    approve(root, &mut store);
    let design = store.pipeline(root).unwrap();
    assert_eq!(design.drafts, [0, 2, 3, 4]);
    let writes = [
        format!("{}\n本次架构约束", design.files[0]),
        format!("{}\n", design.files[2]),
        format!("{}\n", design.files[3]),
        format!("{}\n", design.files[4]),
    ];
    draft_and_publish(root, &mut store, &writes, false);
    approve(root, &mut store);
    // 模拟 Windows 检出的文件，要求逐轮候选和归档统一保留正式文件的 CRLF。
    let original = artifact(root, 8).unwrap();
    let windows = original.replace("\r\n", "\n").replace('\n', "\r\n");
    if windows != original {
        publish(root, 8, &original, &windows).unwrap()
    }
    let code = store.pipeline(root).unwrap();
    assert_eq!(code.drafts, [8, 5, 7]);
    let fixed = format!("{}\n// 本次开发入口\n", code.files[8]);
    let mut writes = [
        fixed.replace("{value}", "bad{value}"),
        format!("{}\n", code.files[5]),
        format!("{}\n", code.files[7]),
    ];
    draft_and_publish(root, &mut store, &writes, false);
    verify(root, &mut store, false).unwrap();
    assert_eq!(store.pipeline(root).unwrap().repair.phase, Phase::Ready);
    writes[0] = fixed;
    draft_and_publish(root, &mut store, &writes, true);
    verify(root, &mut store, false).unwrap();
    approve(root, &mut store);
    drop(store);
    let mut store = ProjectStore::open(root, root).unwrap();
    let timeline = store.workflow(None, None).unwrap();
    let expected = format!("{windows}\r\n// 本次开发入口\r\n");
    assert_eq!(artifact(root, 8).unwrap(), expected);
    assert!(store
        .delivery(timeline.version)
        .unwrap()
        .contains(&expected));
    assert_eq!(
        timeline
            .events
            .iter()
            .filter(|e| matches!(
                e.audit.as_ref().unwrap().actor,
                specpilot_core::audit::Actor::Agent { .. }
            ))
            .count(),
        10
    );
    assert!(timeline
        .events
        .iter()
        .all(|e| !e.detail.contains("本次开发入口")));
}

/// 逐轮拒绝、取消、回复超限、项目错配、失去上游和外部变更均不得交接半组材料。
#[test]
fn draft_interruptions_never_publish() {
    for scenario in [
        "deny",
        "cancel",
        "oversize",
        "foreign",
        "drift",
        "stale",
        "duplicate",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut store = prepare(root, Strategy::Automatic);
        let first = store.pipeline(root).unwrap();
        if scenario == "stale" {
            publish(root, 2, &first.files[2], "新设计").unwrap();
        }
        let p = store.pipeline(root).unwrap();
        let mut request = draft_request(&p);
        if scenario == "foreign" {
            request.scope.project.push('x');
        }
        let ticket = || Ticket {
            command: "draft".into(),
            expected: p.version,
        };
        let cancel = AtomicBool::new(false);
        let mut calls = 0;
        let mut prompts = 0;
        // 模拟确认窗口打开后正式说明被修改或用户拒绝第二次发送。
        let authorize = |_: &str, _: &str| {
            prompts += 1;
            if scenario == "deny" && prompts == 2 {
                return Err("拒绝".into());
            }
            if scenario == "drift" {
                publish(root, 5, &p.files[5], "其他窗口").unwrap();
            }
            Ok(())
        };
        // 取消后的进程尾部回复、超长交接和完整成功的回复必须分别处理。
        let execute = |_: usize, _: String| {
            calls += 1;
            if scenario == "cancel" {
                cancel.store(true, std::sync::atomic::Ordering::Release);
            }
            Ok(if scenario == "oversize" {
                "x".repeat(specpilot_core::limits::REPLY_LIMIT + 1)
            } else {
                "临时候选".into()
            })
        };
        let result = store.draft_stage(root, ticket(), request, &cancel, authorize, execute);
        if scenario == "duplicate" {
            assert!(result.is_ok());
            let latest = store.pipeline(root).unwrap();
            assert!(store
                .draft_stage(
                    root,
                    Ticket {
                        expected: latest.version,
                        ..ticket()
                    },
                    draft_request(&latest),
                    &cancel,
                    |_, _| panic!(),
                    |_, _| panic!()
                )
                .is_err());
        } else {
            assert!(result.is_err());
        }
        assert_eq!(
            calls,
            match scenario {
                "deny" | "cancel" | "oversize" => 1,
                "duplicate" => 3,
                _ => 0,
            }
        );
        assert_eq!(artifact(root, 8).unwrap(), p.files[8]);
        assert_eq!(store.head().unwrap().0, p.version + 2 * calls);
    }
}

/// 两次真实交付之间只修改 FR-1 的验收表述，旧证据只供对照，历史比较不依赖当前工作树。
#[test]
fn compare_deliveries_and_live_requirements() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut store = prepare(root, Strategy::Automatic);
    verify(root, &mut store, false).unwrap();
    approve(root, &mut store);
    let first = store.head().unwrap().0;
    let baseline = store.trace(root, Some(first)).unwrap();
    assert!(store
        .impact(root, None, Some(first), &baseline.revision)
        .is_err());
    let original = artifact(root, 1).unwrap();
    let updated = original.replace("输出首个参数并换行", "逐字输出首个参数并换行");
    specpilot_workspace::publish_requirement(root, &original, &updated).unwrap();
    assert!(store.impact(root, None, None, &baseline.revision).is_err());
    let current = store.trace(root, None).unwrap();
    assert!(current.execution.is_none());
    let live = store.impact(root, None, None, &current.revision).unwrap();
    assert_eq!(live.base, first);
    assert_eq!(live.files, ["docs/01-srs.md"]);
    assert_eq!(live.changes.len(), 1);
    let change = &live.changes[0];
    assert_eq!(change.requirement, "FR-1");
    assert!(change.after.as_ref().unwrap().contains("逐字"));
    let previous = change.previous.as_ref().unwrap();
    assert_eq!(previous.modules, ["M-1"]);
    assert!(previous.tasks.iter().any(|id| id == "T1"));
    assert!(previous.code[0].contains("src/main.rs"));
    assert_eq!(previous.cases["TC-1"], None);
    store
        .workflow(
            Some(Request {
                command: "second".into(),
                expected: first,
                control: Control::Create(Strategy::Automatic),
            }),
            None,
        )
        .unwrap();
    approve(root, &mut store);
    approve(root, &mut store);
    assert!(store.head().unwrap().1.unwrap().proof.is_none());
    verify(root, &mut store, false).unwrap();
    approve(root, &mut store);
    let second = store.head().unwrap().0;
    let target = store.trace(root, Some(second)).unwrap();
    assert_ne!(baseline.execution, target.execution);
    specpilot_workspace::publish_requirement(root, &updated, "工作区再次修改").unwrap();
    let impact = store
        .impact(root, None, Some(second), &target.revision)
        .unwrap();
    assert_eq!(impact.base, first);
    assert!(impact.files.contains(&"docs/06-test-report.md".into()));
    assert_eq!(impact.changes[0].after, live.changes[0].after);
    assert!(store
        .impact(root, Some(second), Some(first), &baseline.revision)
        .is_err());
    assert!(store
        .impact(root, Some(first - 1), Some(second), &target.revision)
        .is_err());
    assert_eq!(store.head().unwrap().0, second);
}

/// 两种非自动策略在编码后等待，进入测试仍必须跑冻结用例才能签收。
#[test]
fn manual_boundaries() {
    for strategy in [Strategy::StageReview, Strategy::SingleStep] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut store = prepare(root, strategy);
        verify(root, &mut store, false).unwrap();
        assert_eq!(store.pipeline(root).unwrap().stage, Stage::Implementation);
        assert!(artifact(root, 6).unwrap().is_empty());
        approve(root, &mut store);
        assert!(!store
            .checkpoint(root, None)
            .unwrap()
            .unwrap()
            .issues
            .is_empty());
        verify(root, &mut store, false).unwrap();
        approve(root, &mut store);
        assert_eq!(store.head().unwrap().1.unwrap().status, Life::Delivered);
    }
}

/// 拆分真实模块和集成测试。失败或忽略测试阻断签发，验收覆盖全部路径和内容。
#[test]
fn cargo_module_delivery() {
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut store = prepare(root, Strategy::Automatic);
    let manifest = "[package]\nname='echo-tool'\nedition='2021'\nversion='0.1.0'\n[dependencies]\n";
    fs::write(root.join("Cargo.toml"), manifest).unwrap();
    let original = artifact(root, 8).unwrap();
    let (helper, main) = original.split_once("/// 回显参数").unwrap();
    let helper = helper.split_once("/// 提取").unwrap().1;
    let module = format!("/// 提取{}", helper.replace("fn first", "pub fn first"));
    fs::create_dir(root.join("src/parser")).unwrap();
    fs::write(root.join("src/parser/mod.rs"), &module).unwrap();
    fs::write(
        root.join("src/main.rs"),
        format!("mod parser;\nuse parser::first;\nuse std::process::ExitCode;\n/// 回显参数{main}"),
    )
    .unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    let integration = root.join("tests/smoke.rs");
    fs::write(
        &integration,
        "/// 禁止忽略测试。\n#[test] #[ignore] fn smoke() {}",
    )
    .unwrap();
    assert!(verify(root, &mut store, false)
        .unwrap_err()
        .contains("单测"));
    fs::write(
        &integration,
        "/// 核对测试入口。\n#[test] fn smoke() { assert_eq!(2+2,4); }",
    )
    .unwrap();
    let p = store.pipeline(root).unwrap();
    assert_eq!(p.package.as_deref(), Some("echo-tool"));
    assert_eq!(p.names[9], "Cargo.toml");
    assert!(!p.editable.contains(&9));
    assert_eq!(p.names[10], "src/parser/mod.rs");
    store
        .publish_artifact(
            root,
            Ticket {
                command: "module".into(),
                expected: p.version,
            },
            Publication {
                index: 10,
                body: format!("{module}\n"),
                revision: p.revision,
            },
        )
        .unwrap();
    verify(root, &mut store, false).unwrap();
    assert!(!root.join("target").exists());
    assert!(!root.join("Cargo.lock").exists());
    fs::write(root.join("src/parser/mod.rs"), &module).unwrap();
    assert!(!store
        .checkpoint(root, None)
        .unwrap()
        .unwrap()
        .issues
        .is_empty());
    fs::write(root.join("src/parser/mod.rs"), format!("{module}\n")).unwrap();
    approve(root, &mut store);
    fs::remove_dir_all(root.join("src")).unwrap();
    let history = store.trace(root, Some(store.head().unwrap().0)).unwrap();
    assert_eq!(history.rows.len(), 3);
    assert!(history.execution.is_some());
    let delivered = store.delivery(store.head().unwrap().0).unwrap();
    assert!(delivered.contains("src/parser/mod.rs"));
    assert!(delivered.contains("tests/smoke.rs"));
    assert!(delivered.contains(manifest));
}

/// 重复编号、越权和漂移均在首份写出前拒绝，成功发布只占一个事件并可验收归档。
#[test]
fn batch_delivery() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut store = prepare(root, Strategy::Automatic);
    let p = store.pipeline(root).unwrap();
    let ticket = || Ticket {
        command: "batch".into(),
        expected: p.version,
    };
    let files = |index| {
        [7, index]
            .into_iter()
            .map(|i| Publication {
                index: i,
                revision: p.revision.clone(),
                body: format!("{}\n", p.files[i]),
            })
            .collect()
    };
    for index in [7, 6, 1] {
        assert!(store.publish_set(root, ticket(), files(index)).is_err());
    }
    publish(root, 5, &p.files[5], "外部编辑").unwrap();
    assert!(store.publish_set(root, ticket(), files(8)).is_err());
    assert_eq!(artifact(root, 7).unwrap(), p.files[7]);
    publish(root, 5, "外部编辑", &p.files[5]).unwrap();
    for _ in 0..2 {
        store.publish_set(root, ticket(), files(8)).unwrap()
    }
    assert_eq!(store.head().unwrap().0, p.version + 1);
    let timeline = store.workflow(None, None).unwrap();
    assert!(matches!(&timeline.events[0].audit.as_ref().unwrap().action,
        specpilot_core::audit::Action::Publication{files} if files.len()==2 && files[0].name=="README.md" && files[1].name=="src/main.rs"));
    verify(root, &mut store, false).unwrap();
    let point = store.checkpoint(root, None).unwrap().unwrap();
    approve(root, &mut store);
    let timeline = store.workflow(None, None).unwrap();
    let audit = timeline.events[0].audit.as_ref().unwrap();
    assert_eq!(audit.stage, Stage::Test);
    assert!(
        matches!(&audit.action,specpilot_core::audit::Action::Decision{files,accept:true,..} if files==&point.files && files.len()==9)
    );
    let settled = timeline.events[1].audit.as_ref().unwrap();
    assert_eq!(settled.stage, Stage::Implementation);
    assert_eq!(settled.actor, specpilot_core::audit::Actor::Runtime);
    let delivery = store.delivery(store.head().unwrap().0).unwrap();
    for i in [7, 8] {
        assert!(delivery.contains(&format!("{}\n", p.files[i])))
    }
}

/// 虚拟根的 CLI 依赖本地库。库测试失败必须拦截，修复后交付包含全部成员和追踪位置。
#[test]
fn workspace_delivery() {
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut store = prepare(root, Strategy::Automatic);
    let readme = artifact(root, 7).unwrap();
    let original = artifact(root, 8).unwrap();
    let (helper, main) = original.split_once("/// 回显参数").unwrap();
    let helper = helper
        .split_once("// specpilot:")
        .unwrap()
        .1
        .replace("fn first", "pub fn first");
    fs::create_dir_all(root.join("apps/tool/src")).unwrap();
    fs::create_dir_all(root.join("crates/parser/src")).unwrap();
    fs::remove_file(root.join("src/main.rs")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers=['apps/tool','crates/parser']\nresolver='2'",
    )
    .unwrap();
    fs::write(root.join("apps/tool/Cargo.toml"),"[package]\nname='echo-cli'\nversion='0.1.0'\nedition='2021'\n[dependencies]\nparser={path='../../crates/parser'}").unwrap();
    fs::write(
        root.join("crates/parser/Cargo.toml"),
        "[package]\nname='parser'\nversion='0.1.0'\nedition='2024'",
    )
    .unwrap();
    fs::write(
        root.join("apps/tool/src/main.rs"),
        format!("use parser::first;\nuse std::process::ExitCode;\n/// 回显参数{main}"),
    )
    .unwrap();
    let library = "crates/parser/src/lib.rs";
    let bad=format!("// specpilot:{helper}\n/// 缺参行为校验。\n#[test] fn missing() {{ assert!(first(std::iter::empty()).is_some()); }}");
    fs::write(root.join(library), &bad).unwrap();
    let reason = verify(root, &mut store, false).unwrap_err();
    assert!(reason.contains("单测"), "{reason}");
    let p = store.pipeline(root).unwrap();
    assert_eq!(p.names[8], "apps/tool/src/main.rs");
    assert_eq!(p.package.as_deref(), Some("echo-cli"));
    assert!(!p.editable.iter().any(|i| p.names[*i].ends_with(".toml")));
    let index = p.names.iter().position(|n| n == library).unwrap();
    let good = bad.replace("is_some()", "is_none()");
    let files = [(index, good.clone()), (7, format!("{readme}\n成员说明"))]
        .into_iter()
        .map(|(index, body)| Publication {
            index,
            body,
            revision: p.revision.clone(),
        })
        .collect();
    store
        .publish_set(
            root,
            Ticket {
                command: "workspace".into(),
                expected: p.version,
            },
            files,
        )
        .unwrap();
    verify(root, &mut store, false).unwrap();
    fs::write(root.join(library), &bad).unwrap();
    assert!(!store
        .checkpoint(root, None)
        .unwrap()
        .unwrap()
        .issues
        .is_empty());
    fs::write(root.join(library), good).unwrap();
    approve(root, &mut store);
    let seq = store.head().unwrap().0;
    fs::remove_file(root.join(library)).unwrap();
    assert!(store.delivery(seq).unwrap().contains(library));
    let trace = store.trace(root, Some(seq)).unwrap();
    assert!(trace.rows[0].code.iter().any(|line| line.contains(library)));
    assert!(!root.join("target").exists() && !root.join("Cargo.lock").exists());
}

/// 变更集不再限制每组份数：四十个模块文件一次发布并整组复核，编译与单测照常通过。
#[test]
fn large_changeset() {
    use std::fs;
    const MODULES: usize = 40;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut store = prepare(root, Strategy::Automatic);
    let original = artifact(root, 8).unwrap();
    let (helper, main) = original.split_once("/// 回显参数").unwrap();
    let helper = helper
        .split_once("// specpilot:")
        .unwrap()
        .1
        .replace("fn first", "pub fn first");
    fs::create_dir_all(root.join("apps/tool/src")).unwrap();
    fs::create_dir_all(root.join("crates/parser/src")).unwrap();
    fs::remove_file(root.join("src/main.rs")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers=['apps/tool','crates/parser']\nresolver='2'",
    )
    .unwrap();
    fs::write(root.join("apps/tool/Cargo.toml"),"[package]\nname='echo-cli'\nversion='0.1.0'\nedition='2021'\n[dependencies]\nparser={path='../../crates/parser'}").unwrap();
    fs::write(
        root.join("crates/parser/Cargo.toml"),
        "[package]\nname='parser'\nversion='0.1.0'\nedition='2024'",
    )
    .unwrap();
    fs::write(
        root.join("apps/tool/src/main.rs"),
        format!("use parser::first;\nuse std::process::ExitCode;\n/// 回显参数{main}"),
    )
    .unwrap();
    let mut library = format!(
        "// specpilot:{helper}\n/// 缺参行为校验。\n#[test] fn missing() {{ assert!(first(std::iter::empty()).is_none()); }}\n"
    );
    for i in 0..MODULES {
        library.push_str(&format!("pub mod m{i};\n"));
        fs::write(
            root.join(format!("crates/parser/src/m{i}.rs")),
            format!("pub fn value() -> usize {{ {i} }}"),
        )
        .unwrap();
    }
    fs::write(root.join("crates/parser/src/lib.rs"), &library).unwrap();
    // 源码只在实现阶段可编辑，因此在执行验证之前整组发布。
    let p = store.pipeline(root).unwrap();
    // 八份文档加四十五个工程文件：三份清单、主入口、库入口和四十个模块。
    assert_eq!(p.names.len(), 8 + 45);
    let files = (0..MODULES)
        .map(|i| {
            let name = format!("crates/parser/src/m{i}.rs");
            let index = p.names.iter().position(|n| *n == name).unwrap();
            assert!(p.editable.contains(&index));
            Publication {
                index,
                body: format!("pub fn value() -> usize {{ {i} + 1 }}"),
                revision: p.revision.clone(),
            }
        })
        .collect();
    store
        .publish_set(
            root,
            Ticket {
                command: "modules".into(),
                expected: p.version,
            },
            files,
        )
        .unwrap();
    assert!(fs::read_to_string(root.join("crates/parser/src/m7.rs"))
        .unwrap()
        .ends_with("7 + 1 }"));
    verify(root, &mut store, false).unwrap();
}

/// 大文件可以导入：超过旧 1 MiB 上限的模块照常载入并参与编译与单测；超过窗口可编辑上限的
/// 只报告编号与字节数，送往窗口前清空。清空后的正文不能发布，磁盘上的完整内容保持不变。
#[test]
fn large_files_are_imported() {
    use specpilot_core::limits::EDIT_LIMIT;
    use std::fs;
    const MODULES: usize = 12;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut store = prepare(root, Strategy::Automatic);
    let original = artifact(root, 8).unwrap();
    let (helper, main) = original.split_once("/// 回显参数").unwrap();
    let helper = helper
        .split_once("// specpilot:")
        .unwrap()
        .1
        .replace("fn first", "pub fn first");
    fs::create_dir_all(root.join("apps/tool/src")).unwrap();
    fs::create_dir_all(root.join("crates/parser/src")).unwrap();
    fs::remove_file(root.join("src/main.rs")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers=['apps/tool','crates/parser']\nresolver='2'",
    )
    .unwrap();
    fs::write(root.join("apps/tool/Cargo.toml"),"[package]\nname='echo-cli'\nversion='0.1.0'\nedition='2021'\n[dependencies]\nparser={path='../../crates/parser'}").unwrap();
    fs::write(
        root.join("crates/parser/Cargo.toml"),
        "[package]\nname='parser'\nversion='0.1.0'\nedition='2024'",
    )
    .unwrap();
    fs::write(
        root.join("apps/tool/src/main.rs"),
        format!("use parser::first;\nuse std::process::ExitCode;\n/// 回显参数{main}"),
    )
    .unwrap();
    let mut library = format!(
        "// specpilot:{helper}\n/// 缺参行为校验。\n#[test] fn missing() {{ assert!(first(std::iter::empty()).is_none()); }}\n"
    );
    for i in 0..MODULES {
        library.push_str(&format!("pub mod m{i};\n"));
        // 第一个模块超过旧的单文件上限，第二个超过窗口可编辑上限。
        let table = match i {
            0 => "x".repeat(2 * 1024 * 1024),
            1 => "y".repeat(EDIT_LIMIT + 1),
            _ => String::new(),
        };
        fs::write(
            root.join(format!("crates/parser/src/m{i}.rs")),
            format!("pub static TABLE: &str = \"{table}\";\npub fn value() -> usize {{ {i} }}"),
        )
        .unwrap();
    }
    fs::write(root.join("crates/parser/src/lib.rs"), &library).unwrap();
    let p = store.pipeline(root).unwrap();
    let index = |name: &str| p.names.iter().position(|n| n == name).unwrap();
    let (medium, large) = (
        index("crates/parser/src/m0.rs"),
        index("crates/parser/src/m1.rs"),
    );
    let big = fs::read_to_string(root.join("crates/parser/src/m1.rs")).unwrap();
    assert!(p.files[medium].len() > 1024 * 1024);
    assert_eq!(p.oversized, vec![(large, big.len())]);
    // 内部保留完整原文：编译、验证与交付都使用磁盘上的内容。
    assert_eq!(p.files[large], big);
    assert!(p.editable.contains(&large));
    let mut view = store.pipeline(root).unwrap();
    view.withhold_oversized();
    assert!(view.files[large].is_empty());
    assert_eq!(view.files[medium], p.files[medium]);
    store
        .publish_artifact(
            root,
            Ticket {
                command: "empty".into(),
                expected: view.version,
            },
            Publication {
                index: large,
                body: String::new(),
                revision: view.revision.clone(),
            },
        )
        .unwrap_err();
    assert_eq!(
        fs::read_to_string(root.join("crates/parser/src/m1.rs")).unwrap(),
        big
    );
    verify(root, &mut store, false).unwrap();
}

/// 行为用例的耗时上限由用例自己声明：运行十一秒的用例在旧的 10 秒硬超时下必然超时，
/// 声明二十秒预算后照常通过，耗时按实际值记录。
#[test]
fn slow_case_follows_declared_budget() {
    use specpilot_executor::rust_runner::{Case, Expectation, RustRunner};
    use specpilot_workspace::Source;
    let program = r#"#[test]
fn unit() {
    assert_eq!(2 + 2, 4);
}
fn main() {
    if std::env::args().any(|a| a == "slow") {
        std::thread::sleep(std::time::Duration::from_secs(11));
    }
    println!("done");
}
"#;
    let source = Source::Single(program.into());
    let case = Case {
        id: "slow".into(),
        args: vec!["slow".into()],
        expected: Expectation {
            stdout: "done\n".into(),
            exit: 0,
            ms: 20_000,
        },
    };
    let result = RustRunner::verify(&source, &[case], &AtomicBool::new(false), |_| {}).unwrap();
    let (reading, passed) = &result.results["slow"];
    assert!(reading.ms >= 11_000, "{}", reading.ms);
    assert!(passed);
}

/// 在真实样例上保存 Cargo 限制。旧运行不受影响，新运行重启后仍阻断单文件编译。
#[test]
fn frozen_recipe() {
    use specpilot_core::recipe::{Kind, Recipe};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut store = prepare(root, Strategy::Automatic);
    let mut graph = Recipe::default();
    graph.steps[0].kind = Kind::Cargo;
    graph.steps[1].needs = vec![Kind::Cargo];
    assert!(
        !store
            .recipe(root, Some(graph.clone()), false)
            .unwrap()
            .1
            .unwrap()
            .allowed
    );
    let (saved, _) = store.recipe(root, Some(graph.clone()), true).unwrap();
    assert!(store.recipe(root, Some(graph), true).is_err());
    assert!(store.pipeline(root).unwrap().route.allowed);
    for (id, control) in [
        ("stop", Control::Stop),
        ("again", Control::Create(Strategy::Automatic)),
    ] {
        store
            .workflow(
                Some(Request {
                    command: id.into(),
                    expected: store.head().unwrap().0,
                    control,
                }),
                None,
            )
            .unwrap();
    }
    approve(root, &mut store);
    approve(root, &mut store);
    store
        .recipe(
            root,
            Some(Recipe {
                version: saved.version,
                ..Default::default()
            }),
            true,
        )
        .unwrap();
    drop(store);
    let mut store = ProjectStore::open(root, root).unwrap();
    let p = store.pipeline(root).unwrap();
    assert_eq!(p.template, 1);
    assert!(!p.route.allowed);
    assert!(verify(root, &mut store, false)
        .unwrap_err()
        .contains("流程检查阻断"));
    assert!(store.head().unwrap().1.unwrap().proof.is_none());
}

/// 用旧版字段构造普通图，再增加两种提供商，检验窗口枚举和材料契约。
fn agent_graph() -> specpilot_core::recipe::Recipe {
    serde_json::from_str(r#"{"version":0,"steps":[
        {"kind":"Source","needs":[],"when":"Passed"},
        {"kind":{"Agent":1},"needs":["Source"],"when":"Passed","agent":{"provider":"Claude","role":"Analyst","material":"Requirements","task":"列出边界"}},
        {"kind":{"Agent":2},"needs":[{"Agent":1}],"when":"Passed","agent":{"provider":"Gemini","role":"Tester","material":"Upstream","task":"检查遗漏"}},
        {"kind":"Execute","needs":[{"Agent":2}],"when":"Passed"}
    ]}"#).unwrap()
}

/// 预演和拒绝授权绝不运行模型。获准后只交接本轮材料，真实编译结果仍是唯一证明。
#[test]
fn agent_nodes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    let graph = agent_graph();
    let preview = db
        .recipe(root, Some(graph.clone()), false)
        .unwrap()
        .1
        .unwrap();
    assert!(!preview.allowed && preview.jobs.is_empty());
    db.recipe(root, Some(graph), true).unwrap();
    drop(db);
    let mut store = prepare(root, Strategy::Automatic);
    let flow = store.head().unwrap().1.unwrap();
    assert_eq!(flow.revise().unwrap().recipe, flow.recipe);
    assert!(verify(root, &mut store, false)
        .unwrap_err()
        .contains("拒绝"));
    assert!(store.head().unwrap().1.unwrap().proof.is_none());
    let host = FakeNodes::default();
    assert!(verify_with(root, &mut store, true, &host).is_err());
    assert!(host.sent.lock().unwrap().is_empty());
    let result = verify_with(root, &mut store, false, &host).unwrap();
    let sent = host.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert!(sent[0].contains("需求分析师") && sent[0].contains("FR-1"));
    assert!(sent[1].contains("本轮私有答复") && !sent[1].contains("FR-1"));
    let logs = store.node_logs(Filter::default()).unwrap();
    assert_eq!(logs.items.len(), 9);
    assert_eq!(logs.items[0].record.path, "Agent(1)");
    assert_eq!(logs.items[1].record.batch, 2);
    assert_eq!(logs.items[2].record.path, "Execute");
    assert_eq!(logs.items[2].record.state, Some(NodeState::Succeeded));
    assert_eq!(logs.items[2].record.codes.len(), 5);
    let payload = serde_json::to_string(&logs).unwrap();
    assert!(
        !payload.contains("本轮私有答复")
            && !payload.contains("FR-1")
            && !payload.contains("列出边界")
    );
    assert!(payload.contains("Authorization"));
    assert!(logs.items.iter().take(3).all(|row| row.record.ms.is_some()));
    assert!(result.contains("Claude Code") && result.contains("Gemini CLI"));
    let history = store.workflow(None, None).unwrap();
    assert!(history
        .events
        .iter()
        .all(|e| !e.detail.contains("本轮私有答复")));
    let flow = history.current.unwrap();
    assert!(flow.handoff.is_none());
    assert_eq!(flow.proof.unwrap().results.len(), 2);
}

/// 伪造的参数、越界编号、缺失交接来源和空任务不能持久化。
#[test]
fn invalid_node_configuration() {
    let mut graph = agent_graph();
    let mut frame = serde_json::to_value(&graph).unwrap();
    frame["steps"][1]["agent"]["shell"] = "tool".into();
    assert!(serde_json::from_value::<specpilot_core::recipe::Recipe>(frame).is_err());
    graph.steps[2].needs = vec![specpilot_core::recipe::Kind::Source];
    assert!(graph.validate().unwrap_err().contains("上游"));
    let mut graph = agent_graph();
    graph.steps[1].agent.as_mut().unwrap().task.clear();
    assert!(graph.validate().is_err());
    graph.steps[1].kind = specpilot_core::recipe::Kind::Agent(9);
    assert!(graph.validate().unwrap_err().contains("编号"));
}

/// 空输出和超过回复上限的输出不能进入真实编译，也不会派发下游节点。
#[test]
fn node_failure_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    db.recipe(root, Some(agent_graph()), true).unwrap();
    drop(db);
    let mut store = prepare(root, Strategy::Automatic);
    for reply in [
        String::new(),
        "a".repeat(specpilot_core::limits::REPLY_LIMIT + 1),
    ] {
        let host = FakeNodes {
            reply: Some(reply),
            ..Default::default()
        };
        assert!(verify_with(root, &mut store, false, &host)
            .unwrap_err()
            .contains("256 KiB"));
        assert_eq!(host.sent.lock().unwrap().len(), 1);
    }
    let host = FakeNodes {
        drift: Some(root.to_path_buf()),
        ..Default::default()
    };
    assert!(verify_with(root, &mut store, false, &host)
        .unwrap_err()
        .contains("材料已变化"));
    assert!(store.head().unwrap().1.unwrap().proof.is_none());
    assert!(artifact(root, 6).unwrap().is_empty());
}

/// 三万汉字的上游回复原样进入下游 Agent 的提示；旧 8192 字节预算下这种交接会被拒绝。
#[test]
fn long_upstream_reply_is_handed_over() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    db.recipe(root, Some(agent_graph()), true).unwrap();
    drop(db);
    let mut store = prepare(root, Strategy::Automatic);
    let reply = "需".repeat(30_000);
    let host = FakeNodes {
        reply: Some(reply.clone()),
        ..Default::default()
    };
    verify_with(root, &mut store, false, &host).unwrap();
    let sent = host.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].contains(&reply), "下游节点应收到完整上游回复");
}

/// 构造引用上一历史版的父图，允许多个调用位置共用定义。
fn parent(version: i64, count: u8) -> specpilot_core::recipe::Recipe {
    use specpilot_core::recipe::{Kind, Recipe, Step, When};
    let mut graph = Recipe {
        version,
        ..Default::default()
    };
    for slot in 1..=count {
        let kind = Kind::Subflow(slot);
        graph.steps.push(Step {
            kind,
            needs: vec![Kind::Source],
            when: When::Passed,
            subflow: Some(version),
            agent: None,
            action: None,
        });
        graph.steps[1].needs.push(kind);
    }
    graph
}

/// 两个子图实例和一层嵌套共享同版定义。重开时仍用冻结的任务，真实测试只执行一次。
#[test]
fn frozen_children() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    db.recipe(root, Some(agent_graph()), true).unwrap();
    assert!(db.recipe_version(2).is_err());
    assert_eq!(db.recipe_version(1).unwrap().steps.len(), 4);
    db.recipe(root, Some(parent(1, 2)), true).unwrap();
    db.recipe(root, Some(parent(2, 1)), true).unwrap();
    drop(db);
    let mut store = prepare(root, Strategy::Automatic);
    store
        .recipe(
            root,
            Some(specpilot_core::recipe::Recipe {
                version: 3,
                ..Default::default()
            }),
            true,
        )
        .unwrap();
    drop(store);
    let mut store = ProjectStore::open(root, root).unwrap();
    let flow = store.head().unwrap().1.unwrap();
    assert_eq!(flow.library.len(), 2);
    assert_eq!(flow.revise().unwrap().library, flow.library);
    let p = store.pipeline(root).unwrap();
    assert_eq!(p.template, 3);
    assert_eq!(p.route.jobs.len(), 4);
    assert_ne!(p.route.jobs[0].id, p.route.jobs[2].id);
    assert_eq!(p.route.jobs[3].sources, vec![p.route.jobs[2].id.clone()]);
    let host = FakeNodes::default();
    let summary = verify_with(root, &mut store, false, &host).unwrap();
    assert!(summary.contains("子流程1@v2/子流程2@v1/Agent(2)"));
    assert_eq!(summary.matches("编译和单测退出码").count(), 1);
    assert_eq!(host.sent.lock().unwrap().len(), 4);
    assert_eq!(
        store
            .head()
            .unwrap()
            .1
            .unwrap()
            .proof
            .unwrap()
            .results
            .len(),
        2
    );
}

/// 父图选择 Finished 不得忽略子图阻断。跳过的分支不能派发任务。
#[test]
fn nested_block() {
    use specpilot_core::recipe::{Kind, Recipe, When};
    let mut root = parent(1, 1);
    root.version = 2;
    root.steps[1].when = When::Finished;
    let mut child = Recipe {
        version: 1,
        ..Default::default()
    };
    child.steps[0].kind = Kind::Cargo;
    child.steps[1].needs = vec![Kind::Cargo];
    let library = root.resolve(|_| Ok(child.clone())).unwrap();
    let plan = root.expand(&library, |k| k == Kind::Source).unwrap();
    assert!(!plan.allowed);
    assert!(!plan.children[0].2.allowed);
    root.steps[2].when = When::Failed;
    root.steps[1].needs = vec![Kind::Source];
    root.steps[1].when = When::Passed;
    root.steps.push(specpilot_core::recipe::Step {
        kind: Kind::Block,
        needs: vec![Kind::Subflow(1)],
        when: When::Passed,
        agent: None,
        action: None,
        subflow: None,
    });
    let plan = root.expand(&library, |k| k == Kind::Source).unwrap();
    assert!(plan.allowed && plan.children.is_empty());
}

/// 冻结父子并发上限并运行真实示例。未显式开启的子图内部仍然串行。
#[test]
fn parallel_subflows() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    let mut child = agent_graph();
    assert_eq!(child.parallel, 1);
    child.steps[2].needs = child.steps[1].needs.clone();
    child.steps[2].agent.as_mut().unwrap().material = specpilot_core::node::Material::Task;
    let first = child.steps[1].kind;
    child.steps[3].needs.push(first);
    db.recipe(root, Some(child), true).unwrap();
    let mut graph = parent(1, 2);
    // 并发数只要求为正整数：零被拒，超过旧的 4 以及字段类型的上界 255 都照常预演。
    graph.parallel = 0;
    assert!(db.recipe(root, Some(graph.clone()), true).is_err());
    for cap in [5, 255] {
        graph.parallel = cap;
        assert!(db.recipe(root, Some(graph.clone()), false).is_ok());
    }
    graph.parallel = 3;
    db.recipe(root, Some(graph), true).unwrap();
    drop(db);
    let mut store = prepare(root, Strategy::Automatic);
    let route = store.pipeline(root).unwrap().route;
    assert_eq!(route.batches.len(), 2);
    for b in route.batches {
        assert_eq!(b.nodes.len(), 2);
        assert!(b.nodes[0].starts_with("子流程1@v1/"));
        assert!(b.nodes[1].starts_with("子流程2@v1/"));
    }
    let host = FakeNodes::default();
    let summary = verify_with(root, &mut store, false, &host).unwrap();
    assert!(summary.contains("批次 2 · 2 个节点"));
    assert_eq!(host.sent.lock().unwrap().len(), 4);
    assert!(store.pipeline(root).unwrap().ready);
}

/// 跨普通检查和子图传递依赖，即便没有显式传正文，也不能把上下游排进同一批。
#[test]
fn transitive_dependencies() {
    use specpilot_core::node::Material;
    use specpilot_core::recipe::{Kind, Step, When};
    let mut graph = agent_graph();
    graph.parallel = 4;
    graph.version = 2;
    graph.steps[2].agent.as_mut().unwrap().material = Material::Task;
    graph.steps[2].needs = vec![Kind::Subflow(1)];
    graph.steps.push(Step {
        kind: Kind::Docs,
        needs: vec![Kind::Agent(1)],
        when: When::Passed,
        agent: None,
        action: None,
        subflow: None,
    });
    graph.steps.push(Step {
        kind: Kind::Subflow(1),
        needs: vec![Kind::Docs],
        when: When::Passed,
        agent: None,
        action: None,
        subflow: Some(1),
    });
    let mut child = agent_graph();
    child.version = 1;
    child.parallel = 4;
    let library = graph.resolve(|_| Ok(child.clone())).unwrap();
    let route = graph.expand(&library, |_| true).unwrap();
    assert_eq!(route.batches.len(), 4);
    assert_eq!(route.batches[0].nodes, vec!["Agent(1)"]);
    assert_eq!(route.batches[3].nodes, vec!["Agent(2)"]);
    assert!(route.jobs[3].sources.is_empty());
}

/// 同批成功的独立分支可恢复，重试指定上游会使其后继失效，真实编译仍必须完成。
#[test]
fn resume_and_selective_retry() {
    for (target, count) in [("Continue", 1), ("Agent(1)", 3), ("Agent(2)", 2)] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut db = ProjectStore::open(root, root).unwrap();
        let mut graph = agent_graph();
        graph.parallel = 2;
        use specpilot_core::recipe::Kind::Agent;
        let mut sibling = graph.steps[1].clone();
        sibling.kind = Agent(3);
        let mut last = graph.steps[2].clone();
        last.kind = Agent(4);
        last.needs = vec![Agent(2), Agent(3)];
        graph.steps[3].needs = vec![Agent(4)];
        graph.steps.extend([sibling, last]);
        db.recipe(root, Some(graph), true).unwrap();
        drop(db);
        let mut store = prepare(root, Strategy::Automatic);
        let first = FakeNodes {
            keep: true,
            reject: Some("Agent(4)".into()),
            ..Default::default()
        };
        assert!(verify_with(root, &mut store, false, &first)
            .unwrap_err()
            .contains("拒绝"));
        drop(store);
        let mut store = ProjectStore::open(root, root).unwrap();
        let p = store.pipeline(root).unwrap();
        let point = p.recovery.unwrap();
        assert!(point.valid);
        assert_eq!(point.completed.len(), 3);
        assert_eq!(point.remaining, ["Agent(4)"]);
        assert!(store.clear_resume(p.version - 1).is_err());
        let second = FakeNodes {
            keep: true,
            resume: Some(target.into()),
            ..Default::default()
        };
        let result = verify_with(root, &mut store, false, &second).unwrap();
        assert!(result.contains("已复用") && !result.contains("本轮私有答复"));
        assert_eq!(second.sent.lock().unwrap().len(), count);
        assert!(store.pipeline(root).unwrap().recovery.is_none());
        assert_eq!(
            store
                .head()
                .unwrap()
                .1
                .unwrap()
                .proof
                .unwrap()
                .results
                .len(),
            2
        );
    }
}

/// 断点容量随任务数推导。七份带大量转义的满额回复超过旧的 4 MiB 固定上限，重开后断点
/// 仍然有效；继续运行时全部复用，只向模型请求上次被拒绝的那一项。
#[test]
fn large_replies_are_resumable() {
    use specpilot_core::limits::REPLY_LIMIT;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    let mut steps = vec![serde_json::json!({"kind":"Source","needs":[],"when":"Passed"})];
    for n in 1..=8 {
        steps.push(serde_json::json!({"kind":{"Agent":n},"needs":["Source"],"when":"Passed",
            "agent":{"provider":"Claude","role":"Analyst","material":"Requirements","task":"列出边界"}}));
    }
    let all = (1..=8)
        .map(|n| serde_json::json!({"Agent":n}))
        .collect::<Vec<_>>();
    steps.push(serde_json::json!({"kind":"Execute","needs":all,"when":"Passed"}));
    let graph = serde_json::from_value::<specpilot_core::recipe::Recipe>(
        serde_json::json!({"version":0,"parallel":1,"steps":steps}),
    )
    .unwrap();
    db.recipe(root, Some(graph), true).unwrap();
    drop(db);
    let mut store = prepare(root, Strategy::Automatic);
    // 每四个字节里有引号、反斜杠、换行和控制符，JSON 转义后膨胀到三倍。
    let unit = "\"\\\n\u{1}";
    let host = FakeNodes {
        keep: true,
        reject: Some("Agent(8)".into()),
        reply: Some(unit.repeat(REPLY_LIMIT / unit.len())),
        ..Default::default()
    };
    assert!(verify_with(root, &mut store, false, &host)
        .unwrap_err()
        .contains("拒绝"));
    drop(store);
    let path = std::fs::read_dir(root.join("projects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("runs.sqlite3");
    let body = rusqlite::Connection::open(path)
        .unwrap()
        .query_row("SELECT body FROM resume WHERE id=1", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap();
    assert!(body.len() > 4 * 1024 * 1024, "{}", body.len());
    let mut store = ProjectStore::open(root, root).unwrap();
    let point = store.pipeline(root).unwrap().recovery.unwrap();
    assert!(point.valid);
    assert_eq!(point.completed.len(), 7);
    assert_eq!(point.remaining, ["Agent(8)"]);
    let second = FakeNodes {
        keep: true,
        resume: Some("Continue".into()),
        ..Default::default()
    };
    let result = verify_with(root, &mut store, false, &second).unwrap();
    assert!(result.contains("已复用") && !result.contains("本轮私有答复"));
    assert_eq!(second.sent.lock().unwrap().len(), 1);
}

/// 未允许保存时不产生断点。文件变化、未知编号和损坏记录均不能重放或替代授权。
#[test]
fn stale_and_damaged_resume() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    db.recipe(root, Some(agent_graph()), true).unwrap();
    drop(db);
    let mut store = prepare(root, Strategy::Automatic);
    let mut host = FakeNodes {
        reject: Some("Agent(2)".into()),
        ..Default::default()
    };
    assert!(verify_with(root, &mut store, false, &host).is_err());
    assert!(store.pipeline(root).unwrap().recovery.is_none());
    host.keep = true;
    assert!(verify_with(root, &mut store, false, &host).is_err());
    let mut recover = FakeNodes {
        keep: true,
        resume: Some("Agent(8)".into()),
        ..Default::default()
    };
    assert!(verify_with(root, &mut store, false, &recover)
        .unwrap_err()
        .contains("重试目标"));
    recover.resume = Some("Continue".into());
    let body = artifact(root, 8).unwrap();
    let changed = format!("{body}\n");
    publish(root, 8, &body, &changed).unwrap();
    assert!(!store.pipeline(root).unwrap().recovery.unwrap().valid);
    assert!(verify_with(root, &mut store, false, &recover).is_err());
    publish(root, 8, &changed, &body).unwrap();
    drop(store);
    let path = std::fs::read_dir(root.join("projects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("runs.sqlite3");
    rusqlite::Connection::open(path)
        .unwrap()
        .execute("UPDATE resume SET checksum='bad'", [])
        .unwrap();
    let mut store = ProjectStore::open(root, root).unwrap();
    assert!(verify_with(root, &mut store, false, &recover).is_err());
    assert!(recover.sent.lock().unwrap().is_empty());
    let p = store.pipeline(root).unwrap();
    assert!(!p.recovery.unwrap().valid);
    store.clear_resume(p.version).unwrap();
    assert!(store.pipeline(root).unwrap().recovery.is_none());
}

/// 从 v9 迁移，首项已结算后模拟宿主中断。重开只登记中断，显式继续才运行第二项。
#[test]
fn recover_after_host_exit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    db.recipe(root, Some(agent_graph()), true).unwrap();
    drop(db);
    let project = std::fs::read_dir(root.join("projects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    rusqlite::Connection::open(project.join("runs.sqlite3"))
        .unwrap()
        .execute_batch("DROP TABLE bookmarks; DROP TABLE project_identity; ALTER TABLE workflow DROP COLUMN audit; DROP TABLE blueprints; DROP TABLE layouts; DROP TABLE profiles; DROP TABLE node_logs; DROP TABLE resume; ALTER TABLE sessions DROP COLUMN pinned; ALTER TABLE sessions DROP COLUMN archived; ALTER TABLE sessions DROP COLUMN revision; PRAGMA user_version=9;")
        .unwrap();
    let mut store = prepare(root, Strategy::Automatic);
    assert!(std::fs::read_dir(&project)
        .unwrap()
        .flatten()
        .any(|f| f.file_name().to_string_lossy().starts_with("before-v10-")));
    let host = FakeNodes {
        keep: true,
        interrupt: true,
        ..Default::default()
    };
    let stop = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        verify_with(root, &mut store, false, &host)
    }));
    assert!(stop.is_err());
    drop(store);
    let mut store = ProjectStore::open(root, root).unwrap();
    assert!(store.head().unwrap().1.unwrap().pending.is_empty());
    assert_eq!(
        store.pipeline(root).unwrap().recovery.unwrap().completed,
        ["Agent(1)"]
    );
    assert_eq!(host.sent.lock().unwrap().len(), 1);
    let recover = FakeNodes {
        keep: true,
        resume: Some("Continue".into()),
        ..Default::default()
    };
    verify_with(root, &mut store, false, &recover).unwrap();
    assert_eq!(recover.sent.lock().unwrap().len(), 1);
}

/// 生成含代码检查、审批、构建和单测的同一冻结计划，验证串行独占。
fn local_graph() -> specpilot_core::recipe::Recipe {
    serde_json::from_str(r#"{"version":0,"parallel":4,"steps":[
        {"kind":{"Command":1},"action":"Check","needs":[],"when":"Passed"},
        {"kind":{"Approval":1},"action":{"Approval":"是否已核对兼容性？"},"needs":[{"Command":1}],"when":"Passed"},
        {"kind":{"Command":2},"action":"Build","needs":[{"Approval":1}],"when":"Passed"},
        {"kind":{"Command":3},"action":"Test","needs":[{"Approval":1}],"when":"Passed"},
        {"kind":"Execute","needs":[{"Command":2},{"Command":3}],"when":"Passed"}
    ]}"#).unwrap()
}

/// 单文件和离线 Cargo 工程都使用真实进程。恢复时重新请求人工确认并重做本机命令。
#[test]
fn controlled_commands_and_approval() {
    for cargo in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut db = ProjectStore::open(root, root).unwrap();
        db.recipe(root, Some(local_graph()), true).unwrap();
        drop(db);
        let mut store = prepare(root, Strategy::Automatic);
        if cargo {
            std::fs::write(
                root.join("Cargo.toml"),
                "[package]\nname='echo-tool'\nedition='2021'\nversion='0.1.0'\n[dependencies]\n",
            )
            .unwrap();
        }
        let p = store.pipeline(root).unwrap();
        assert_eq!(p.route.batches.len(), 4);
        let reject = FakeNodes {
            keep: true,
            reject: Some("Approval(1)".into()),
            ..Default::default()
        };
        let err = verify_with(root, &mut store, false, &reject).unwrap_err();
        assert!(err.contains("拒绝审批") && !err.contains("兼容性"), "{err}");
        let audit = store.node_logs(Filter::default()).unwrap();
        assert_eq!(audit.items.len(), 5);
        assert_eq!(audit.items[0].record.codes, [("check".to_owned(), 0)]);
        assert_eq!(audit.items[1].record.state, Some(NodeState::Failed));
        assert_eq!(audit.items[4].record.state, Some(NodeState::Blocked));
        assert!(!serde_json::to_string(&audit).unwrap().contains("兼容性"));
        assert_eq!(
            *reject.actions.lock().unwrap(),
            ["Command(1)", "Approval(1)"]
        );
        assert!(store.head().unwrap().1.unwrap().proof.is_none());
        let host = FakeNodes {
            debug: !cargo,
            keep: true,
            resume: Some("Continue".into()),
            ..Default::default()
        };
        let result = verify_with(root, &mut store, false, &host).unwrap();
        if !cargo {
            let frames = host.frames.lock().unwrap();
            assert_eq!(frames.len(), 5);
            assert!(frames[1].1.contains("兼容性"));
        }
        assert!(
            result.contains("人工同意") && result.contains("退出码") && !result.contains("兼容性")
        );
        assert_eq!(
            *host.actions.lock().unwrap(),
            ["Command(1)", "Approval(1)", "Command(2)", "Command(3)"]
        );
        assert_eq!(
            store
                .head()
                .unwrap()
                .1
                .unwrap()
                .proof
                .unwrap()
                .results
                .len(),
            2
        );
        assert!(!root.join("target").exists());
    }
}

/// 非零退出、取消与授权期间的外部修改都不得进入人工审批或证据签发。
#[test]
fn controlled_command_failures() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    db.recipe(root, Some(local_graph()), true).unwrap();
    drop(db);
    let mut store = prepare(root, Strategy::Automatic);
    let host = FakeNodes::default();
    assert!(verify_with(root, &mut store, true, &host).is_err());
    assert!(host.actions.lock().unwrap().is_empty());
    let drift = FakeNodes {
        drift: Some(root.to_owned()),
        ..Default::default()
    };
    assert!(verify_with(root, &mut store, false, &drift)
        .unwrap_err()
        .contains("材料已变化"));
    let original = artifact(root, 8).unwrap();
    publish(
        root,
        8,
        &original,
        &format!("{original}\ncompile_error!(\"stop\");"),
    )
    .unwrap();
    let reason = verify_with(root, &mut store, false, &host).unwrap_err();
    assert!(reason.contains("退出码"), "{reason}");
    let audit = store
        .node_logs(Filter {
            path: "command".into(),
            state: "Failed".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(audit.items[0].record.path, "Command(1)");
    assert_ne!(audit.items[0].record.codes[0].1, 0);
    assert_eq!(*host.actions.lock().unwrap(), ["Command(1)"]);
    assert!(store.head().unwrap().1.unwrap().proof.is_none());
}

/// 本机任务不能注入外部程序、调换操作类型或把用户确认编码进模板。
#[test]
fn controlled_graph_contract() {
    use specpilot_core::limits::TASK_LIMIT;
    use specpilot_core::node::Action;
    let mut graph = local_graph();
    let mut data = serde_json::to_value(&graph).unwrap();
    data["steps"][0]["action"] = "Shell".into();
    assert!(serde_json::from_value::<specpilot_core::recipe::Recipe>(data).is_err());
    for action in [
        None,
        Some(Action::Check),
        Some(Action::Approval(" ".into())),
        Some(Action::Approval("a".repeat(TASK_LIMIT + 1))),
    ] {
        graph.steps[1].action = action;
        assert!(graph.validate().is_err());
    }
}

/// 子图恢复时只复用角色正文。人工确认无论在已完成角色之前还是之后都重新取得。
#[test]
fn nested_approval_is_never_cached() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    let graph=serde_json::from_str(r#"{"version":0,"parallel":4,"steps":[
        {"kind":{"Approval":1},"action":{"Approval":"已批准发送？"},"needs":[],"when":"Passed"},
        {"kind":{"Agent":1},"needs":[{"Approval":1}],"when":"Passed","agent":{"provider":"Claude","role":"Analyst","material":"Task","task":"检查"}},
        {"kind":{"Approval":2},"action":{"Approval":"继续？"},"needs":[{"Agent":1}],"when":"Passed"},
        {"kind":"Execute","needs":[{"Approval":2}],"when":"Passed"}
    ]}"#).unwrap();
    db.recipe(root, Some(graph), true).unwrap();
    db.recipe(root, Some(parent(1, 1)), true).unwrap();
    drop(db);
    let mut store = prepare(root, Strategy::Automatic);
    let host = FakeNodes {
        keep: true,
        reject: Some("子流程1@v1/Approval(2)".into()),
        ..Default::default()
    };
    assert!(verify_with(root, &mut store, false, &host)
        .unwrap_err()
        .contains("拒绝审批"));
    let recover = FakeNodes {
        keep: true,
        resume: Some("Continue".into()),
        ..Default::default()
    };
    let summary = verify_with(root, &mut store, false, &recover).unwrap();
    assert!(summary.contains("已复用"));
    assert_eq!(
        *recover.actions.lock().unwrap(),
        ["子流程1@v1/Approval(1)", "子流程1@v1/Approval(2)"]
    );
    assert!(recover.sent.lock().unwrap().is_empty());
}

/// 两个控制依赖中只映射一个命名输出，目录删除后重开依然按冻结定义执行并脱敏留痕。
#[test]
fn named_node_delivery() {
    use serde_json::json;
    use specpilot_core::custom::{Blueprint, Instance};
    use specpilot_storage::blueprints::Request as Change;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut db = ProjectStore::open(root, root).unwrap();
    let def:Blueprint=serde_json::from_value(json!({"name":"风险提取","provider":"Claude","role":"Analyst","template":"找出 {{limit}} 个风险",
        "parameters":[{"name":"limit","kind":"Integer","fallback":"3"}],"inputs":[],"output":"risks"})).unwrap();
    let entry = db
        .blueprints(Some(Change::Create { blueprint: def }))
        .unwrap()
        .remove(0);
    let first: Instance = serde_json::from_value(
        json!({"blueprint":entry.blueprint,"values":{"limit":"7"},"bindings":[]}),
    )
    .unwrap();
    let second:Instance=serde_json::from_value(json!({"blueprint":{"name":"评审","provider":"Gemini","role":"Tester","template":"检查本轮结果",
        "parameters":[],"inputs":["evidence"],"output":"review"},"values":{},"bindings":[{"input":"evidence","slot":1,"output":"risks"}]})).unwrap();
    let mut graph = agent_graph();
    graph.steps[1].agent = Some(first.compile().unwrap());
    graph.steps[2].agent = Some(second.compile().unwrap());
    let mut unrelated = graph.steps[1].clone();
    unrelated.kind = specpilot_core::recipe::Kind::Agent(3);
    graph.steps[2].needs.push(unrelated.kind);
    graph.steps.push(unrelated);
    db.recipe(root, Some(graph), true).unwrap();
    db.blueprints(Some(Change::Delete {
        id: entry.id,
        revision: entry.revision,
    }))
    .unwrap();
    drop(db);
    let mut store = prepare(root, Strategy::Automatic);
    assert!(verify(root, &mut store, false)
        .unwrap_err()
        .contains("拒绝"));
    let host = FakeNodes {
        distinguish: true,
        ..Default::default()
    };
    verify_with(root, &mut store, false, &host).unwrap();
    let sent = host.sent.lock().unwrap();
    assert_eq!(sent.len(), 3);
    assert!(sent[0].contains("找出 7 个风险"));
    assert!(sent[2].contains(r#""evidence":"私有回复-Agent(1)""#));
    assert!(!sent[2].contains("私有回复-Agent(3)"));
    assert!(store.head().unwrap().1.unwrap().proof.is_some());
    let logs = serde_json::to_string(&store.node_logs(Filter::default()).unwrap()).unwrap();
    assert!(!logs.contains("私有回复") && !logs.contains("找出 7 个风险"));
}

/// 复用工作区依赖缓存中的真实 itoa。准备阶段也强制离线，只在测试副本内生成锁文件和目录源。
#[test]
fn vendored_delivery_after_interruption() {
    use specpilot_executor::rust_runner::{CommandMode, RustRunner};
    use specpilot_workspace::Source;
    use std::{fs, process::Command};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut store = prepare(root, Strategy::Automatic);
    let config="[package]\nname='echo-tool'\nversion='0.1.0'\nedition='2021'\n[dependencies]\nitoa='=1.0.18'\n";
    fs::write(root.join("Cargo.toml"), config).unwrap();
    let main = artifact(root, 8).unwrap();
    fs::write(root.join("src/main.rs"),format!("{main}\n/// 验证外部库确实参与链接和运行。\n#[test] fn external_integer(){{assert_eq!(itoa::Buffer::new().format(123),\"123\");}}")).unwrap();
    let version = store.head().unwrap().0;
    assert!(store.pipeline(root).err().unwrap().contains("Cargo.lock"));
    for args in [
        vec!["generate-lockfile", "--offline"],
        vec!["vendor", "--locked", "--offline", "vendor"],
    ] {
        let out = Command::new(env!("CARGO"))
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let lib = root.join("vendor/itoa/src/lib.rs");
    let original = fs::read(&lib).unwrap();
    #[cfg(unix)]
    {
        let saved = root.join("saved.rs");
        fs::rename(&lib, &saved).unwrap();
        std::os::unix::fs::symlink(&saved, &lib).unwrap();
        assert!(Source::load(root).is_err());
        fs::remove_file(&lib).unwrap();
        fs::rename(saved, &lib).unwrap();
    }
    fs::write(&lib, "更改").unwrap();
    assert!(store.pipeline(root).err().unwrap().contains("摘要"));
    fs::write(&lib, &original).unwrap();
    assert_eq!(store.head().unwrap().0, version);
    let source = Source::load(root).unwrap();
    assert!(source.vendored());
    let p = store.pipeline(root).unwrap();
    let index = p
        .names
        .iter()
        .position(|n| n == "vendor/itoa/src/lib.rs")
        .unwrap();
    assert!(!p.editable.contains(&index));
    assert!(source.publish(root, index - 8, "覆盖依赖").is_err());
    assert_eq!(source.project_entries().len(), 1);
    assert!(verify(root, &mut store, true).is_err());
    drop(store);
    let mut store = ProjectStore::open(root, root).unwrap();
    assert_eq!(store.pipeline(root).unwrap().revision, p.revision);
    // 即使项目带有无效的 Cargo 配置也只能使用宿主在临时目录中生成的目录源。
    fs::create_dir(root.join(".cargo")).unwrap();
    fs::write(root.join(".cargo/config.toml"), "invalid =").unwrap();
    for mode in [CommandMode::Check, CommandMode::Build] {
        let observed =
            RustRunner::preflight(&source, mode, &AtomicBool::new(false), |_| {}).unwrap();
        assert!(observed.values().all(|code| *code == 0));
    }
    verify(root, &mut store, false).unwrap();
    assert!(!root.join("target").exists());
    let lock = fs::read_to_string(root.join("Cargo.lock")).unwrap();
    fs::write(root.join("Cargo.lock"), format!("{lock}\n")).unwrap();
    assert!(!store
        .checkpoint(root, None)
        .unwrap()
        .unwrap()
        .issues
        .is_empty());
    fs::write(root.join("Cargo.lock"), &lock).unwrap();
    approve(root, &mut store);
    fs::remove_dir_all(root.join("vendor")).unwrap();
    let event = store.head().unwrap().0;
    assert!(store
        .delivery(event)
        .unwrap()
        .contains("vendor/itoa/src/lib.rs"));
    assert!(store.trace(root, Some(event)).unwrap().execution.is_some());
}
/// 真实调度下依次检查并行兄弟和下游的交接。暂停后漂移、拒绝和成功均复用原审批与编译边界。
#[test]
fn inspect_serial_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut store = ProjectStore::open(root, root).unwrap();
    let mut graph = agent_graph();
    graph.parallel = 2;
    let mut sibling = graph.steps[1].clone();
    sibling.kind = specpilot_core::recipe::Kind::Agent(3);
    graph.steps[2].needs.push(sibling.kind);
    graph.steps.push(sibling);
    store.recipe(root, Some(graph), true).unwrap();
    drop(store);
    let mut store = prepare(root, Strategy::Automatic);
    let old = artifact(root, 8).unwrap();
    let changed = FakeNodes {
        debug: true,
        edit_on_pause: Some(root.into()),
        ..Default::default()
    };
    assert!(verify_with(root, &mut store, false, &changed)
        .unwrap_err()
        .contains("变化"));
    assert!(changed.sent.lock().unwrap().is_empty());
    publish(root, 8, &artifact(root, 8).unwrap(), &old).unwrap();
    let denied = FakeNodes {
        debug: true,
        deny: true,
        ..Default::default()
    };
    assert!(verify_with(root, &mut store, false, &denied)
        .unwrap_err()
        .contains("拒绝"));
    assert!(denied.sent.lock().unwrap().is_empty());
    let host = FakeNodes {
        debug: true,
        distinguish: true,
        ..Default::default()
    };
    let audit = verify_with(root, &mut store, false, &host).unwrap();
    assert!(audit.contains("逐节点调试") && !audit.contains("私有回复"));
    let frames = host.frames.lock().unwrap();
    assert_eq!(frames.len(), 7);
    assert_eq!(frames[1].0, format!("out:{}", frames[0].0));
    assert_eq!(frames[3].0, format!("out:{}", frames[2].0));
    assert!(frames[4].1.contains("私有回复-Agent(1)") && frames[4].1.contains("私有回复-Agent(3)"));
    assert_eq!(frames[6].0, "Execute");
    assert!(store.head().unwrap().1.unwrap().proof.is_some());
}

/// 受控运行的单路输出上限为 4 MiB：超过旧上限 64 KiB 的输出照常逐字节比较，
/// 超过新上限时不比较截断结果，整个节点按执行失败处理。
#[test]
fn controlled_output_limit() {
    use specpilot_executor::rust_runner::{Case, Expectation, RustRunner};
    use specpilot_workspace::Source;
    let program = r#"fn line() -> String {
    "0123456789abcdef".repeat(16)
}
#[test]
fn unit() {
    assert_eq!(line().len(), 256);
}
fn main() {
    let count: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    for _ in 0..count {
        println!("{}", line());
    }
}
"#;
    let source = Source::Single(program.into());
    let cancel = AtomicBool::new(false);
    // 每行 257 字节。一千行约 251 KiB，旧上限下会报“输出超限”，现在必须完整比对。
    let expected = format!("{}\n", "0123456789abcdef".repeat(16)).repeat(1000);
    let case = Case {
        id: "lines".into(),
        args: vec!["1000".into()],
        expected: Expectation {
            stdout: expected,
            exit: 0,
            ms: 10_000,
        },
    };
    let result = RustRunner::verify(&source, &[case], &cancel, |_| {}).unwrap();
    assert_eq!(result.results["lines"].0.output.len(), 257_000);
    assert!(result.results["lines"].1);
    // 一万七千行约 4.27 MiB，超过单路上限，不得拿截断结果参与比较。
    let overflow = Case {
        id: "overflow".into(),
        args: vec!["17000".into()],
        expected: Expectation {
            stdout: String::new(),
            exit: 0,
            ms: 10_000,
        },
    };
    let error = RustRunner::verify(&source, &[overflow], &cancel, |_| {})
        .err()
        .expect("超限输出必须被拒绝");
    assert!(error.contains("超过 4096 KiB"), "{error}");
}

/// 冻结用例不再限制条数和参数个数：四十二条用例、六千字节的参数照常逐例运行并通过。
#[test]
fn large_case_table() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut store = start_project(root, Strategy::Automatic);
    // 参数超过旧的 4096 字节列上限，仍远低于操作系统命令行长度。
    let arg = format!("{}尾", "a".repeat(6000));
    let mut body = String::from(
        "# 行为计划\n| TC-1 | FR-1、NFR-1、AC-1、AC-3、IF-1 | 本机 | 回显 | [\"hello\"] | {\"stdout\":\"hello\\n\",\"exit\":0,\"ms\":2000} | 内容或时延不符 |\n| TC-2 | FR-2、NFR-1、AC-2、AC-3、IF-1 | 本机 | 缺参 | [] | {\"stdout\":\"\",\"exit\":2,\"ms\":2000} | 空输出或错误码不符 |\n",
    );
    let mut first = String::from("TC-1");
    let mut second = String::from("TC-1、TC-2");
    for i in 3..=42 {
        body.push_str(&format!(
            "| TC-{i} | FR-1、NFR-1、AC-1、AC-3、IF-1 | 本机 | 回显 | [\"{arg}\"] | {{\"stdout\":\"{arg}\\n\",\"exit\":0,\"ms\":10000}} | 内容或时延不符 |\n"
        ));
        first.push_str(&format!("、TC-{i}"));
        second.push_str(&format!("、TC-{i}"));
    }
    // 覆盖矩阵须与用例来源逐条对应，新增用例沿用 TC-1 的来源。
    // 耗时预算写到 60 秒：旧的 10 秒上限会在这里直接拒绝整张用例表。
    body.push_str(&format!(
        "## 需求覆盖矩阵\n| FR-1 | {first} |\n| FR-2 | TC-2 |\n| NFR-1 | {second} |\n"
    ));
    body = body.replace("\"ms\":10000", "\"ms\":60000");
    let old = artifact(root, 4).unwrap();
    publish(root, 4, &old, &body).unwrap();
    approve(root, &mut store);
    approve(root, &mut store);
    verify(root, &mut store, false).unwrap();
    let proof = store.head().unwrap().1.unwrap().proof.unwrap();
    assert_eq!(proof.results.len(), 42);
    assert!(proof.results.values().all(|ok| *ok));
    approve(root, &mut store);
    assert_eq!(store.head().unwrap().1.unwrap().status, Life::Delivered);
}
