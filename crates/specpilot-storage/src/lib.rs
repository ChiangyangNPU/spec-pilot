//! 内置执行器自检的运行与事件存储。独占锁覆盖完整执行周期，SQLite 事务仅覆盖状态转换。
//! 不保存项目目录、诊断正文或个人偏好。外部 Agent 运行需要单独的恢复与授权协议。

#![deny(missing_docs)]
pub mod approval;
mod audit;
pub mod blueprints;
pub mod bookmarks;
mod changes;
pub mod collaboration;
pub mod dashboard;
pub mod drafts;
pub mod knowledge;
pub mod layout;
pub mod manuscript;
pub mod node_logs;
pub mod nodes;
pub mod operation;
pub mod pipeline;
pub mod profiles;
pub mod project;
pub mod recent;
pub mod recipe;
pub mod repairs;
pub mod resume;
pub mod schedule;
pub mod sessions;
pub mod template;
pub mod trace;
pub mod workflow;

use rusqlite::{params, Connection};
use serde::Serialize;
use specpilot_executor::{Execution, Outcome};
use std::{
    fs::{self, File},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

/// 本应用的自检数据库标识，对应 ASCII 的 SPPR。
const APPLICATION_ID: i32 = 0x53505052;
/// 当前唯一可写的库版本，不允许静默升级或覆盖未来版本。
const VERSION: i32 = 1;

/// 存储错误的业务类别。底层路径和 SQL 不跨桌面命令边界。
#[derive(Debug, Eq, PartialEq)]
pub enum StoreError {
    /// 其他操作或实例仍持有运行锁。
    Busy,
    /// 待恢复的变更集遇到外部修改或损坏记录，禁止继续写入。
    Recovery,
    /// 文件系统或数据库操作失败。
    Unavailable,
    /// 文件来源、协议版本或记录内容无法识别。
    Unsupported,
}

impl From<rusqlite::Error> for StoreError {
    /// 数据库异常不能降级为空历史或触发重建。
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

/// 同一应用目录中的自检会话。先关闭数据库再释放文件锁。
pub struct ProbeStore {
    /// 仅由当前持锁线程使用的连接。
    db: Connection,
    /// 保持文件句柄以占有跨实例的运行资格。
    _lock: File,
}

/// 仅允许一次结算的执行资格。中途释放后，下次打开会把未结算尝试标为中断。
pub struct Attempt {
    /// 将连接和文件锁一并交给执行任务。
    store: ProbeStore,
    /// 数据库生成的单调编号，与界面取消操作使用的临时编号无关。
    id: i64,
}

/// 最近的自检记录。中断时缺少观测，不能填入虚构的退出码或耗时。
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    /// 当前数据库内的持久编号。
    pub id: i64,
    /// 尝试登记时的 Unix 毫秒数。
    pub started_ms: i64,
    /// 实际进程观测，中断时为空。
    pub outcome: Option<Outcome>,
    /// 已取得的执行时长，中断时为空。
    pub elapsed_ms: Option<u64>,
}

impl ProbeStore {
    /// 为本地应用数据目录取得独占锁，校验协议并恢复上次未提交结果的记录。
    ///
    /// # Errors
    ///
    /// 目录不可用、并发冲突、非本应用数据库或未知版本时拒绝执行。
    pub fn open(directory: &Path) -> Result<Self, StoreError> {
        fs::create_dir_all(directory).map_err(|_| StoreError::Unavailable)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(directory.join("probes.lock"))
            .map_err(|_| StoreError::Unavailable)?;
        lock.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => StoreError::Busy,
            std::fs::TryLockError::Error(_) => StoreError::Unavailable,
        })?;
        let mut db = Connection::open(directory.join("probes.sqlite3"))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
        let tx = db.transaction()?;
        let app: i32 = tx.query_row("PRAGMA application_id", [], |row| row.get(0))?;
        let version: i32 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if (app, version) == (0, 0) {
            let count: i64 =
                tx.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
            if count != 0 {
                return Err(StoreError::Unsupported);
            }
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", VERSION)?;
        } else if (app, version) != (APPLICATION_ID, VERSION) {
            return Err(StoreError::Unsupported);
        }
        // 独占锁证明旧宿主已释放记录写入权。只记录观测丢失，不推断子进程实际生死。
        tx.execute_batch(
            "INSERT INTO events(run_id, seq, kind) SELECT id, 2, 'interrupted' FROM runs WHERE state='running';
             UPDATE runs SET state='interrupted' WHERE state='running';"
        )?;
        tx.commit()?;
        Ok(Self { db, _lock: lock })
    }

    /// 登记一次新尝试并转移运行锁，成功提交前不得启动子进程。
    ///
    /// # Errors
    ///
    /// 无法取得时间或提交起始事务时拒绝本次执行。
    pub fn start(mut self) -> Result<Attempt, StoreError> {
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| StoreError::Unavailable)?
            .as_millis() as i64;
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO runs(started_ms, node_version, state) VALUES (?1, 1, 'running')",
            [started],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO events(run_id, seq, kind) VALUES (?1, 1, 'started')",
            [id],
        )?;
        tx.commit()?;
        Ok(Attempt { store: self, id })
    }

    /// 按登记顺序返回最近五次终态，避免系统时间调整改变顺序。
    ///
    /// # Errors
    ///
    /// 遇到格式异常或未知状态时拒绝整次查询，防止把损坏的证据当作中断或成功。
    pub fn recent(&self) -> Result<Vec<Record>, StoreError> {
        let mut query = self.db.prepare(
            "SELECT id, started_ms, state, outcome, elapsed_ms FROM runs ORDER BY id DESC LIMIT 5",
        )?;
        let mut rows = query.query([])?;
        let mut records = Vec::new();
        while let Some(row) = rows.next()? {
            let state: String = row.get(2)?;
            let saved: Option<String> = row.get(3)?;
            let elapsed_ms = row
                .get::<_, Option<i64>>(4)?
                .map(u64::try_from)
                .transpose()
                .map_err(|_| StoreError::Unsupported)?;
            let outcome = match (state.as_str(), saved, elapsed_ms) {
                ("recorded", Some(json), Some(_)) => {
                    Some(serde_json::from_str(&json).map_err(|_| StoreError::Unsupported)?)
                }
                ("interrupted", None, None) => None,
                _ => return Err(StoreError::Unsupported),
            };
            records.push(Record {
                id: row.get(0)?,
                started_ms: row.get(1)?,
                outcome,
                elapsed_ms,
            });
        }
        Ok(records)
    }
}

impl Attempt {
    /// 提交本次观测和对应的终态事件，再释放锁。仅存储结构化状态与耗时。
    ///
    /// # Errors
    ///
    /// 运行编号失效、序列化或提交失败时回滚整个转换，调用方仍可展示内存中的本次结果。
    pub fn finish(mut self, result: &Execution) -> Result<(), StoreError> {
        let outcome =
            serde_json::to_string(&result.outcome).map_err(|_| StoreError::Unsupported)?;
        let tx = self.store.db.transaction()?;
        if tx.execute(
            "UPDATE runs SET state='recorded', outcome=?1, elapsed_ms=?2 WHERE id=?3 AND state='running'",
            params![outcome, i64::try_from(result.elapsed_ms).map_err(|_| StoreError::Unsupported)?, self.id],
        )? != 1 {
            return Err(StoreError::Unsupported);
        }
        tx.execute(
            "INSERT INTO events(run_id, seq, kind) VALUES (?1, 2, 'recorded')",
            [self.id],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
