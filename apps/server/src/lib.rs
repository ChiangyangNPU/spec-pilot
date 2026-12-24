//! 自托管单项目空间。HTTP 与本机管理命令共享同一事务入口，数据库不与桌面工程库共用。
#![deny(missing_docs)]
mod comments;
mod directory;
mod http;
mod review;
pub use http::{serve, serve_projects};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use specpilot_core::{
    audit::valid_hex,
    team::{allowed_origin, member_name, Link, Request, Role, Workspace},
};
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

/// 独立的 SPTM 数据库标记。
const APP: i32 = 0x5350544d;

/// 外部只看固定错误分类，避免泄露文件、SQL、记录和认证材料。
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// 凭据、身份或空间不一致。
    Denied,
    /// 版本冲突或重复发布。
    Conflict,
    /// 参数无效。
    Invalid,
    /// 文件、运行时或数据库不可用。
    Storage,
}
impl From<rusqlite::Error> for Error {
    /// 不把 SQL 细节转发给网络调用者。
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

/// 本机管理员指定的空间库位置。每个请求使用独立连接。
#[derive(Clone)]
pub struct Service(PathBuf);

/// 从系统随机源生成十六进制标识。失败时不发行任何身份。
///
/// # Errors
/// 系统熵源不可用时返回存储错误。
fn random<const N: usize>() -> Result<String, Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Error::Storage)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// 高熵凭证只存摘要，明文仅进入新建的连接文件。
fn hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

/// 只允许管理员指定的新文件。Unix 上即使默认掩码宽松也只对所有者开放。
///
/// # Errors
/// 已存在、目录不可写等情况不覆盖目标。
fn create(path: &Path) -> Result<File, Error> {
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| Error::Storage)
}

impl Service {
    /// 为一个新项目创建独立的空间与成员表。失败保留现场，管理员需另选空位置。
    ///
    /// # Errors
    /// 文件已存在、初始化失败或随机数不可用时不启动服务。
    pub fn init(path: &Path) -> Result<Self, Error> {
        drop(create(path)?);
        let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db.transaction()?;
        tx.pragma_update(None, "application_id", APP)?;
        tx.execute_batch("PRAGMA user_version=1;
            CREATE TABLE space(id TEXT PRIMARY KEY NOT NULL);
            CREATE TABLE members(name TEXT PRIMARY KEY NOT NULL, credential TEXT UNIQUE);
            CREATE TABLE events(version INTEGER PRIMARY KEY,member TEXT NOT NULL REFERENCES members(name),revision TEXT NOT NULL,at INTEGER NOT NULL);")?;
        tx.execute("INSERT INTO space VALUES(?)", [random::<16>()?])?;
        tx.execute_batch(review::UPGRADE)?;
        tx.execute_batch(review::GIT)?;
        tx.execute_batch(comments::UPGRADE)?;
        tx.execute_batch(directory::UPGRADE)?;
        tx.execute_batch(comments::THREADS)?;
        tx.commit()?;
        Self::open(path)
    }

    /// 管理员停服备份后显式升级 v1 至 v5 空间，不更改已有凭据或事件序号。
    ///
    /// # Errors
    /// 错误来源、不支持的版本 或结构不兼容时拒绝升级。
    pub fn upgrade(path: &Path) -> Result<(), Error> {
        let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.execute_batch("PRAGMA foreign_keys=ON;PRAGMA trusted_schema=OFF;")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app: i32 = tx.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if app != APP || !matches!(version, 1..=5) {
            return Err(Error::Storage);
        }
        let space: String = tx.query_row(
            "SELECT id FROM space WHERE (SELECT count(*) FROM space)=1",
            [],
            |r| r.get(0),
        )?;
        if !valid_hex(&space, 32) {
            return Err(Error::Storage);
        }
        if version == 1 {
            tx.execute_batch(review::UPGRADE)?;
        }
        if version < 3 {
            tx.execute_batch(review::GIT)?;
        }
        if version < 4 {
            tx.execute_batch(comments::UPGRADE)?;
        }
        if version < 5 {
            tx.execute_batch(directory::UPGRADE)?;
        }
        tx.execute_batch(comments::THREADS)?;
        review::history(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// 验证现有库，启动和每次访问都不会隐式创建或迁移。
    ///
    /// # Errors
    /// 库不存在、协议错误或身份损坏时拒绝。
    pub fn open(path: &Path) -> Result<Self, Error> {
        let service = Self(path.to_owned());
        service.connection()?;
        Ok(service)
    }

    /// 校验库标识、版本及唯一空间号，禁止把个人工程库作为服务端数据。
    ///
    /// # Errors
    /// 空间信息缺失或 SQLite 操作失败时整体拒绝。
    fn connection(&self) -> Result<(Connection, String), Error> {
        let db = Connection::open_with_flags(&self.0, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.execute_batch("PRAGMA foreign_keys=ON;PRAGMA trusted_schema=OFF;")?;
        let app: i32 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if (app, version) != (APP, 6) {
            return Err(Error::Storage);
        }
        let space: String = db.query_row(
            "SELECT id FROM space WHERE (SELECT count(*) FROM space)=1",
            [],
            |r| r.get(0),
        )?;
        if !valid_hex(&space, 32) {
            return Err(Error::Storage);
        }
        Ok((db, space))
    }

    /// 给成员签发或轮换连接文件。文件同步完成后才提交事务并使旧令牌失效。
    ///
    /// # Errors
    /// 地址、成员名不合规或文件写入失败时不改变原授权。
    pub fn issue(&self, member: &str, origin: &str, path: &Path) -> Result<(), Error> {
        self.grant(member, origin, path, Role::Publisher)
    }

    /// 按固定角色发行凭据，同名成员只允许原角色轮换。
    ///
    /// # Errors
    /// 跨角色覆盖、文件冲突或地址非法时不改变既有授权。
    pub fn grant(&self, member: &str, origin: &str, path: &Path, role: Role) -> Result<(), Error> {
        let url = url::Url::parse(origin).map_err(|_| Error::Invalid)?;
        if !member_name(member) || !allowed_origin(origin, &url.origin().ascii_serialization()) {
            return Err(Error::Invalid);
        }
        let (mut db, space) = self.connection()?;
        let token = random::<32>()?;
        let tx = db.transaction()?;
        if tx.execute("INSERT INTO members(name,credential,reviewer) VALUES(?,?,?) ON CONFLICT(name) DO UPDATE SET credential=excluded.credential WHERE reviewer=excluded.reviewer",params![member,hash(&token),role==Role::Reviewer])?!=1{return Err(Error::Denied)}
        let link = Link {
            format: 1,
            space,
            origin: origin.into(),
            member: member.into(),
            token,
        };
        let mut file = create(path)?;
        let bytes = serde_json::to_vec(&link).map_err(|_| Error::Storage)?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| Error::Storage)?;
        tx.commit()?;
        Ok(())
    }

    /// 本机停用成员凭证，保留具名历史。
    ///
    /// # Errors
    /// 目标无有效授权或数据库不可写时拒绝。
    pub fn revoke(&self, member: &str) -> Result<(), Error> {
        let (mut db, _) = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute(
            "UPDATE members SET credential=NULL WHERE name=? AND credential IS NOT NULL",
            [member],
        )? != 1
        {
            return Err(Error::Invalid);
        }
        review::invalidate(&tx, member)?;
        tx.commit()?;
        Ok(())
    }

    /// 先取得写事务再认证和比较，避免撤权或并发发布越过已读版本。
    ///
    /// # Errors
    /// 跨空间、撤权、旧版本或重复分享均不会追加事件。
    pub fn exchange(&self, token: &str, request: Request) -> Result<Workspace, Error> {
        let (mut db, space) = self.connection()?;
        if request.space != space || !valid_hex(token, 64) {
            return Err(Error::Denied);
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (member, reviewer): (String, bool) = tx
            .query_row(
                "SELECT name,reviewer FROM members WHERE credential=?",
                [hash(token)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        let role = if reviewer {
            Role::Reviewer
        } else {
            Role::Publisher
        };
        review::apply(&tx, &member, role, request.intent)?;
        let entries = review::history(&tx)?;
        let workspace = Workspace {
            directory: directory::read(&tx, Some(80))?,
            space,
            member,
            role,
            entries,
            publication: comments::publication(&tx)?,
            comments: comments::history(&tx)?,
            issues: comments::issues(&tx)?,
        };
        if !workspace.directory.valid(&workspace.member, role) || !workspace.discussion_valid() {
            return Err(Error::Storage);
        }
        tx.commit()?;
        Ok(workspace)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use specpilot_core::team::Intent;

    /// 同一基线的两个写者只允许一个成功，跨空间、丢失旧凭证和未知版本不得写入。
    #[test]
    fn atomic_revisions_and_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.db");
        let service = Service::init(&path).unwrap();
        assert!(Service::init(&path).is_err());
        let issue = |file: &str| {
            let file = dir.path().join(file);
            service
                .issue("author", "https://example.org", &file)
                .unwrap();
            serde_json::from_slice::<Link>(&std::fs::read(file).unwrap()).unwrap()
        };
        let link = issue("first.spteam");
        let request = |intent| Request {
            space: link.space.clone(),
            intent,
        };
        let other = Service::init(&dir.path().join("other.db")).unwrap();
        assert_eq!(
            other.exchange(&link.token, request(Intent::Read)).err(),
            Some(Error::Denied)
        );
        std::thread::scope(|scope| {
            let attempt = |revision| {
                service
                    .exchange(
                        &link.token,
                        request(Intent::Publish {
                            commit: None,
                            expected: 0,
                            revision,
                        }),
                    )
                    .map(|space| space.version())
            };
            let first = scope.spawn(move || attempt("a".repeat(64)));
            let second = attempt("b".repeat(64));
            let results = [first.join().unwrap(), second];
            assert!(results.contains(&Ok(1)) && results.contains(&Err(Error::Conflict)));
        });
        let new = issue("new.spteam");
        assert!(service
            .exchange(&link.token, request(Intent::Read))
            .is_err());
        let reopened = Service::open(&path).unwrap();
        let head = reopened
            .exchange(&new.token, request(Intent::Read))
            .unwrap();
        assert!(head.matches(&new));
        assert_eq!(head.version(), 1);
        assert!(service
            .issue(
                "author",
                "https://example.org",
                &dir.path().join("new.spteam")
            )
            .is_err());
        assert!(service.exchange(&new.token, request(Intent::Read)).is_ok());
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(Service::open(&path).is_err());
    }
}
