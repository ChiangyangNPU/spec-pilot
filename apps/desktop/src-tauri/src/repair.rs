//! 设置中的离线熔断演练。使用生产状态机和固定样例，不连接项目运行库。
use serde::Deserialize;
use specpilot_core::repair::{
    Change, Defect, Discovery, Fix, Observation, Regression, Repair, State, LIMIT,
};

/// 只允许选择固定情形，不能从窗口提交测试结果。
#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Scenario {
    /// 五次不同根因。
    Budget,
    /// 连续两次相同根因。
    Repeated,
    /// 存在未处理的阻塞。
    Blocked,
    /// 完整回归通过。
    Resolved,
}

/// 逐步回放内置样例。结果只是临时投影，不修改偏好、项目或真实预算。
///
/// # Errors
/// 生产状态机拒绝样例时报告演练失败，不回退到静态结论。
#[tauri::command]
pub(crate) fn preview_repair(scenario: Scenario) -> Result<Vec<State>, String> {
    let mut repair = Repair::default();
    let defect = Defect {
        requirement: "FR-1".into(),
        expected: "样例预期".into(),
        actual: "样例观测".into(),
        execution: "demo-initial".into(),
    };
    let discovery = Discovery {
        cases: ["TC-1".into()].into(),
        defects: [("TC-1".into(), defect)].into(),
    };
    repair.apply(0, &Change::Discover(discovery))?;
    let mut states = vec![repair.state().clone()];
    for _ in 0..LIMIT {
        let Some(round) = repair.next_round() else {
            break;
        };
        let cause = if scenario == Scenario::Repeated {
            1
        } else {
            round
        };
        let fix = Fix {
            cycle: 1,
            round,
            cause: format!("样例根因{cause}"),
            patch: format!("修订{round}"),
            strategy: "调整实现".into(),
            plan: "示例计划".into(),
            cases: ["TC-1".into()].into(),
            reproductions: [("TC-1".into(), "TC-1".into())].into(),
        };
        let observation = match scenario {
            Scenario::Resolved => Observation::Pass("成功证据".into()),
            Scenario::Blocked => Observation::Blocked,
            _ => Observation::Fail("失败证据".into()),
        };
        let event = Change::Retest(Regression {
            id: format!("demo-{round}"),
            fix,
            checks: Some("样例复核".into()),
            results: [("TC-1".into(), observation)].into(),
            oscillation: None,
        });
        repair.apply(repair.state().version, &event)?;
        states.push(repair.state().clone());
    }
    Ok(states)
}

#[cfg(test)]
mod tests {
    use super::*;
    use specpilot_core::repair::Phase;
    /// 设置页演练必须由领域规则决定终点，不能发起第六轮。
    #[test]
    fn scenarios_stop() {
        for (scenario, len, phase) in [
            (Scenario::Budget, 6, Phase::Tripped),
            (Scenario::Repeated, 3, Phase::Paused),
            (Scenario::Resolved, 2, Phase::Closed),
            (Scenario::Blocked, 2, Phase::Pending),
        ] {
            let timeline = preview_repair(scenario).unwrap();
            assert_eq!(timeline.len(), len);
            assert_eq!(timeline.last().unwrap().phase, phase);
        }
    }
}
