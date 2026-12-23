//! 在全新临时副本中跑真实编译、单测、断言、修复与验收。测试绝不改写样例原件。
use specpilot_core::{
    flow::{Control, Life},
    repair::Phase,
    Stage, Strategy,
};
use specpilot_storage::{
    approval::Vote,
    operation::Ticket,
    pipeline::{execute, Publication, Review},
    project::ProjectStore,
    workflow::Request,
};
use specpilot_workspace::{artifact, publish};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

/// 准备完整级契约和真实源码，报告必须由运行器产生。
fn prepare(root: &Path, strategy: Strategy) -> ProjectStore {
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
                accept: true,
                command: format!("vote-{}", point.version),
                expected: point.version,
                revision: point.revision,
                note: "测试用户核对当前输入和输出".into(),
            }),
        )
        .unwrap();
}

/// 只用当前预期版本启动，保留编译诊断便于定位平台差异。
///
/// # Errors
/// 返回真实运行服务的失败原因。
fn verify(root: &Path, store: &mut ProjectStore, cancel: bool) -> Result<String, String> {
    let p = store.pipeline(root)?;
    let review = Review {
        revision: p.revision,
        tasks: p.tasks,
        note: "核对两条行为路径与时延".into(),
        cause: "输出错误".into(),
    };
    store.operation(
        Ticket {
            command: format!("verify-{}", p.version),
            expected: p.version,
        },
        "测试",
        |flow| {
            execute(
                root,
                flow,
                p.version + 1,
                review,
                &AtomicBool::new(cancel),
                |line| eprintln!("{line}"),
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
                accept: true,
                command: "late".into(),
                expected: point.version,
                revision: point.revision,
                note: "迟到".into()
            })
        )
        .is_err());
    publish(root, 8, &wrong, &source).unwrap();
    approve(root, &mut store);
    assert_eq!(store.head().unwrap().1.unwrap().status, Life::Delivered);
    assert!(store.pipeline(root).is_err());
    let event = store.head().unwrap().0;
    publish(root, 8, &source, &wrong).unwrap();
    let history = store.delivery(event).unwrap();
    assert!(history.contains(&source));
    assert!(!history.contains(&wrong));
    assert!(store.delivery(event - 1).is_err());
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
