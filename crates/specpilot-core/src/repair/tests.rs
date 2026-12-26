//! 覆盖完整失败、重复、补跑、暂停、熔断和人工重开路径。
use super::*;

/// 来源用例失败和完整的复现证据。
fn start() -> Repair {
    let mut r = Repair::default();
    let defect = Defect {
        requirement: "FR-1".into(),
        expected: "expected".into(),
        actual: "actual".into(),
        execution: "initial".into(),
    };
    r.apply(
        0,
        &Change::Discover(Discovery {
            cases: ["TC-1".into()].into(),
            defects: [("TC-1".into(), defect)].into(),
        }),
    )
    .unwrap();
    assert_eq!(r.state().failures, 0);
    r
}

/// 生成一份含新增复现用例的完整回归。
fn sample(n: u8) -> Regression {
    Regression {
        id: format!("run{n}"),
        fix: Fix {
            cycle: 1,
            round: n,
            cause: format!("cause{n}"),
            strategy: "strategy".into(),
            patch: format!("patch{n}"),
            plan: "frozen".into(),
            cases: ["TC-1".into(), "TC-R".into()].into(),
            reproductions: [("TC-1".into(), "TC-R".into())].into(),
        },
        checks: Some("evidence".into()),
        results: [
            ("TC-1".into(), Observation::Fail("actual".into())),
            ("TC-R".into(), Observation::Pass("proof".into())),
        ]
        .into(),
        oscillation: None,
    }
}

/// 五次完整失败才熔断。重复上报、无关成功和空指导都不得改变计数。
#[test]
fn hard_budget() {
    let mut r = start();
    for n in 1..=5 {
        assert_eq!(r.next_round(), Some(n));
        let event = Change::Retest(sample(n));
        r.apply(n.into(), &event).unwrap();
        assert!(r.apply(r.state().version, &event).is_err());
        assert_eq!(r.state().failures, n);
    }
    assert_eq!(r.state().phase, Phase::Tripped);
    assert!(r.next_round().is_none());
    assert!(r.apply(6, &Change::Retest(sample(6))).is_err());
    assert!(r.apply(6, &Change::Guide(" ".into())).is_err());
    r.apply(6, &Change::Guide("重新核对输入约束".into()))
        .unwrap();
    assert_eq!(r.state().cycle, 2);
    assert_eq!(r.next_round(), Some(1));
    assert!(r.apply(7, &Change::Retest(sample(1))).is_err());
    let mut duplicate = sample(1);
    duplicate.fix.cycle = 2;
    duplicate.id = "new-id".into();
    assert!(r.apply(7, &Change::Retest(duplicate)).is_err());
}

/// 修复指引是单份人工文本：超过旧的 1024 字节照常重开周期，超过一份单份文本被拒。
#[test]
fn long_guidance_reopens_the_cycle() {
    let mut r = start();
    for n in 1..=5 {
        r.apply(n.into(), &Change::Retest(sample(n))).unwrap();
    }
    let over = "a".repeat(crate::limits::TASK_LIMIT + 1);
    assert!(r.apply(6, &Change::Guide(over)).is_err());
    r.apply(6, &Change::Guide("长".repeat(1000))).unwrap();
    assert_eq!(r.state().cycle, 2);
}

/// 连续同根因与人工确认的波动分别触发提前暂停。
#[test]
fn early_stop() {
    for oscillation in [true, false] {
        let mut r = start();
        r.apply(1, &Change::Retest(sample(1))).unwrap();
        let mut second = sample(2);
        if oscillation {
            second.oscillation = Some("review-2".into())
        } else {
            second.fix.cause = "cause1".into()
        }
        r.apply(2, &Change::Retest(second)).unwrap();
        assert_eq!(r.state().phase, Phase::Paused);
        assert_eq!(r.state().oscillating, oscillation);
        assert!(r.next_round().is_none());
    }
}

/// 环境阻塞、未运行、断言无证据、遗漏与构建未通过不会结算。补跑须保持同一修复。
#[test]
fn incomplete_then_resolve() {
    for n in 0..5 {
        let mut r = start();
        let mut run = sample(1);
        match n {
            0 => run.checks = None,
            1 => {
                run.results.remove("TC-R");
            }
            2 => run
                .results
                .insert("TC-R".into(), Observation::Blocked)
                .map(drop)
                .unwrap(),
            3 => run
                .results
                .insert("TC-R".into(), Observation::NotRun)
                .map(drop)
                .unwrap(),
            _ => run
                .results
                .insert("TC-R".into(), Observation::Pass(String::new()))
                .map(drop)
                .unwrap(),
        }
        r.apply(1, &Change::Retest(run)).unwrap();
        assert_eq!(r.state().phase, Phase::Pending);
        assert_eq!(r.state().failures, 0);
        let mut rerun = sample(1);
        rerun.id = "retry".into();
        rerun.fix.patch = "unrelated".into();
        assert!(r.apply(2, &Change::Retest(rerun.clone())).is_err());
        rerun.fix.patch = "patch1".into();
        rerun
            .results
            .insert("TC-1".into(), Observation::Pass("verified".into()));
        r.apply(2, &Change::Retest(rerun)).unwrap();
        assert_eq!(r.state().phase, Phase::Closed);
        assert!(r.next_round().is_none());
    }
}
