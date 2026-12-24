//! 在认证事务内维护追加式空间事件。只读取最近二十项，每项都可独立说明所见状态。
use crate::{Error, Role};
use rusqlite::{params, Connection, Transaction};
use specpilot_core::{
    audit::valid_hex,
    team::{Decision, Entry, Intent, Kind},
};

/// 从 v1 起保留发布人原名和历史。迁移与建库采用同一份 SQL。
pub(super) const UPGRADE: &str =
    "ALTER TABLE members ADD COLUMN reviewer INTEGER NOT NULL DEFAULT 0 CHECK(reviewer IN (0,1));
ALTER TABLE events ADD COLUMN author TEXT REFERENCES members(name);
ALTER TABLE events ADD COLUMN reviewer TEXT REFERENCES members(name);
ALTER TABLE events ADD COLUMN kind TEXT NOT NULL DEFAULT 'Published';
UPDATE events SET author=member;
PRAGMA user_version=2;";

/// 读取固定窗口，拒绝未知事件和参与人不一致的历史。
///
/// # Errors
/// 损坏记录不得当作空空间继续写入。
pub(super) fn history(db: &Connection) -> Result<Vec<Entry>, Error> {
    let entries=db.prepare("SELECT version,member,revision,at,author,reviewer,kind FROM events ORDER BY version DESC LIMIT 20")?
        .query_map([],|r|{
            let kind=match r.get::<_,String>(6)?.as_str(){
                "Published"=>Kind::Published,"Assigned"=>Kind::Assigned,"Approved"=>Kind::Approved,
                "Rejected"=>Kind::Rejected,"Revoked"=>Kind::Revoked,_=>return Err(rusqlite::Error::InvalidQuery),
            };
            Ok(Entry{version:r.get(0)?,member:r.get(1)?,revision:r.get(2)?,at:r.get(3)?,author:r.get(4)?,reviewer:r.get(5)?,kind})
        })?.collect::<Result<Vec<_>,_>>()?;
    if entries
        .iter()
        .any(|e| !e.valid() || !valid_hex(&e.revision, 64))
    {
        return Err(Error::Storage);
    }
    Ok(entries)
}

/// 仅撤销当前有效任务或通过决定。普通成员停用不会干扰无关的待审核修订。
///
/// # Errors
/// 数据库异常时撤权与失效事件一起回滚。
pub(super) fn invalidate(tx: &Transaction<'_>, member: &str) -> Result<(), Error> {
    if let Some(entry) = history(tx)?.first() {
        if matches!(entry.kind, Kind::Assigned | Kind::Approved)
            && (entry.author == member || entry.reviewer.as_deref() == Some(member))
        {
            tx.execute("INSERT INTO events(member,revision,at,author,reviewer,kind) VALUES(?,?,unixepoch(),?,?,'Revoked')",params![member,entry.revision,entry.author,entry.reviewer])?;
        }
    }
    Ok(())
}

/// 发布新修订清空全部旧评审。指派和决定只允许作用于当前版本与材料。
///
/// # Errors
/// 过期、重复、角色或成员权限不匹配时终止。调用者拥有唯一提交权。
pub(super) fn apply(
    tx: &Transaction<'_>,
    member: &str,
    role: Role,
    intent: Intent,
) -> Result<(), Error> {
    let recent = history(tx)?;
    let latest = recent.first();
    let (revision, author, reviewer, kind) = match intent {
        Intent::Read => return Ok(()),
        Intent::Publish { expected, revision } => {
            if role != Role::Publisher {
                return Err(Error::Denied);
            }
            if !valid_hex(&revision, 64) {
                return Err(Error::Invalid);
            }
            if latest.map_or(0, |e| e.version) != expected
                || latest.is_some_and(|e| e.revision == revision)
            {
                return Err(Error::Conflict);
            }
            (revision, member, None, "Published")
        }
        Intent::Review {
            expected,
            revision,
            decision,
        } => {
            let e = latest
                .filter(|e| e.version == expected && e.revision == revision)
                .ok_or(Error::Conflict)?;
            if !e.allows(member, role, &decision) {
                return Err(Error::Denied);
            }
            let (name, kind) = match decision {
                Decision::Assign { reviewer } => {
                    let enabled:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM members WHERE name=? AND credential IS NOT NULL AND reviewer=1)",[&reviewer],|r|r.get(0))?;
                    if !enabled {
                        return Err(Error::Denied);
                    }
                    (reviewer, "Assigned")
                }
                Decision::Approve => (member.to_owned(), "Approved"),
                Decision::Reject => (member.to_owned(), "Rejected"),
            };
            (revision, e.author.as_str(), Some(name), kind)
        }
    };
    tx.execute(
        "INSERT INTO events(member,revision,at,author,reviewer,kind) VALUES(?,?,unixepoch(),?,?,?)",
        params![member, revision, author, reviewer, kind],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Service;
    use specpilot_core::team::{Link, Request};

    /// 历史分享保留原作者和版本，升级不允许再次执行或隐式重置。
    #[test]
    fn preserve_v1() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v1.db");
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "application_id", crate::APP)
            .unwrap();
        db.execute_batch("PRAGMA user_version=1;CREATE TABLE space(id TEXT); INSERT INTO space VALUES(lower(hex(randomblob(16))));
            CREATE TABLE members(name TEXT PRIMARY KEY,credential TEXT UNIQUE);
            INSERT INTO members VALUES('alice',NULL);
            CREATE TABLE events(version INTEGER PRIMARY KEY,member TEXT,revision TEXT,at INTEGER);
            INSERT INTO events VALUES(1,'alice',lower(hex(randomblob(32))),100);").unwrap();
        assert!(Service::open(&path).is_err());
        Service::upgrade(&path).unwrap();
        assert!(Service::upgrade(&path).is_err());
        let entries = history(&db).unwrap();
        assert_eq!(entries[0].author, "alice");
        assert_eq!(entries[0].kind, Kind::Published);
        assert_eq!(entries[0].version, 1);
    }

    /// 白盒验证每个状态与服务端角色，不允许改派后冒领、复用决定或撤权后恢复旧任务。
    #[test]
    fn assignment_and_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reviews.db");
        let service = Service::init(&path).unwrap();
        let issue = |name: &str, role: Role, file: &str| {
            let file = dir.path().join(file);
            service
                .grant(name, "https://example.org", &file, role)
                .unwrap();
            serde_json::from_slice::<Link>(&std::fs::read(file).unwrap()).unwrap()
        };
        let a = issue("alice", Role::Publisher, "a");
        let b = issue("bob", Role::Reviewer, "b");
        let c = issue("carol", Role::Reviewer, "c");
        assert_eq!(
            service.issue("bob", "https://example.org", &dir.path().join("bad")),
            Err(Error::Denied)
        );
        let send = |link: &Link, intent| {
            service.exchange(
                &link.token,
                Request {
                    space: link.space.clone(),
                    intent,
                },
            )
        };
        let publish = |n, text: &str| Intent::Publish {
            expected: n,
            revision: text.repeat(64),
        };
        let task = |n, text: &str, decision| Intent::Review {
            expected: n,
            revision: text.repeat(64),
            decision,
        };
        let assign = |name: &str| Decision::Assign {
            reviewer: name.into(),
        };
        assert!(send(&b, publish(0, "a")).is_err());
        send(&a, publish(0, "a")).unwrap();
        assert!(send(&a, task(1, "a", assign("alice"))).is_err());
        assert!(send(&a, task(1, "a", assign("missing"))).is_err());
        send(&a, task(1, "a", assign("bob"))).unwrap();
        assert!(send(&a, task(2, "a", Decision::Approve)).is_err());
        assert!(send(&c, task(2, "a", Decision::Approve)).is_err());
        send(&a, task(2, "a", assign("carol"))).unwrap();
        assert!(send(&b, task(2, "a", Decision::Approve)).is_err());
        let accepted = send(&c, task(3, "a", Decision::Approve)).unwrap();
        assert_eq!(accepted.entries[0].kind, Kind::Approved);
        assert!(accepted.matches(&c));
        assert!(send(&c, task(4, "a", Decision::Approve)).is_err());
        let newer = send(&a, publish(4, "b")).unwrap();
        assert_eq!(newer.entries[0].kind, Kind::Published);
        assert!(newer.entries[0].reviewer.is_none());
        send(&a, task(5, "b", assign("bob"))).unwrap();
        assert!(send(&b, task(6, "a", Decision::Approve)).is_err());
        service.revoke("bob").unwrap();
        assert!(send(&b, task(6, "b", Decision::Approve)).is_err());
        let b = issue("bob", Role::Reviewer, "b2");
        assert!(send(&b, task(7, "b", Decision::Approve)).is_err());
        send(&a, task(7, "b", assign("bob"))).unwrap();
        let rejected = send(&b, task(8, "b", Decision::Reject)).unwrap();
        assert_eq!(rejected.entries[0].kind, Kind::Rejected);
        assert!(send(&a, task(9, "b", assign("carol"))).is_err());
        send(&a, publish(9, "c")).unwrap();
        send(&a, task(10, "c", assign("carol"))).unwrap();
        send(&c, task(11, "c", Decision::Approve)).unwrap();
        service.revoke("alice").unwrap();
        let final_view = send(&c, Intent::Read).unwrap();
        assert_eq!(final_view.entries[0].kind, Kind::Revoked);
        assert!(final_view.matches(&c));
    }
}
