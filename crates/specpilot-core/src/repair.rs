//! 缺陷组的确定性修复状态机。只处理已核验的业务事件，不启动进程、不提供任意清零操作。
use crate::limits::TASK_LIMIT;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// 同一周期最多允许的失败修复数。
pub const LIMIT: u8 = 5;

/// 缺陷来源索引，内容是脱敏的证据引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Defect {
    /// 受影响的需求。
    pub requirement: String,
    /// 预期断言引用。
    pub expected: String,
    /// 实际观测引用。
    pub actual: String,
    /// 首次失败执行引用。
    pub execution: String,
}

/// 首次失败时固定的缺陷组。键为来源用例编号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Discovery {
    /// 初次冻结的用例全集，包括尚未判定的用例。
    pub cases: BTreeSet<String>,
    /// 至少一项有执行证据的 FAIL。
    pub defects: BTreeMap<String, Defect>,
}

/// 用例判定和真实证据引用，无法执行的用例没有通过分值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Observation {
    /// 真实断言通过。
    Pass(String),
    /// 真实断言失败，引用保留该次缺陷记录。
    Fail(String),
    /// 环境不满足。
    Blocked,
    /// 未执行或中断。
    NotRun,
}

/// 一轮修复的不可变身份。补跑只能补证据，不能更换代码和计划。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fix {
    /// 从 1 开始的周期。
    pub cycle: u32,
    /// 周期内从 1 开始的修复编号。
    pub round: u8,
    /// 归一后的根因编号，独立于自由文本。
    pub cause: String,
    /// 修复策略引用。
    pub strategy: String,
    /// 代码变更快照。
    pub patch: String,
    /// 经过复核的冻结计划。
    pub plan: String,
    /// 本轮适用用例集合，不得移除上轮范围。
    pub cases: BTreeSet<String>,
    /// 来源失败用例到新增或加强的复现用例。
    pub reproductions: BTreeMap<String, String>,
}

/// 由测试执行层汇总的一次回归观测，不使用单条命令代替计划。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Regression {
    /// 本次测试执行的唯一编号。
    pub id: String,
    /// 所属修复。
    pub fix: Fix,
    /// 复现、G3、G4 和独立评审全部通过的记录引用，缺失则等待补跑。
    pub checks: Option<String>,
    /// 冻结用例编号到实际观测，精确匹配计划。
    pub results: BTreeMap<String, Observation>,
    /// 评审确认反复波动的事件编号，无判断时为空。
    pub oscillation: Option<String>,
}

/// 可追加的领域事件。仅 Rust 运行服务可提交测试与修复观测。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    /// 发现首批有证据的失败。
    Discover(Discovery),
    /// 一次完整回归或补跑。
    Retest(Regression),
    /// 人工提供的新方向，旧历史保持不变。
    Guide(String),
}

/// 当前周期的调度状态。
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Phase {
    /// 尚未发现缺陷。
    #[default]
    Empty,
    /// 允许准备下一轮。
    Ready,
    /// 已有修复，等待同一轮补跑。
    Pending,
    /// 同根因或趋势波动，需人工干预。
    Paused,
    /// 本周期第五轮仍失败。
    Tripped,
    /// 已完整回归且缺陷关闭。
    Closed,
}

/// 可安全显示的状态投影，重启时始终由事件重建。
#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize)]
pub struct State {
    /// 事件版本，每次成功追加递增。
    pub version: u32,
    /// 计数周期，首次发现后为 1。
    pub cycle: u32,
    /// 仅本周期已结算的失败修复轮数。
    pub failures: u8,
    /// 当前是否允许继续。
    pub phase: Phase,
    /// 最新观测中仍失败的用例编号。
    pub failed: BTreeSet<String>,
    /// 只有未完成回归会保留未判定数。
    pub unresolved: usize,
    /// 仅已确认波动时标明暂停依据。
    pub oscillating: bool,
}

/// 当前缺陷组的内存投影，不直接从磁盘反序列化可执行资格。
#[derive(Default)]
pub struct Repair {
    /// 只读投影。
    state: State,
    /// 不允许缩小的用例集合。
    cases: BTreeSet<String>,
    /// 有待验证的全部原始和新增失败。
    defects: BTreeSet<String>,
    /// 上一次已结算的根因。
    previous: Option<String>,
    /// 同一轮补跑须匹配的固定内容。
    pending: Option<Fix>,
    /// 已消费的回归编号，跨周期保留。
    executions: BTreeSet<String>,
    /// 已经结算的代码快照，改名重报同一次变更不能消耗预算。
    patches: BTreeSet<String>,
    /// 用户已给出的指导，忽略首尾空白。
    guidance: BTreeSet<String>,
}

/// 拒绝空引用和超过一份单份文本的记录。
///
/// 用例编号与证据引用由计划表展开而来，远低于此；人工指引是单份人工文本，与其他人工
/// 文本同一上限。旧值 1024 字节。
fn present(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= TASK_LIMIT
}

/// 校验来源用例和首次证据，未执行项不能生成可结算缺陷。
fn valid(d: &Discovery) -> bool {
    !d.defects.is_empty()
        && d.cases.iter().all(|s| present(s))
        && d.defects.iter().all(|(case, defect)| {
            d.cases.contains(case)
                && [
                    &defect.requirement,
                    &defect.expected,
                    &defect.actual,
                    &defect.execution,
                ]
                .iter()
                .all(|v| present(v))
        })
}

impl Repair {
    /// 查询当前状态，不暴露直接修改计数的接口。
    pub fn state(&self) -> &State {
        &self.state
    }

    /// 只为可继续的周期计算下一轮。补跑、熔断或已关闭均禁止新修复。
    pub fn next_round(&self) -> Option<u8> {
        (self.state.phase == Phase::Ready && self.state.failures < LIMIT)
            .then_some(self.state.failures + 1)
    }

    /// 按事件版本应用一次转换。所有失败分支在修改状态前返回。
    ///
    /// # Errors
    /// 拒绝旧版本、重复发现、空指引、不匹配的回归以及暂停后自动继续。
    pub fn apply(&mut self, expected: u32, change: &Change) -> Result<(), &'static str> {
        if self.state.version != expected || expected == u32::MAX {
            return Err("修复状态已变化");
        }
        match change {
            Change::Discover(d) if self.state.phase == Phase::Empty && valid(d) => {
                self.cases = d.cases.clone();
                self.defects = d.defects.keys().cloned().collect();
                self.executions
                    .extend(d.defects.values().map(|v| v.execution.clone()));
                self.state.failed = self.defects.clone();
                self.state.cycle = 1;
                self.state.phase = Phase::Ready;
            }
            Change::Retest(regression) => self.settle(regression)?,
            Change::Guide(text)
                if matches!(self.state.phase, Phase::Tripped | Phase::Paused)
                    && present(text)
                    && !self.guidance.contains(text.trim()) =>
            {
                let next = self.state.cycle.checked_add(1).ok_or("周期编号已耗尽")?;
                self.guidance.insert(text.trim().into());
                self.previous = None;
                self.state.cycle = next;
                self.state.failures = 0;
                self.state.oscillating = false;
                self.state.phase = Phase::Ready;
            }
            _ => return Err("缺少有效证据、新指引或当前状态不允许该操作"),
        }
        self.state.version += 1;
        Ok(())
    }

    /// 核对回归身份、计划范围、复现关系和上游检查，只有完整失败才消耗预算。
    ///
    /// # Errors
    /// 重复编号、迟到回包、计划缩水或修复身份变化时保留原状态。
    fn settle(&mut self, run: &Regression) -> Result<(), &'static str> {
        let f = &run.fix;
        if !matches!(self.state.phase, Phase::Ready | Phase::Pending)
            || f.cycle != self.state.cycle
            || f.round != self.state.failures + 1
            || self.pending.as_ref().is_some_and(|v| v != f)
            || self.executions.contains(&run.id)
            || self.patches.contains(&f.patch)
            || ![&run.id, &f.cause, &f.patch, &f.strategy, &f.plan]
                .iter()
                .all(|s| present(s))
            || !self.cases.is_subset(&f.cases)
            || !f.cases.iter().all(|s| present(s))
            || run.results.keys().any(|case| !f.cases.contains(case))
            || !self.defects.iter().all(|case| {
                f.reproductions
                    .get(case)
                    .is_some_and(|v| f.cases.contains(v))
            })
            || f.reproductions
                .keys()
                .any(|case| !self.defects.contains(case))
        {
            return Err("修复代次、回归编号或冻结范围不匹配");
        }
        let mut failed = BTreeSet::new();
        let mut unresolved = 0;
        for id in &f.cases {
            match run.results.get(id) {
                Some(Observation::Pass(proof)) if present(proof) => {}
                Some(Observation::Fail(proof)) if present(proof) => {
                    failed.insert(id.clone());
                }
                _ => unresolved += 1,
            }
        }
        self.executions.insert(run.id.clone());
        self.state.unresolved = unresolved;
        self.state.failed = failed;
        if unresolved > 0 || !run.checks.as_deref().is_some_and(present) {
            self.state.phase = Phase::Pending;
            self.pending = Some(f.clone());
            return Ok(());
        }
        self.pending = None;
        self.patches.insert(f.patch.clone());
        self.cases = f.cases.clone();
        if self.state.failed.is_empty() {
            self.state.phase = Phase::Closed;
            return Ok(());
        }
        self.defects.extend(self.state.failed.iter().cloned());
        self.state.failures += 1;
        self.state.oscillating = run.oscillation.as_deref().is_some_and(present);
        let same = self.previous.as_deref() == Some(f.cause.trim());
        self.previous = Some(f.cause.trim().into());
        self.state.phase = if self.state.failures >= LIMIT {
            Phase::Tripped
        } else if same || self.state.oscillating {
            Phase::Paused
        } else {
            Phase::Ready
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests;
