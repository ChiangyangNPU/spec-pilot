//! 六道门禁正反向回归，历史项目只读导入，完整证据在内存构造。
use specpilot_contracts::{CaseResult, Documents, Evidence, FILES};

/// 最小可放行样例。任务进度列与实际执行分开。
fn fixture() -> (Documents, Evidence) {
    let docs=Documents([
        "必须通过检查",
        "## 功能需求\n| FR-1 | 新增 | 必须 | AC-1 返回标识 |\n## 非功能需求\n| NFR-1 | 性能 | 1秒内 | AC-2 计时 |\n## 待确认问题\n无",
        "| M-1 | 数据 |\n| IF-1 | M-1 |\n## 需求覆盖\n| FR-1 | M-1 |\n| NFR-1 | M-1 |",
        "| T1 | 编码 | 实现 | M-1 | 构建通过 | 1 | 0.5 | 无 | ☑ |\n| T2 | 验证 | 回归 | M-1 | 达标 | 1 | 0.3 | T1 | ☑ |",
        "| TC-1 | FR-1、NFR-1、AC-1、AC-2、IF-1 | 负载100 | 新增 | 文本 | 1秒内返回 | 超时失败 |\n## 需求覆盖矩阵\n| FR-1 | TC-1 |\n| NFR-1 | TC-1 |",
        "开发说明",
        "- **结论**：可交付\n| TC-1 | FR-1、NFR-1 | PASS | 输出满足 |",
        "运行指南"
    ].map(String::from));
    let e = Evidence {
        revision: docs.revision(),
        confirmation: "a".into(),
        review: "b".into(),
        frozen: "c".into(),
        code: "d".into(),
        required: ["build".into()].into(),
        commands: [("build".into(), 0)].into(),
        completed: ["T1".into()].into(),
        results: [(
            "TC-1".into(),
            CaseResult {
                passed: true,
                execution: "exec-1".into(),
            },
        )]
        .into(),
        blocked: false,
        reconciliation: "e".into(),
    };
    (docs, e)
}

/// 确认进度不改变定义，判据改变使审批过期，验证任务不阻塞编码。
#[test]
fn positive_and_stale() {
    let (mut docs, e) = fixture();
    let report = docs.evaluate(&e);
    assert!(report.passed(6), "{report:?}");
    docs.0[3] = docs.0[3].replace("☑", "待办").replace("0.5", "0.7");
    assert!(docs.evaluate(&e).passed(6));
    docs.0[3] = docs.0[3].replace("构建通过", "构建并检查");
    assert!(!docs.evaluate(&e).passed(1));
}

/// 按源集合核查矩阵、模块、验收、失效检测点、依赖和独立证据。
#[test]
fn reject_dangling_or_wrong() {
    for (i, from, to, rule) in [
        (4, "| FR-1 | TC-1 |", "", "matrix"),
        (3, "| 无 |", "| T1 |", "cycle"),
        (3, "| 无 |", "| T2 |", "phase"),
        (2, "| FR-1 | M-1 |", "| FR-1 | M-9 |", "target"),
        (4, "AC-1、", "", "criterion"),
        (4, "、IF-1", "", "api"),
        (4, "超时失败", "无", "case"),
        (4, "负载100", "条件", "load"),
        (6, "可交付", "不可交付", "verdict"),
        (6, "PASS", "NOT_RUN", "result"),
    ] {
        let (mut d, mut e) = fixture();
        d.0[i] = d.0[i].replace(from, to);
        e.revision = d.revision();
        assert!(
            d.evaluate(&e).issues.iter().any(|f| f.rule == rule),
            "{rule}"
        );
    }
    let (d, mut e) = fixture();
    e.commands.insert("build".into(), 1);
    assert!(!d.evaluate(&e).passed(4));
    e.commands.insert("build".into(), 0);
    e.results.clear();
    assert!(!d.evaluate(&e).passed(5));
}

/// 真实旧模板的勾选和可交付结论不替代新版本审批，矩阵缺口定位到原需求。
#[test]
fn historic_project() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/todo-cli");
    let mut d = Documents(FILES.map(|name| std::fs::read_to_string(base.join(name)).unwrap()));
    let r = d.evaluate(&Evidence::default());
    assert!(!r.passed(1));
    assert!(r.issues.iter().any(|i| i.rule == "acceptance"));
    assert!(!r
        .issues
        .iter()
        .any(|i| i.rule == "cycle" || i.rule == "verdict"));
    let line = d.0[1]
        .lines()
        .position(|s| s.starts_with("| FR-4 "))
        .unwrap()
        + 1;
    assert!(!r
        .issues
        .iter()
        .any(|i| i.rule == "matrix" && i.line == line));
    d.0[4] = d.0[4]
        .lines()
        .filter(|s| !s.starts_with("| FR-4 "))
        .collect::<Vec<_>>()
        .join("\n");
    let r = d.evaluate(&Evidence::default());
    assert!(r
        .issues
        .iter()
        .any(|i| i.rule == "matrix" && i.line == line));
    assert!(!r.summary().contains("TodoApp"));
}
