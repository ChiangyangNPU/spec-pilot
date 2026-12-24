//! 指派中的双方共享明文意见。与审批事件分表排序，使用同一写事务检查两个版本。
use crate::Error;
use rusqlite::{params, Connection};
use specpilot_core::team::{Comment, Entry, Note, Role};

/// v4 从发布事件回查摘要，评论表无可修改的状态位。
pub(super) const UPGRADE: &str = "
CREATE INDEX publications ON events(kind,version);
CREATE TABLE comments(
  id INTEGER PRIMARY KEY,
  publication INTEGER NOT NULL REFERENCES events(version),
  member TEXT NOT NULL REFERENCES members(name),
  target TEXT,
  body TEXT NOT NULL,
  at INTEGER NOT NULL
);
PRAGMA user_version=4;";

/// 定位活动发布，不依赖最近二十条事件内仍包含该发布。
///
/// # Errors
/// 库异常时禁止向旧版追加。
pub(super) fn publication(db: &Connection) -> Result<i64, Error> {
    Ok(db.query_row(
        "SELECT coalesce(max(version),0) FROM events WHERE kind='Published'",
        [],
        |row| row.get(0),
    )?)
}

/// 核对所见评论序号，避免并发回复未被阅读或重放成功。
///
/// # Errors
/// 查询失败或已经有新消息时拒绝写入。
pub(super) fn check(db: &Connection, seen: i64) -> Result<(), Error> {
    let head: i64 = db.query_row("SELECT coalesce(max(id),0) FROM comments", [], |r| r.get(0))?;
    if head != seen {
        return Err(Error::Conflict);
    }
    Ok(())
}

/// 认证和版本比较由调用事务执行。仅活动指派双方可以提交格式正确的明文。
///
/// # Errors
/// 没有授权、文本异常或发布关联失效时回滚整次请求。
pub(super) fn append(
    db: &Connection,
    entry: &Entry,
    member: &str,
    role: Role,
    note: Note,
) -> Result<(), Error> {
    if !entry.may_comment(member, role) {
        return Err(Error::Denied);
    }
    if !note.valid() {
        return Err(Error::Invalid);
    }
    let version = publication(db)?;
    db.execute(
        "INSERT INTO comments(publication,member,target,body,at) VALUES(?,?,?,?,unixepoch())",
        params![version, member, note.target, note.text],
    )?;
    Ok(())
}

/// 最近二十条评论各自携带原发布编号与原摘要，旧讨论不会合并到返修后的需求。
///
/// # Errors
/// 结构损坏或字段类型不符时拒绝生成快照。
pub(super) fn history(db: &Connection) -> Result<Vec<Comment>, Error> {
    let mut stmt = db.prepare(
        "SELECT c.id,c.publication,e.revision,c.member,c.target,c.body,c.at
        FROM comments c JOIN events e ON e.version=c.publication AND e.kind='Published'
        ORDER BY c.id DESC LIMIT 20",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(Comment {
            id: row.get(0)?,
            publication: row.get(1)?,
            revision: row.get(2)?,
            member: row.get(3)?,
            note: Note {
                target: row.get(4)?,
                text: row.get(5)?,
            },
            at: row.get(6)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Service;
    use specpilot_core::team::{Decision, Intent, Link, Request};

    /// 模拟 v3 旧库、任务改派、重复发布相同内容和最长转义文本，检查角色与读取窗口。
    #[test]
    fn bounded_discussion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.db");
        let service = Service::init(&path).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch("ALTER TABLE space DROP COLUMN name; DROP TABLE comments; DROP INDEX publications; PRAGMA user_version=3;")
            .unwrap();
        assert!(Service::open(&path).is_err());
        Service::upgrade(&path).unwrap();
        let grant = |member: &str, role| {
            let file = dir.path().join(member);
            service
                .grant(member, "https://example.org", &file, role)
                .unwrap();
            serde_json::from_slice::<Link>(&std::fs::read(file).unwrap()).unwrap()
        };
        let a = grant("alice", Role::Publisher);
        let b = grant("bob", Role::Reviewer);
        let c = grant("carol", Role::Reviewer);
        let send = |who: &Link, intent| {
            service.exchange(
                &who.token,
                Request {
                    space: who.space.clone(),
                    intent,
                },
            )
        };
        let publish = |expected, value: &str| Intent::Publish {
            expected,
            revision: value.repeat(64),
            commit: None,
        };
        let assign = |expected, seen, name: &str| Intent::Review {
            expected,
            revision: "a".repeat(64),
            seen,
            decision: Decision::Assign {
                reviewer: name.into(),
            },
        };
        let comment = |expected, seen, text: &str| Intent::Comment {
            expected,
            revision: "a".repeat(64),
            seen,
            note: Note {
                target: None,
                text: text.to_owned(),
            },
        };
        send(&a, publish(0, "a")).unwrap();
        assert!(send(&a, comment(1, 0, "尚未指派")).is_err());
        send(&a, assign(1, 0, "bob")).unwrap();
        for bad in [" ", "换\n行", "\u{202e}遮挡", &"应".repeat(161)] {
            assert!(matches!(send(&b, comment(2, 0, bad)), Err(Error::Invalid)));
        }
        assert!(matches!(
            send(&c, comment(2, 0, "越权")),
            Err(Error::Denied)
        ));
        for n in 0..21 {
            send(&b, comment(2, n, &"\"".repeat(480))).unwrap();
        }
        assert!(matches!(
            send(&b, comment(2, 20, "重放")),
            Err(Error::Conflict)
        ));
        send(&a, assign(2, 21, "carol")).unwrap();
        assert!(matches!(
            send(&b, comment(3, 21, "原评审人")),
            Err(Error::Denied)
        ));
        service.revoke("carol").unwrap();
        assert!(send(&c, comment(4, 21, "撤权")).is_err());
        send(&a, publish(4, "b")).unwrap();
        let result = send(&a, publish(5, "a")).unwrap();
        assert_eq!(result.publication, 6);
        assert_eq!(result.comments.len(), 20);
        assert!(result.comments.iter().all(|c| c.publication == 1));
        assert!(serde_json::to_vec(&result).unwrap().len() < 49152);
        assert!(result.matches(&a));
    }
}
