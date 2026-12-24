//! 项目级只读节点运行。文件锁覆盖整个尝试，状态转换和对应事件同事务提交。
use super::StoreError;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

/// 与自检库区分的 SPJR 标识。
const APP: i32 = 0x53504a52;

/// 有限的只读节点，恢复时不会重放外部命令。
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Node {
    /// 固定文件清单。
    Inventory,
    /// 阶段文档核对。
    Contracts,
}
impl Node {
    /// 稳定的数据库节点名，不受显示语言影响。
    fn name(self) -> &'static str {
        match self {
            Self::Inventory => "inventory",
            Self::Contracts => "contracts",
        }
    }
}

/// 由存储层发行的尝试编号。重复命令返回原编号，禁止重新派发。
#[derive(Debug)]
pub struct AttemptKey {
    /// 项目内唯一尝试号。
    pub id: i64,
    /// 仅首次登记后允许执行。
    pub fresh: bool,
    /// 防止跨项目串用相同的行号。
    command: String,
    /// 项目身份摘要。
    project: String,
}

/// 只读节点的处理结果，检查完成与门禁通过分开。
pub enum ResultKind {
    /// 已收集清单。
    Finished,
    /// 读取失败。
    Failed,
    /// 未满足放行条件。
    Blocked,
}

/// 页面所需的最小事件投影，不包含正文或本地路径。
#[derive(Serialize, Debug)]
pub struct RunEvent {
    /// 项目级单调顺序。
    pub seq: i64,
    /// 所属运行号，相同运行可以有多次尝试。
    pub run: i64,
    /// 当前节点名称。
    pub node: String,
    /// 项目内尝试号。
    pub attempt: i64,
    /// 状态变化。
    pub kind: String,
    /// Unix 毫秒数，排序仍以序号为准。
    pub at: i64,
    /// 只允许宿主生成的简短摘要。
    pub detail: String,
}

/// 同一读锁内取得的版本和事件。
#[derive(Serialize)]
pub struct Snapshot {
    /// 全项目的最新事件序号。
    pub version: i64,
    /// 最新事件在前的窗口。
    pub events: Vec<RunEvent>,
    /// 活动修复的状态和历史摘要，独立版本由修复日志管理。
    pub repairs: Vec<crate::repairs::ActiveRepair>,
}

/// 文件锁的唯一业务所有者。即使操作系统还保留同一文件的重复句柄，也在持有者退出时主动解锁。
struct ProjectLock(File);

impl Drop for ProjectLock {
    /// SQLite 连接已先行关闭。解锁失败时继续由文件析构负责关闭句柄，避免覆盖原业务错误。
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// 每个项目的本地运行存储，连接关闭后才释放锁。
pub struct ProjectStore {
    /// 仅当前持锁的后台线程访问。
    pub(crate) db: Connection,
    /// 同次打开持有的随机项目标识和本机操作者。
    pub(crate) audit: crate::audit::Identity,
    /// 目录摘要，与尝试绑定。
    identity: String,
    /// 防止第二个实例在运行期间执行恢复。
    _lock: ProjectLock,
}

/// 在调用者事务中追加事件，获取系统时间失败时不提交不完整事实。
///
/// # Errors
/// 重复终态、非法引用或时钟异常时整体回滚。
fn append(tx: &Transaction<'_>, id: i64, kind: &str, detail: &str) -> Result<(), StoreError> {
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| StoreError::Unavailable)?
        .as_millis() as i64;
    tx.execute(
        "INSERT INTO events(attempt,kind,at_ms,detail) VALUES(?,?,?,?)",
        params![id, kind, at, detail],
    )?;
    Ok(())
}
impl ProjectStore {
    /// 使用原生选择器校验后的项目路径打开专用库，恢复失去宿主的只读尝试。
    ///
    /// # Errors
    /// 路径无效、其他实例占用、版本未知或事务失败时拒绝访问。
    pub fn open(base: &Path, root: &Path) -> Result<Self, StoreError> {
        let canonical = root.canonicalize().map_err(|_| StoreError::Unavailable)?;
        if !canonical.is_dir() {
            return Err(StoreError::Unavailable);
        }
        let identity = format!(
            "{:x}",
            Sha256::digest(canonical.as_os_str().as_encoded_bytes())
        );
        let dir = base.join("projects").join(&identity);
        fs::create_dir_all(&dir).map_err(|_| StoreError::Unavailable)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("run.lock"))
            .map_err(|_| StoreError::Unavailable)?;
        lock.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => StoreError::Busy,
            _ => StoreError::Unavailable,
        })?;
        let lock = ProjectLock(lock);
        let mut db = Connection::open(dir.join("runs.sqlite3"))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
        let tx = db.transaction()?;
        let app: i32 = tx.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        match (app, version) {
            (0, 0)
                if tx.query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
                    r.get::<_, i64>(0)
                })? == 0 =>
            {
                tx.execute_batch(include_str!("project.sql"))?;
                tx.pragma_update(None, "application_id", APP)?;
                tx.pragma_update(None, "user_version", 1)?;
            }
            (APP, 1..=16) => {
                // 独占锁仍在，读事务已固定旧版视图。备份失败时不开始结构变更。
                let backup = tempfile::Builder::new()
                    .prefix(&format!("before-v{}-", version + 1))
                    .tempdir_in(&dir)
                    .map_err(|_| StoreError::Unavailable)?;
                tx.backup(
                    rusqlite::MAIN_DB,
                    backup.path().join("runs.sqlite3"),
                    None::<fn(rusqlite::backup::Progress)>,
                )?;
                let _ = backup.keep();
            }
            (APP, 17) => {}
            _ => return Err(StoreError::Unsupported),
        }
        // v1 只有节点历史。修复表和版本必须同时写入或同时回滚。
        if version < 2 {
            tx.execute_batch(include_str!("repairs.sql"))?;
            tx.pragma_update(None, "user_version", 2)?;
        }
        if version < 3 {
            tx.execute_batch(include_str!("workflow.sql"))?;
            tx.pragma_update(None, "user_version", 3)?;
        }
        if version < 4 {
            tx.execute_batch(include_str!("manuscript.sql"))?;
            tx.pragma_update(None, "user_version", 4)?;
        }
        if version < 5 {
            tx.execute_batch("CREATE TABLE deliveries(event INTEGER PRIMARY KEY REFERENCES workflow(seq),files TEXT NOT NULL) STRICT;")?;
            tx.pragma_update(None, "user_version", 5)?;
        }
        if version < 6 {
            tx.execute_batch(
                "CREATE TABLE publication(id INTEGER PRIMARY KEY CHECK(id=1),
                command TEXT NOT NULL, fingerprint TEXT NOT NULL, expected INTEGER NOT NULL,
                undo TEXT NOT NULL) STRICT;",
            )?;
            tx.pragma_update(None, "user_version", 6)?;
        }
        if version < 7 {
            tx.execute_batch(include_str!("knowledge.sql"))?;
            tx.pragma_update(None, "user_version", 7)?;
        }
        if version < 8 {
            tx.execute_batch(
                "CREATE TABLE recipes(version INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;",
            )?;
            tx.pragma_update(None, "user_version", 8)?;
        }
        if version < 9 {
            tx.execute_batch("CREATE TABLE sessions(id INTEGER PRIMARY KEY AUTOINCREMENT,run INTEGER NOT NULL REFERENCES workflow(seq),at INTEGER NOT NULL,title TEXT NOT NULL,body TEXT NOT NULL,checksum TEXT NOT NULL) STRICT;")?;
            tx.pragma_update(None, "user_version", 9)?;
        }
        if version < 10 {
            tx.execute_batch("CREATE TABLE resume(id INTEGER PRIMARY KEY CHECK(id=1),body TEXT NOT NULL,checksum TEXT NOT NULL) STRICT;")?;
            tx.pragma_update(None, "user_version", 10)?;
        }
        if version < 11 {
            tx.execute_batch(include_str!("node_logs.sql"))?;
            tx.pragma_update(None, "user_version", 11)?;
        }
        if version < 12 {
            // 仅追加管理字段，保持旧会话正文和校验摘要原样。
            tx.execute_batch("ALTER TABLE sessions ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1));
                ALTER TABLE sessions ADD COLUMN archived INTEGER NOT NULL DEFAULT 0 CHECK(archived IN (0,1));
                ALTER TABLE sessions ADD COLUMN revision INTEGER NOT NULL DEFAULT 0 CHECK(revision>=0);")?;
            tx.pragma_update(None, "user_version", 12)?;
        }
        if version < 13 {
            // 角色按项目独立保存，已有会话、知识与冻结计划无需回填。
            tx.execute_batch("CREATE TABLE profiles(id INTEGER PRIMARY KEY AUTOINCREMENT,
                revision INTEGER NOT NULL CHECK(revision>0),body TEXT NOT NULL,checksum TEXT NOT NULL) STRICT;")?;
            tx.pragma_update(None, "user_version", 13)?;
        }
        if version < 14 {
            // 初始模板 v0 在内核生成，故按版本索引，不要求 recipes 中存在对应行。
            tx.execute_batch("CREATE TABLE layouts(version INTEGER PRIMARY KEY CHECK(version>=0),
                revision INTEGER NOT NULL CHECK(revision>0),body TEXT NOT NULL,checksum TEXT NOT NULL) STRICT;")?;
            tx.pragma_update(None, "user_version", 14)?;
        }
        if version < 15 {
            // 项目目录只保存可复用定义。运行从冻结图读取，不关联此表的生命周期。
            tx.execute_batch("CREATE TABLE blueprints(id INTEGER PRIMARY KEY AUTOINCREMENT,
                revision INTEGER NOT NULL CHECK(revision>0),body TEXT NOT NULL,checksum TEXT NOT NULL) STRICT;")?;
            tx.pragma_update(None, "user_version", 15)?;
        }
        if version < 16 {
            tx.execute_batch(include_str!("audit.sql"))?;
            tx.pragma_update(None, "user_version", 16)?;
        }
        if version < 17 {
            tx.execute_batch("CREATE TABLE bookmarks(id INTEGER PRIMARY KEY AUTOINCREMENT, origin TEXT NOT NULL,space TEXT NOT NULL,member TEXT NOT NULL,name TEXT NOT NULL,UNIQUE(origin,space,member)) STRICT;")?;
            tx.pragma_update(None, "user_version", 17)?;
        }
        let audit = crate::audit::Identity::read(&tx)?;
        let pending: Option<i64> = tx
            .query_row("SELECT id FROM attempts WHERE state='running'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(id) = pending {
            tx.execute("UPDATE attempts SET state='interrupted' WHERE id=?", [id])?;
            append(&tx, id, "interrupted", "上次检查中断，结果未知")?;
        }
        tx.commit()?;
        let mut store = Self {
            db,
            identity,
            audit,
            _lock: lock,
        };
        store.recover_set(root)?;
        store.recover_operation()?;
        Ok(store)
    }

    /// 以客户端编号去重，以预期项目版本排除迟到操作。仅能重试最新失败或中断节点。
    ///
    /// # Errors
    /// 参数复用、版本冲突、节点不匹配或已有未结算尝试时拒绝执行。
    pub fn begin(
        &mut self,
        node: Node,
        command: &str,
        expected: i64,
        retry: bool,
    ) -> Result<AttemptKey, StoreError> {
        if command.is_empty()
            || command.len() > 80
            || !command
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err(StoreError::Unsupported);
        }
        let tx = self.db.transaction()?;
        let existing=tx.query_row("SELECT a.id,r.node,a.expected,a.retry FROM attempts a JOIN runs r ON r.id=a.run WHERE a.command=?",[command],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,bool>(3)?))).optional()?;
        let key = |id, fresh| AttemptKey {
            id,
            fresh,
            command: command.into(),
            project: self.identity.clone(),
        };
        if let Some((id, name, version, again)) = existing {
            if name != node.name() || version != expected || again != retry {
                return Err(StoreError::Unsupported);
            }
            return Ok(key(id, false));
        }
        let current: i64 =
            tx.query_row("SELECT coalesce(max(seq),0) FROM events", [], |r| r.get(0))?;
        if expected != current {
            return Err(StoreError::Busy);
        }
        let run = if retry {
            tx.query_row("SELECT a.run FROM attempts a JOIN events e ON e.attempt=a.id JOIN runs r ON r.id=a.run WHERE e.seq=? AND a.state IN ('failed','interrupted') AND r.node=?",params![expected,node.name()],|r|r.get(0)).optional()?.ok_or(StoreError::Unsupported)?
        } else {
            tx.execute("INSERT INTO runs(node) VALUES(?)", [node.name()])?;
            tx.last_insert_rowid()
        };
        tx.execute(
            "INSERT INTO attempts(run,command,expected,retry,state) VALUES(?,?,?,?,'running')",
            params![run, command, expected, retry],
        )?;
        let id = tx.last_insert_rowid();
        append(&tx, id, "running", "")?;
        tx.commit()?;
        Ok(key(id, true))
    }

    /// 使用原始执行资格提交一次结果，禁止迟到回包覆盖历史。
    ///
    /// # Errors
    /// 已结算、跨项目、重复执行或过大摘要导致写入失败。
    pub fn finish(
        &mut self,
        key: AttemptKey,
        result: ResultKind,
        detail: &str,
    ) -> Result<(), StoreError> {
        if !key.fresh || key.project != self.identity || detail.len() > 16384 {
            return Err(StoreError::Unsupported);
        }
        let state = match result {
            ResultKind::Finished => "finished",
            ResultKind::Blocked => "blocked",
            ResultKind::Failed => "failed",
        };
        let tx = self.db.transaction()?;
        if tx.execute(
            "UPDATE attempts SET state=? WHERE id=? AND command=? AND state='running'",
            params![state, key.id, key.command],
        )? != 1
        {
            return Err(StoreError::Busy);
        }
        append(&tx, key.id, state, detail)?;
        tx.commit()?;
        Ok(())
    }

    /// 获取给定游标之前最近的 30 条事件，首屏传空值。版本始终对应项目当前末尾。
    ///
    /// # Errors
    /// 任何行损坏或查询失败均拒绝显示不完整快照。
    pub fn snapshot(&self, before: Option<i64>) -> Result<Snapshot, StoreError> {
        let version = self
            .db
            .query_row("SELECT coalesce(max(seq),0) FROM events", [], |r| r.get(0))?;
        let mut q=self.db.prepare("SELECT seq,run,node,attempt,kind,at_ms,detail FROM events e JOIN attempts a ON a.id=e.attempt JOIN runs r ON r.id=a.run WHERE seq<? ORDER BY seq DESC LIMIT 30")?;
        let events = q
            .query_map([before.unwrap_or(i64::MAX)], read_event)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Snapshot {
            version,
            events,
            repairs: self.active_repairs()?,
        })
    }
}

/// 从固定投影恢复事件，顺序与快照查询列一致。
///
/// # Errors
/// 无法解释的列类型直接传给存储层。
fn read_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunEvent> {
    Ok(RunEvent {
        seq: row.get(0)?,
        run: row.get(1)?,
        node: row.get(2)?,
        attempt: row.get(3)?,
        kind: row.get(4)?,
        at: row.get(5)?,
        detail: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 同项目排他，不同项目独立，命令幂等，重启仅记录一次中断。
    #[test]
    fn restore_and_retry() {
        let base = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let open = || ProjectStore::open(base.path(), root.path()).unwrap();
        let mut s = open();
        assert!(matches!(
            ProjectStore::open(base.path(), root.path()),
            Err(StoreError::Busy)
        ));
        let key = s.begin(Node::Inventory, "check", 0, false).unwrap();
        assert!(!s.begin(Node::Inventory, "check", 0, false).unwrap().fresh);
        assert!(s.begin(Node::Contracts, "check", 0, false).is_err());
        assert_eq!(
            ProjectStore::open(base.path(), base.path())
                .unwrap()
                .snapshot(None)
                .unwrap()
                .version,
            0
        );
        drop(s);
        assert_eq!(open().snapshot(None).unwrap().version, 2);
        let mut s = open();
        assert!(s.finish(key, ResultKind::Finished, "迟到").is_err());
        assert!(s.begin(Node::Inventory, "retry", 0, true).is_err());
        let retry = s.begin(Node::Inventory, "retry", 2, true).unwrap();
        s.finish(retry, ResultKind::Finished, "完成").unwrap();
        let snap = s.snapshot(None).unwrap();
        assert_eq!(snap.version, 4);
        assert!(snap.events.iter().all(|e| e.run == 1));
        assert_eq!(s.snapshot(Some(3)).unwrap().events[0].kind, "interrupted");
    }
    /// 模拟其他线程启动子进程期间暂存的重复文件句柄。持锁期间仍拒绝重入，关闭后立即允许恢复。
    #[cfg(unix)]
    #[test]
    fn reopen_while_duplicate_handle_survives() {
        let dir = tempfile::tempdir().unwrap();
        let open = || ProjectStore::open(dir.path(), dir.path());
        let store = open().unwrap();
        let duplicate = store._lock.0.try_clone().unwrap();
        assert!(matches!(open(), Err(StoreError::Busy)));
        drop(store);
        let reopened = open().unwrap();
        drop(duplicate);
        assert!(matches!(open(), Err(StoreError::Busy)));
        drop(reopened);
        assert!(open().is_ok());
    }

    /// 事件写入失败时不能单独更新尝试状态，未知库版本不能被覆盖。
    #[test]
    fn rollback_and_version() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = ProjectStore::open(dir.path(), dir.path()).unwrap();
        let key = s.begin(Node::Inventory, "a", 0, false).unwrap();
        s.db.execute_batch("CREATE TEMP TRIGGER fail BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
        assert!(s.finish(key, ResultKind::Finished, "").is_err());
        assert_eq!(
            s.db.query_row("SELECT state FROM attempts", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "running"
        );
        s.db.pragma_update(None, "user_version", 99).unwrap();
        drop(s);
        assert!(matches!(
            ProjectStore::open(dir.path(), dir.path()),
            Err(StoreError::Unsupported)
        ));
    }
}
