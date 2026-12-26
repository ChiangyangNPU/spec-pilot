//! 项目修复日志。只从已验证的事件重建投影，不保存可被单独清零的预算字段。
use crate::{project::ProjectStore, StoreError};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use specpilot_core::limits::FILE_LIMIT;
use specpilot_core::repair::{Change, Phase, Repair, State};

/// 活动缺陷组及其当前状态，历史指引和原始事件不直接交给页面。
#[derive(Serialize)]
pub struct ActiveRepair {
    /// 所属运行的项目内编号。
    pub run: i64,
    /// 按事件重建的计数。
    pub state: State,
    /// 每次已记录修复的根因、变更和结果摘要。
    pub rounds: Vec<String>,
}

/// 一次完整重放的内部产物。
#[derive(Default)]
struct Replay {
    /// 可继续应用转换的状态机。
    repair: Repair,
    /// 历史操作顺序，不改变原始数据。
    history: Vec<Change>,
    /// 每次修复及补跑对应一条可读摘要。
    rounds: Vec<String>,
}

/// 重放所有或指定版本以前的记录，拒绝跳号和状态不合法的事件。
///
/// # Errors
/// 事件损坏、版本缺失、无法解析或应用失败时终止，绝不自动新建空周期。
fn replay(db: &Connection, run: i64, through: Option<u32>) -> Result<Replay, StoreError> {
    let mut result = Replay::default();
    let mut stmt = db.prepare(
        "SELECT version,payload FROM repairs WHERE run=? AND version<=? ORDER BY version",
    )?;
    let mut rows = stmt.query(params![run, through.unwrap_or(u32::MAX)])?;
    while let Some(row) = rows.next()? {
        let version: u32 = row.get(0)?;
        let body: String = row.get(1)?;
        let change: Change = serde_json::from_str(&body).map_err(|_| StoreError::Unsupported)?;
        if Some(version) != result.repair.state().version.checked_add(1) {
            return Err(StoreError::Unsupported);
        }
        result
            .repair
            .apply(version - 1, &change)
            .map_err(|_| StoreError::Unsupported)?;
        if let Change::Retest(attempt) = &change {
            let state = result.repair.state();
            result.rounds.push(format!(
                "周期 {} · 第 {} 轮 · 根因 {} · 策略 {} · 变更 {} · 失败 {} · 未判定 {}",
                state.cycle,
                attempt.fix.round,
                attempt.fix.cause,
                attempt.fix.strategy,
                attempt.fix.patch,
                state.failed.len(),
                state.unresolved
            ));
        }
        result.history.push(change)
    }
    if through.is_some_and(|version| version != result.repair.state().version) {
        return Err(StoreError::Unsupported);
    }
    Ok(result)
}

impl ProjectStore {
    /// 只追加一次已确认领域事件。重复命令取原结果，不让相同回归消耗两次预算。
    ///
    /// # Errors
    /// 旧版本、命令复用、未登记的运行、无效事件或写入失败均完整回滚。
    pub fn record_repair(
        &mut self,
        run: i64,
        command: &str,
        expected: u32,
        change: &Change,
    ) -> Result<State, StoreError> {
        if command.is_empty()
            || command.len() > 80
            || !command
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(StoreError::Unsupported);
        }
        let tx = self.db.transaction()?;
        let payload = serde_json::to_string(change).map_err(|_| StoreError::Unsupported)?;
        // 事件由计划表的用例逐条展开，载荷上限与来源文档的单文件上限相同。旧值固定
        // 1 MiB：用例条数不限后，大表的首次发现事件可能触顶。
        if payload.len() > FILE_LIMIT as usize {
            return Err(StoreError::Unsupported);
        }
        let old = tx
            .query_row(
                "SELECT run,version,payload FROM repairs WHERE command=?",
                [command],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, u32>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((original, version, body)) = old {
            if original != run || version.checked_sub(1) != Some(expected) || body != payload {
                return Err(StoreError::Unsupported);
            }
            return Ok(replay(&tx, run, Some(version))?.repair.state().clone());
        }
        let mut replayed = replay(&tx, run, None)?;
        replayed
            .repair
            .apply(expected, change)
            .map_err(|_| StoreError::Unsupported)?;
        let state = replayed.repair.state().clone();
        tx.execute(
            "INSERT INTO repairs(run,version,command,payload) VALUES(?,?,?,?)",
            params![run, state.version, command, payload],
        )?;
        tx.commit()?;
        Ok(state)
    }

    /// 按顺序读取完整审计链。仅供可信宿主查看，包含人工指导。
    ///
    /// # Errors
    /// 无法校验全部转换时不返回局部历史。
    pub fn repair_history(&self, run: i64) -> Result<Vec<Change>, StoreError> {
        Ok(replay(&self.db, run, None)?.history)
    }

    /// 取得所有尚未关闭的缺陷组，任何一个都必须阻塞项目收敛。
    ///
    /// # Errors
    /// 读取或重放失败时禁止以空列表通过门禁。
    pub fn active_repairs(&self) -> Result<Vec<ActiveRepair>, StoreError> {
        let mut stmt = self
            .db
            .prepare("SELECT DISTINCT run FROM repairs ORDER BY run DESC")?;
        let mut active = vec![];
        for row in stmt.query_map([], |r| r.get::<_, i64>(0))? {
            let run = row?;
            let replayed = replay(&self.db, run, None)?;
            let state = replayed.repair.state().clone();
            if state.phase != Phase::Closed {
                active.push(ActiveRepair {
                    run,
                    state,
                    rounds: replayed.rounds,
                });
            }
        }
        Ok(active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Node, ResultKind};
    use specpilot_core::repair::{Defect, Discovery, Fix, Observation, Regression};

    /// 初始缺陷引用和后续失败来自同一来源用例。
    fn discovery() -> Change {
        let defect = Defect {
            requirement: "FR-1".into(),
            expected: "expected".into(),
            actual: "actual".into(),
            execution: "origin".into(),
        };
        Change::Discover(Discovery {
            cases: ["TC-1".into()].into(),
            defects: [("TC-1".into(), defect)].into(),
        })
    }

    /// 不同根因的完整失败回归。
    fn failure(round: u8) -> Change {
        let fix = Fix {
            cycle: 1,
            round,
            cause: format!("cause{round}"),
            patch: format!("patch{round}"),
            strategy: "fix".into(),
            plan: "plan".into(),
            cases: ["TC-1".into()].into(),
            reproductions: [("TC-1".into(), "TC-1".into())].into(),
        };
        Change::Retest(Regression {
            id: format!("test{round}"),
            fix,
            checks: Some("review".into()),
            results: [("TC-1".into(), Observation::Fail("fail".into()))].into(),
            oscillation: None,
        })
    }

    /// 逐轮关闭重开。重复命令、其他节点、空指引均不影响预算，第六轮不入库。
    #[test]
    fn survives_restart() {
        let base = tempfile::tempdir().unwrap();
        let open = || ProjectStore::open(base.path(), base.path()).unwrap();
        let mut s = open();
        let key = s.begin(Node::Contracts, "init", 0, false).unwrap();
        s.finish(key, ResultKind::Blocked, "").unwrap();
        s.record_repair(1, "discover", 0, &discovery()).unwrap();
        drop(s);
        for n in 1..=5 {
            let mut s = open();
            let command = format!("c{n}");
            let state = s.record_repair(1, &command, n.into(), &failure(n)).unwrap();
            assert_eq!(state.failures, n);
            assert_eq!(
                state,
                s.record_repair(1, &command, n.into(), &failure(n)).unwrap()
            );
            assert!(s.record_repair(1, "stale", n.into(), &failure(n)).is_err());
        }
        let mut s = open();
        let key = s.begin(Node::Inventory, "unrelated", 2, false).unwrap();
        s.finish(key, ResultKind::Finished, "").unwrap();
        assert_eq!(
            s.snapshot(None).unwrap().repairs[0].state.phase,
            Phase::Tripped
        );
        assert!(s.record_repair(1, "six", 6, &failure(6)).is_err());
        assert!(s
            .record_repair(1, "blank", 6, &Change::Guide(" ".into()))
            .is_err());
        assert!(s.db.execute("DELETE FROM repairs", []).is_err());
        let next = s
            .record_repair(1, "guide", 6, &Change::Guide("核对输入版本".into()))
            .unwrap();
        assert_eq!(next.cycle, 2);
        assert_eq!(next.failures, 0);
        drop(s);
        assert_eq!(open().repair_history(1).unwrap().len(), 7);
    }

    /// 从真实 v1 布局升级，保留所有原有记录，并阻塞事件跳号的损坏库。
    #[test]
    fn migrate_and_reject_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let open = || ProjectStore::open(dir.path(), dir.path()).unwrap();
        let mut s = open();
        let key = s.begin(Node::Contracts, "check", 0, false).unwrap();
        s.finish(key, ResultKind::Blocked, "v1").unwrap();
        s.db.execute_batch("DROP TABLE bookmarks; DROP TABLE project_identity; ALTER TABLE workflow DROP COLUMN audit; DROP TABLE blueprints; DROP TABLE layouts; DROP TABLE profiles; DROP TABLE node_logs; DROP TABLE resume; DROP TABLE sessions; DROP TABLE recipes; DROP TABLE knowledge; DROP TABLE publication; DROP TABLE deliveries; DROP TABLE draft; DROP TABLE revisions; DROP TABLE workflow; DROP TABLE repairs; PRAGMA user_version=1;")
            .unwrap();
        drop(s);
        let s = open();
        assert_eq!(s.snapshot(None).unwrap().events[0].detail, "v1");
        let location = std::path::Path::new(s.db.path().unwrap()).parent().unwrap();
        let backup = std::fs::read_dir(location)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("before-v2-")
            })
            .unwrap();
        let copy = Connection::open(backup.join("runs.sqlite3")).unwrap();
        assert_eq!(
            copy.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            copy.query_row("SELECT count(*) FROM events", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            2
        );
        s.db.execute(
            "INSERT INTO repairs VALUES(1,2,'bad',?)",
            [serde_json::to_string(&discovery()).unwrap()],
        )
        .unwrap();
        assert!(s.active_repairs().is_err());
    }
}
