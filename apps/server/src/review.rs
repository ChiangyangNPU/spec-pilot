//! 在认证事务内维护追加式空间事件。只读取最近二十项，每项都可独立说明所见状态。
use crate::{comments, Error, Role};
use rusqlite::{params, Connection, Transaction};
use specpilot_core::{
    audit::valid_hex,
    team::{commit_id, Decision, Entry, Intent, Kind},
};

/// 从 v1 起保留发布人原名和历史。迁移与建库采用同一份 SQL。
pub(super) const UPGRADE: &str =
    "ALTER TABLE members ADD COLUMN reviewer INTEGER NOT NULL DEFAULT 0 CHECK(reviewer IN (0,1));
ALTER TABLE events ADD COLUMN author TEXT REFERENCES members(name);
ALTER TABLE events ADD COLUMN reviewer TEXT REFERENCES members(name);
ALTER TABLE events ADD COLUMN kind TEXT NOT NULL DEFAULT 'Published';
UPDATE events SET author=member;
PRAGMA user_version=2;";

/// v3 给每条事件保留同一份 Git 关联，既有记录没有关联。
pub(super) const GIT: &str =
    "ALTER TABLE events ADD COLUMN git_commit TEXT; PRAGMA user_version=3;";

/// 读取固定窗口，拒绝未知事件和参与人不一致的历史。
///
/// # Errors
/// 损坏记录不得当作空空间继续写入。
pub(super) fn history(db: &Connection) -> Result<Vec<Entry>, Error> {
    let entries=db.prepare("SELECT version,member,revision,at,author,reviewer,kind,git_commit FROM events ORDER BY version DESC LIMIT 20")?
        .query_map([],|r|{
            let kind=match r.get::<_,String>(6)?.as_str(){
                "Published"=>Kind::Published,"Assigned"=>Kind::Assigned,"Approved"=>Kind::Approved,
                "Rejected"=>Kind::Rejected,"Revoked"=>Kind::Revoked,_=>return Err(rusqlite::Error::InvalidQuery),
            };
            Ok(Entry{commit:r.get(7)?,version:r.get(0)?,member:r.get(1)?,revision:r.get(2)?,at:r.get(3)?,author:r.get(4)?,reviewer:r.get(5)?,kind})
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
            tx.execute("INSERT INTO events(member,revision,at,author,reviewer,kind,git_commit) VALUES(?,?,unixepoch(),?,?,'Revoked',?)",params![member,entry.revision,entry.author,entry.reviewer,entry.commit])?;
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
    let (revision, author, reviewer, kind, commit) = match intent {
        Intent::Read => return Ok(()),
        Intent::Publish {
            expected,
            revision,
            commit,
        } => {
            if role != Role::Publisher {
                return Err(Error::Denied);
            }
            if !valid_hex(&revision, 64) || commit.as_deref().is_some_and(|id| !commit_id(id)) {
                return Err(Error::Invalid);
            }
            if latest.map_or(0, |e| e.version) != expected
                || latest.is_some_and(|e| e.revision == revision)
            {
                return Err(Error::Conflict);
            }
            (revision, member, None, "Published", commit)
        }
        Intent::Discuss {
            expected,
            revision,
            seen,
            change,
        } => {
            comments::check(tx, seen)?;
            let entry = latest
                .filter(|e| e.version == expected && e.revision == revision)
                .ok_or(Error::Conflict)?;
            return comments::discuss(tx, entry, member, role, change);
        }
        Intent::Resubmit {
            expected,
            revision,
            seen,
            commit,
            reviewer,
        } => {
            comments::check(tx, seen)?;
            let old = latest
                .filter(|e| e.kind == Kind::Rejected && e.version == expected)
                .ok_or(Error::Conflict)?;
            if old.author != member
                || old.reviewer.as_ref() != Some(&reviewer)
                || old.commit.is_some() != commit.is_some()
            {
                return Err(Error::Denied);
            }
            // 两次追加共享调用事务。复用发布和指派规则，第二次失败也不会留下孤立发布。
            apply(
                tx,
                member,
                role,
                Intent::Publish {
                    expected,
                    revision: revision.clone(),
                    commit,
                },
            )?;
            return apply(
                tx,
                member,
                role,
                Intent::Review {
                    expected: tx.last_insert_rowid(),
                    revision,
                    seen,
                    decision: Decision::Assign { reviewer },
                },
            );
        }
        Intent::Comment {
            expected,
            revision,
            seen,
            note,
        } => {
            let e = latest
                .filter(|e| e.version == expected && e.revision == revision)
                .ok_or(Error::Conflict)?;
            comments::check(tx, seen)?;
            return comments::append(tx, e, member, role, note);
        }
        Intent::Review {
            expected,
            revision,
            decision,
            seen,
        } => {
            comments::check(tx, seen)?;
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
                Decision::Approve if comments::issues(tx)?.iter().any(|i| !i.resolved) => {
                    return Err(Error::Conflict)
                }
                Decision::Approve => (member.to_owned(), "Approved"),
                Decision::Reject => (member.to_owned(), "Rejected"),
            };
            (
                revision,
                e.author.as_str(),
                Some(name),
                kind,
                e.commit.clone(),
            )
        }
    };
    tx.execute(
        "INSERT INTO events(member,revision,at,author,reviewer,kind,git_commit) VALUES(?,?,unixepoch(),?,?,?,?)",
        params![member, revision, author, reviewer, kind, commit],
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
        assert!(entries[0].commit.is_none());
        assert_eq!(entries[0].kind, Kind::Published);
        assert_eq!(entries[0].version, 1);
    }

    /// v2 空间需显式升级，历史授权和事件号保持不变，非法标识不会产生新事件。
    #[test]
    fn upgrade_v2() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        let service = Service::init(&path).unwrap();
        let file = dir.path().join("file");
        service
            .issue("alice", "https://example.org", &file)
            .unwrap();
        let link: Link = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let db = Connection::open(&path).unwrap();
        db.execute_batch("ALTER TABLE space DROP COLUMN name; DROP TABLE comments; DROP INDEX publications; ALTER TABLE events DROP COLUMN git_commit; PRAGMA user_version=2;
            INSERT INTO events(member,revision,at,author) VALUES('alice',lower(hex(randomblob(32))),123,'alice');").unwrap();
        assert!(Service::open(&path).is_err());
        Service::upgrade(&path).unwrap();
        let request = |intent| Request {
            space: link.space.clone(),
            intent,
        };
        assert!(matches!(
            service.exchange(
                &link.token,
                request(Intent::Publish {
                    expected: 1,
                    revision: "a".repeat(64),
                    commit: Some("HEAD".into())
                })
            ),
            Err(Error::Invalid)
        ));
        let view = service
            .exchange(&link.token, request(Intent::Read))
            .unwrap();
        assert_eq!(view.version(), 1);
        assert!(view.entries[0].commit.is_none());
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
            commit: Some("d".repeat(40)),
            expected: n,
            revision: text.repeat(64),
        };
        let task = |n, text: &str, decision| Intent::Review {
            seen: 0,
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
        use specpilot_core::team::{Assignment, Task};
        assert!(Assignment::from_workspace(&rejected).is_none());
        let returned = send(&a, Intent::Read).unwrap();
        assert_eq!(
            Assignment::from_workspace(&returned).unwrap().resolve(None),
            Task::Revise
        );
        assert!(send(&a, task(9, "b", assign("carol"))).is_err());
        send(&a, publish(9, "c")).unwrap();
        send(&a, task(10, "c", assign("carol"))).unwrap();
        send(&c, task(11, "c", Decision::Approve)).unwrap();
        service.revoke("alice").unwrap();
        let final_view = send(&c, Intent::Read).unwrap();
        assert_eq!(final_view.entries[0].kind, Kind::Revoked);
        assert!(final_view
            .entries
            .iter()
            .all(|e| e.commit == Some("d".repeat(40))));
        assert!(matches!(send(&a, Intent::Read), Err(Error::Denied)));
        assert!(final_view.matches(&c));
    }
}
