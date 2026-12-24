//! 工作台的只读项目统计。只从本机已提交的研发事件和节点日志聚合，窗口不能写入指标。
use crate::{node_logs::Record, nodes::NodeState, project::ProjectStore, StoreError};
use serde::{Deserialize, Serialize};
use specpilot_core::{
    flow::{Flow, Life},
    Stage,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// 支持的统计范围，按运行创建顺序截取，包含已停止和进行中的运行。
#[derive(Deserialize, Clone, Copy)]
pub enum Scope {
    /// 最近十次。
    Ten,
    /// 最近三十次。
    Thirty,
    /// 当前项目完整历史。
    All,
}

/// 当前正式材料的审阅状态，不提供投票资格或材料正文。
#[derive(Serialize)]
pub enum Review {
    /// 非活动运行，没有当前阶段的审批任务。
    Inactive,
    /// 存在未结算操作，先回运行中心处理。
    Interrupted,
    /// 无法核对当前源码或检查点。
    Unavailable,
    /// 可在审批页查看的真实动作和阻塞项数。
    Check {
        /// 宿主按运行策略和检查结果生成的文案。
        action: &'static str,
        /// 非零时必须先处理阻塞项。
        issues: usize,
    },
}

/// 最新运行的阶段进度，与所选统计窗口的总运行数分开。
#[derive(Serialize)]
pub struct Progress {
    /// 运行的创建事件号。
    pub run: i64,
    /// 当前阶段，交付后保留测试阶段。
    pub stage: Stage,
    /// 生命周期决定能否继续或查看审批。
    pub status: Life,
    /// 已越过的阶段出口数，范围零到四。
    pub completed: u8,
    /// 只读的待办提示。
    pub review: Review,
}

/// 一次完整行为执行的失败用例计数，未执行的样本不会被生成为零。
#[derive(Serialize)]
pub struct Sample {
    /// 执行所属的运行编号。
    pub run: i64,
    /// 首次出现该结果的事件号，可在历史中查找。
    pub event: i64,
    /// 失败用例数。
    pub failed: usize,
    /// 实际有结果的用例总数。
    pub total: usize,
}

/// 同一类节点已记时的真实结算，包含重复尝试。
#[derive(Serialize, Default)]
pub struct Timing {
    /// 宿主记录的角色、固定命令或根验证。
    pub kind: String,
    /// 进入平均值分母的观测数。
    pub count: u64,
    /// 累计毫秒，并行区间会重叠。
    pub total_ms: u64,
    /// 最长一次的毫秒数。
    pub max_ms: u64,
}

/// 首页的只读统计快照。查询失败时拒绝返回部分累计值。
#[derive(Serialize, Default)]
pub struct Dashboard {
    /// 读取时的研发事件版本。
    pub version: i64,
    /// 当前项目还没有运行时为空。
    pub current: Option<Progress>,
    /// 范围内去重后的运行数。
    pub runs: usize,
    /// 已验收运行。
    pub delivered: usize,
    /// 已停止运行。
    pub stopped: usize,
    /// 活动运行。
    pub active: usize,
    /// 暂停运行。
    pub paused: usize,
    /// 最近十二次非空行为观测，按事件号升序。
    pub trend: Vec<Sample>,
    /// 按累计耗时降序排列的计时组。
    pub timings: Vec<Timing>,
    /// 没有终态的节点数。
    pub unknown: usize,
    /// 已知终态但没有计时的节点数。
    pub untimed: usize,
}

/// 仅解析历史记录的统计字段，避免反复构造模板、审批意见及子图。
#[derive(Deserialize)]
struct Snapshot {
    /// 创建序号。
    run: i64,
    /// 本事件记录的生命周期。
    status: Life,
    /// 行为失败后保留的正式观测。
    observations: Option<Results>,
    /// 可能仅完成编译和单测的执行证明。
    proof: Option<Results>,
}

/// 成功证明及失败观测的共用最小只读形状。
#[derive(Deserialize)]
struct Results {
    /// 同一次执行在后续事件中的稳定身份。
    execution: String,
    /// 仅汇总实际有结果的断言。
    results: BTreeMap<String, bool>,
}

impl Dashboard {
    /// 逆序扫描时只取最新状态。暂停和恢复不得增加运行总数。
    fn count_run(&mut self, status: Life) {
        self.runs += 1;
        match status {
            Life::Active => self.active += 1,
            Life::Paused => self.paused += 1,
            Life::Stopped => self.stopped += 1,
            Life::Delivered => self.delivered += 1,
        }
    }

    /// 从新到旧按执行去重。重复快照将定位号前移到最早的结算事件，不重复计数。
    ///
    /// # Errors
    /// 同一执行出现矛盾计数或缺少编号时拒绝生成趋势。
    fn observe(
        &mut self,
        ids: &mut Vec<String>,
        run: i64,
        event: i64,
        result: Results,
    ) -> Result<(), StoreError> {
        let total = result.results.len();
        if total == 0 {
            return Ok(());
        }
        if result.execution.is_empty() {
            return Err(StoreError::Unsupported);
        }
        let failed = result.results.values().filter(|pass| !**pass).count();
        if let Some(index) = ids
            .iter()
            .enumerate()
            .position(|(i, key)| self.trend[i].run == run && key == &result.execution)
        {
            let sample = &mut self.trend[index];
            if (sample.failed, sample.total) != (failed, total) {
                return Err(StoreError::Unsupported);
            }
            sample.event = event;
        } else if ids.len() < 12 {
            ids.push(result.execution);
            self.trend.push(Sample {
                run,
                event,
                failed,
                total,
            });
        }
        Ok(())
    }

    /// 逐行处理范围内的节点日志，缺失终态和缺少时长的记录单独记账。
    ///
    /// # Errors
    /// 损坏的日志、路径不符、运行归属异常或算术溢出均拒绝部分统计。
    fn measure(&mut self, store: &ProjectStore, runs: &BTreeSet<i64>) -> Result<(), StoreError> {
        let Some(first) = runs.first() else {
            return Ok(());
        };
        let mut groups = BTreeMap::<String, Timing>::new();
        let mut query = store
            .db
            .prepare("SELECT run,path,body FROM node_logs WHERE run>=?")?;
        let mut rows = query.query([first])?;
        while let Some(row) = rows.next()? {
            let record: Record = serde_json::from_str(&row.get::<_, String>(2)?)
                .map_err(|_| StoreError::Unsupported)?;
            if record.path != row.get::<_, String>(1)? || !runs.contains(&row.get::<_, i64>(0)?) {
                return Err(StoreError::Unsupported);
            }
            if matches!(
                record.state,
                None | Some(NodeState::Pending | NodeState::Running)
            ) {
                self.unknown += 1;
                continue;
            }
            let Some(ms) = record.ms else {
                self.untimed += 1;
                continue;
            };
            let group = groups.entry(record.kind.clone()).or_insert_with(|| Timing {
                kind: record.kind,
                ..Timing::default()
            });
            group.count += 1;
            group.total_ms = group
                .total_ms
                .checked_add(ms)
                .ok_or(StoreError::Unsupported)?;
            group.max_ms = group.max_ms.max(ms);
        }
        self.timings = groups.into_values().collect();
        self.timings
            .sort_by_key(|item| std::cmp::Reverse(item.total_ms));
        Ok(())
    }
}

impl ProjectStore {
    /// 按需为首页生成单个未结束运行的提示，跳过历史趋势扫描和全部终态。
    ///
    /// # Errors
    /// 运行头损坏时禁止以空待办掩盖错误。
    pub fn current_progress(&mut self, root: &Path) -> Result<Option<Progress>, StoreError> {
        let (_, flow) = self.head()?;
        Ok(flow
            .filter(|f| matches!(f.status, Life::Active | Life::Paused))
            .map(|f| self.progress(root, f)))
    }

    /// 仅对允许检查的当前阶段读取真实检查点，不向原审批服务传递任何投票。
    fn progress(&mut self, root: &Path, flow: Flow) -> Progress {
        let completed = match (flow.status, flow.stage) {
            (Life::Delivered, _) => 4,
            (_, Stage::Requirements) => 0,
            (_, Stage::Design) => 1,
            (_, Stage::Implementation) => 2,
            (_, Stage::Test) => 3,
        };
        let review = if flow.status != Life::Active {
            Review::Inactive
        } else if !flow.pending.is_empty() {
            Review::Interrupted
        } else {
            match self.checkpoint(root, None) {
                Ok(Some(point)) if point.run == flow.run && point.stage == flow.stage => {
                    Review::Check {
                        action: point.action,
                        issues: point.issues.len(),
                    }
                }
                _ => Review::Unavailable,
            }
        };
        Progress {
            run: flow.run,
            stage: flow.stage,
            status: flow.status,
            completed,
            review,
        }
    }

    /// 按完整运行边界截取历史，整个查询共享项目锁。无需加载 UI 事件分页。
    ///
    /// # Errors
    /// 非连续事件、非法运行边界或日志损坏时拒绝聚合。无法检查当前文件仅降级待办。
    pub fn dashboard(&mut self, root: &Path, scope: Scope) -> Result<Dashboard, StoreError> {
        let (version, current) = self.head()?;
        let mut data = Dashboard {
            version,
            current: current.map(|flow| self.progress(root, flow)),
            ..Dashboard::default()
        };
        let limit = match scope {
            Scope::Ten => 10,
            Scope::Thirty => 30,
            Scope::All => usize::MAX,
        };
        let mut runs = BTreeSet::new();
        let mut ids = Vec::new();
        let mut query = self
            .db
            .prepare("SELECT seq,state FROM workflow ORDER BY seq DESC")?;
        let mut rows = query.query([])?;
        let mut boundary = None;
        while let Some(row) = rows.next()? {
            let event: i64 = row.get(0)?;
            let snapshot: Snapshot = serde_json::from_str(&row.get::<_, String>(1)?)
                .map_err(|_| StoreError::Unsupported)?;
            let run = snapshot.run;
            if run <= 0 || run > event || boundary.is_some_and(|expected| expected != run) {
                return Err(StoreError::Unsupported);
            }
            if runs.insert(run) {
                data.count_run(snapshot.status)
            }
            for result in [snapshot.observations, snapshot.proof]
                .into_iter()
                .flatten()
            {
                data.observe(&mut ids, run, event, result)?;
            }
            boundary = (run != event).then_some(run);
            if boundary.is_none() && runs.len() >= limit {
                break;
            }
        }
        data.trend.reverse();
        data.measure(self, &runs)?;
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::Request;
    use specpilot_core::{flow::Control, Strategy};

    /// 使用真实命令序号写入研发事件，避免用模拟分页替代项目存储。
    fn apply(store: &mut ProjectStore, control: Control) {
        let expected = store.head().unwrap().0;
        store
            .workflow(
                Some(Request {
                    command: format!("action-{expected}"),
                    expected,
                    control,
                }),
                None,
            )
            .unwrap();
    }

    /// 一个运行横跨多页也只计一次，切换范围只按完整运行截取，查询不追加事件。
    #[test]
    fn runs_and_scope() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut store = ProjectStore::open(root, root).unwrap();
        let empty = store.dashboard(root, Scope::All).unwrap();
        assert_eq!(empty.runs, 0);
        assert!(empty.current.is_none());
        for _ in 0..11 {
            apply(&mut store, Control::Create(Strategy::Automatic));
            apply(&mut store, Control::Stop);
        }
        apply(&mut store, Control::Create(Strategy::SingleStep));
        for _ in 0..16 {
            apply(&mut store, Control::Pause);
            apply(&mut store, Control::Resume);
        }
        let view = store.dashboard(root, Scope::Ten).unwrap();
        assert_eq!((view.runs, view.stopped, view.active), (10, 9, 1));
        let progress = view.current.unwrap();
        assert_eq!(progress.completed, 0);
        assert!(matches!(progress.review,Review::Check{issues,..} if issues>0));
        assert_eq!(store.head().unwrap().0, view.version);
        assert_eq!(store.dashboard(root, Scope::Thirty).unwrap().runs, 12);
        apply(&mut store, Control::Pause);
        let view = store.dashboard(root, Scope::All).unwrap();
        assert_eq!((view.runs, view.paused, view.active), (12, 1, 0));
        assert!(matches!(view.current.unwrap().review, Review::Inactive));
    }

    /// 待办读取复用检查点，不能提交投票或把暂停状态显示为待批准。
    #[test]
    fn pending_work_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut store = ProjectStore::open(root, root).unwrap();
        assert!(store.current_progress(root).unwrap().is_none());
        apply(&mut store, Control::Create(Strategy::SingleStep));
        let version = store.head().unwrap().0;
        assert!(
            matches!(store.current_progress(root).unwrap().unwrap().review,Review::Check{issues,..} if issues>0)
        );
        assert_eq!(store.head().unwrap().0, version);
        apply(&mut store, Control::Pause);
        assert!(matches!(
            store.current_progress(root).unwrap().unwrap().review,
            Review::Inactive
        ));
        apply(&mut store, Control::Stop);
        assert!(store.current_progress(root).unwrap().is_none());
    }

    /// 零毫秒节点进入均值分母，未知和未计时节点单列，路径不符拒绝部分结果。
    #[test]
    fn timing_and_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut store = ProjectStore::open(root, root).unwrap();
        apply(&mut store, Control::Create(Strategy::Automatic));
        for (i, (state, ms)) in [
            (None, None),
            (Some(NodeState::Blocked), None),
            (Some(NodeState::Succeeded), Some(0)),
            (Some(NodeState::Failed), Some(20)),
        ]
        .into_iter()
        .enumerate()
        {
            let record = Record {
                path: format!("Agent{i}"),
                kind: "测试".into(),
                state,
                ms,
                ..Default::default()
            };
            store
                .db
                .execute(
                    "INSERT INTO node_logs(run,attempt,path,body) VALUES(1,1,?,?)",
                    rusqlite::params![record.path, serde_json::to_string(&record).unwrap()],
                )
                .unwrap();
        }
        let view = store.dashboard(root, Scope::All).unwrap();
        assert_eq!((view.unknown, view.untimed), (1, 1));
        let group = &view.timings[0];
        assert_eq!((group.count, group.max_ms, group.total_ms), (2, 20, 20));
        store
            .db
            .execute("UPDATE node_logs SET path='invalid' WHERE id=1", [])
            .unwrap();
        assert!(store.dashboard(root, Scope::All).is_err());
    }
}
