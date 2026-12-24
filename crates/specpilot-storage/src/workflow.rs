//! 研发事件与只读检查分开编号。一个 ProjectStore 持有项目独占锁直至本次调用结束。
use crate::{project::ProjectStore, StoreError};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use specpilot_core::{
    audit::{Action, Audit},
    flow::{Control, Flow},
};
use std::time::{SystemTime, UNIX_EPOCH};

/// 写入请求只携带用户意图，状态由 Rust 生成。
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// 跨重试复用的命令编号。
    pub command: String,
    /// 用户看到的最新项目研发事件序号。
    pub expected: i64,
    /// 运行控制。
    pub control: Control,
}

/// 不包含项目正文的事件投影。
#[derive(Serialize)]
pub struct Entry {
    /// 项目内递增序号。
    pub seq: i64,
    /// Unix 毫秒。
    pub at: i64,
    /// 该事件提交后的状态。
    pub flow: Flow,
    /// 供界面展示的宿主摘要。
    pub detail: String,
    /// 旧版事件无法核实来源，明确返回空值。
    pub audit: Option<Audit>,
}

/// 首屏和更早的事件使用相同结构。
#[derive(Serialize)]
pub struct Timeline {
    /// 写入所需比较版本。
    pub version: i64,
    /// 当前运行，未创建时为空。
    pub current: Option<Flow>,
    /// 按序号倒序的历史窗口。
    pub events: Vec<Entry>,
}

impl ProjectStore {
    /// 在当前项目锁内读取最新版本和运行状态。
    ///
    /// # Errors
    /// 非连续事件、损坏快照和查询错误终止操作。
    pub fn head(&self) -> Result<(i64, Option<Flow>), StoreError> {
        let (version, count): (i64, i64) = self.db.query_row(
            "SELECT coalesce(max(seq),0),count(*) FROM workflow",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count != version {
            return Err(StoreError::Unsupported);
        }
        let value = self
            .db
            .query_row(
                "SELECT state,audit FROM workflow WHERE seq=?",
                [version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let flow = match value {
            Some((state, raw)) => Some(self.audit.decode(version, state, raw)?.0),
            None => None,
        };
        Ok((version, flow))
    }

    /// 检查命令号、输入指纹和前置版本。相同请求重发返回空，避免重复副作用。
    ///
    /// # Errors
    /// 迟到请求或相同编号配不同参数时拒绝。
    pub fn pending(
        &self,
        command: &str,
        expected: i64,
        payload: &impl Serialize,
    ) -> Result<Option<String>, StoreError> {
        if command.is_empty()
            || command.len() > 80
            || !command
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err(StoreError::Unsupported);
        }
        let bytes =
            serde_json::to_vec(&(expected, payload)).map_err(|_| StoreError::Unsupported)?;
        let fingerprint = format!("{:x}", Sha256::digest(bytes));
        let old: Option<String> = self
            .db
            .query_row(
                "SELECT fingerprint FROM workflow WHERE command=?",
                [command],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(value) = old {
            return if value == fingerprint {
                Ok(None)
            } else {
                Err(StoreError::Unsupported)
            };
        }
        if expected != self.head()?.0 {
            return Err(StoreError::Busy);
        }
        Ok(Some(fingerprint))
    }

    /// 原子追加已核验的新状态和事件摘要。调用者必须持有同一项目锁。
    ///
    /// # Errors
    /// 旧版本、重复事件、时钟错误或写盘失败不产生部分结果。
    pub(crate) fn record(
        &mut self,
        command: &str,
        expected: i64,
        fingerprint: &str,
        flow: &Flow,
        detail: &str,
        event: crate::audit::Event,
    ) -> Result<(), StoreError> {
        let (audit, archive) = self.audit.encode(expected + 1, flow, event)?;
        let tx = self.db.transaction()?;
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| StoreError::Unavailable)?
            .as_millis() as i64;
        let state = serde_json::to_string(flow).map_err(|_| StoreError::Unsupported)?;
        // 由 SQL 在写入点再次比较最新序号，避免错误调用者基于历史快照提交。
        let inserted = tx.execute(
            "INSERT INTO workflow(seq,command,fingerprint,at_ms,state,detail,audit)
             SELECT ?,?,?,?,?,?,? WHERE (SELECT coalesce(max(seq),0) FROM workflow)=?",
            params![
                expected + 1,
                command,
                fingerprint,
                at,
                state,
                detail,
                audit,
                expected
            ],
        )?;
        if inserted != 1 {
            return Err(StoreError::Busy);
        }
        // 只有本次已完成的变更集才能消除恢复义务。事件提交失败时仍可取回原文。
        tx.execute(
            "DELETE FROM publication WHERE command=? AND fingerprint=? AND expected=?",
            params![command, fingerprint, expected],
        )?;
        if let Some(files) = archive {
            tx.execute(
                "INSERT INTO deliveries(event,files) VALUES(?,?)",
                params![expected + 1, files],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 处理一条可选控制请求，返回当前运行及游标之前的历史。查询不能顺带执行。
    ///
    /// # Errors
    /// 非法状态、冲突和损坏数据均需调用方刷新处理。
    pub fn workflow(
        &mut self,
        request: Option<Request>,
        before: Option<i64>,
    ) -> Result<Timeline, StoreError> {
        if let Some(req) = request {
            if before.is_some() {
                return Err(StoreError::Unsupported);
            }
            if let Some(key) = self.pending(&req.command, req.expected, &req.control)? {
                let mut next =
                    Flow::transition(self.head()?.1.as_ref(), req.expected + 1, req.control)
                        .ok_or(StoreError::Unsupported)?;
                if matches!(req.control, Control::Create(_)) {
                    next.knowledge = self.knowledge_version()?;
                    next.recipe = self.latest_recipe()?;
                    next.library = next
                        .recipe
                        .resolve(|v| self.recipe_version(v))
                        .map_err(|_| StoreError::Unsupported)?;
                }
                let label = match req.control {
                    Control::Create(_) => "创建运行",
                    Control::Pause => "暂停",
                    Control::Resume => "恢复",
                    Control::Stop => "停止",
                };
                self.record(
                    &req.command,
                    req.expected,
                    &key,
                    &next,
                    label,
                    self.audit.local(
                        &next,
                        Action::Control {
                            control: req.control,
                        },
                    ),
                )?;
            }
        }
        let (version, current) = self.head()?;
        let mut stmt = self.db.prepare(
            "SELECT seq,at_ms,state,detail,audit FROM workflow WHERE seq<? ORDER BY seq DESC LIMIT 30",
        )?;
        let mut rows = stmt.query([before.unwrap_or(i64::MAX)])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            let seq = row.get(0)?;
            let (flow, audit) = self.audit.decode(seq, row.get(2)?, row.get(4)?)?;
            events.push(Entry {
                seq,
                audit,
                at: row.get(1)?,
                flow,
                detail: row.get(3)?,
            });
        }
        Ok(Timeline {
            version,
            current,
            events,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use specpilot_core::{flow::Life, Strategy};
    /// 构造带预期版本的控制请求，便于重复提交与冲突验证。
    fn action(command: &str, expected: i64, control: Control) -> Option<Request> {
        Some(Request {
            command: command.into(),
            expected,
            control,
        })
    }
    /// 保留 v15 的文字记录。迁移后不允许删除新事件的来源或借用其他事件的身份。
    #[test]
    fn upgrade_audit_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let open = || ProjectStore::open(dir.path(), dir.path());
        let mut store = open().unwrap();
        store
            .workflow(
                action("first", 0, Control::Create(Strategy::StageReview)),
                None,
            )
            .unwrap();
        store.db.execute_batch("DROP TABLE bookmarks; DROP TABLE project_identity; ALTER TABLE workflow DROP COLUMN audit; PRAGMA user_version=15;").unwrap();
        drop(store);
        let mut store = open().unwrap();
        let history = store
            .workflow(action("pause", 1, Control::Pause), None)
            .unwrap();
        assert_eq!(history.events[1].detail, "创建运行");
        assert!(history.events[1].audit.is_none());
        assert!(history.events[0].audit.is_some());
        let dir = std::path::PathBuf::from(store.db.path().unwrap());
        let backup = std::fs::read_dir(dir.parent().unwrap())
            .unwrap()
            .flatten()
            .find(|f| f.file_name().to_string_lossy().starts_with("before-v16-"))
            .unwrap();
        let old = rusqlite::Connection::open(backup.path().join("runs.sqlite3")).unwrap();
        assert_eq!(
            old.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            15
        );
        store
            .workflow(action("resume", 2, Control::Resume), None)
            .unwrap();
        store
            .db
            .execute_batch(
                "UPDATE workflow SET audit=(SELECT audit FROM workflow WHERE seq=3) WHERE seq=2;",
            )
            .unwrap();
        assert!(store.workflow(None, None).is_err());
        store
            .db
            .execute_batch("UPDATE workflow SET audit=NULL WHERE seq=2;")
            .unwrap();
        drop(store);
        assert!(open().is_err());
    }

    /// 模拟旧版项目、刷新、关闭再开、过期按钮和历史翻页。
    #[test]
    fn restart_and_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let open = || ProjectStore::open(dir.path(), dir.path()).unwrap();
        let store = open();
        store
            .db
            .execute_batch("DROP TABLE bookmarks; DROP TABLE project_identity; ALTER TABLE workflow DROP COLUMN audit; DROP TABLE blueprints; DROP TABLE layouts; DROP TABLE profiles; DROP TABLE node_logs; DROP TABLE resume; DROP TABLE sessions; DROP TABLE recipes; DROP TABLE knowledge; DROP TABLE publication; DROP TABLE deliveries; DROP TABLE draft; DROP TABLE revisions; DROP TABLE workflow; PRAGMA user_version=2;")
            .unwrap();
        drop(store);
        let mut store = open();
        let start = Control::Create(Strategy::Automatic);
        for _ in 0..2 {
            assert_eq!(
                store.workflow(action("a", 0, start), None).unwrap().version,
                1
            )
        }
        assert!(store.workflow(action("b", 1, start), None).is_err());
        assert!(store
            .workflow(action("b", 0, Control::Pause), None)
            .is_err());
        store
            .workflow(action("b", 1, Control::Pause), None)
            .unwrap();
        drop(store);
        let mut store = open();
        assert_eq!(store.head().unwrap().1.unwrap().status, Life::Paused);
        store
            .workflow(action("c", 2, Control::Resume), None)
            .unwrap();
        store.workflow(action("d", 3, Control::Stop), None).unwrap();
        assert!(store
            .workflow(action("e", 4, Control::Resume), None)
            .is_err());
        store.workflow(action("e", 4, start), None).unwrap();
        let history = store.workflow(None, Some(3)).unwrap();
        assert_eq!(history.events.len(), 2);
        assert_eq!(history.current.unwrap().run, 5);
        store
            .db
            .execute("DELETE FROM workflow WHERE seq=2", [])
            .unwrap();
        assert!(store.head().is_err());
    }
}
