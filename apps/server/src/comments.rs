//! 指派中的双方共享明文意见。与审批事件分表排序，使用同一写事务检查两个版本。
use crate::Error;
use rusqlite::{params, Connection};
use specpilot_core::team::{Change, Comment, CommentKind, Entry, Issue, Note, Role};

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

/// v6 旧意见保持普通根评论。状态也按评论序号比较，不能通过并发覆盖。
pub(super) const THREADS:&str="
ALTER TABLE comments ADD COLUMN kind TEXT NOT NULL DEFAULT 'Note' CHECK(kind IN ('Note','Issue','Reply','Resolved','Reopened'));
ALTER TABLE comments ADD COLUMN parent INTEGER REFERENCES comments(id);
CREATE INDEX discussion ON comments(publication,kind,id);
CREATE INDEX replies ON comments(parent,id);
PRAGMA user_version=6;";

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
        "SELECT c.id,c.publication,e.revision,c.member,c.target,c.body,c.at,c.kind,c.parent
        FROM comments c JOIN events e ON e.version=c.publication AND e.kind='Published'
        ORDER BY c.id DESC LIMIT 20",
    )?;
    let rows = stmt.query_map([], decode)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 两个窗口使用相同字段顺序，遇到未知动态类别时拒绝投影。
///
/// # Errors
/// 表结构异常、字段类型不符或类别损坏时中止整个请求。
fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<Comment> {
    let kind = match row.get::<_, String>(7)?.as_str() {
        "Note" => CommentKind::Note,
        "Issue" => CommentKind::Issue,
        "Reply" => CommentKind::Reply,
        "Resolved" => CommentKind::Resolved,
        "Reopened" => CommentKind::Reopened,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(Comment {
        kind,
        parent: row.get(8)?,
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
}

/// 获取当前发布全部未解决问题和最近解决的问题。窗口不依赖动态列表中的回复数量。
///
/// # Errors
/// 任何根记录或投影损坏均中止请求。
pub(super) fn issues(db: &Connection) -> Result<Vec<Issue>, Error> {
    let mut stmt=db.prepare("SELECT c.id,c.publication,e.revision,c.member,c.target,c.body,c.at,c.kind,c.parent,
       coalesce((SELECT kind='Resolved' FROM comments WHERE parent=c.id AND kind IN ('Resolved','Reopened') ORDER BY id DESC LIMIT 1),0) AS resolved
       FROM comments c JOIN events e ON e.version=c.publication
       WHERE c.publication=? AND c.kind='Issue' ORDER BY resolved ASC,c.id DESC LIMIT 12")?;
    let rows = stmt.query_map([publication(db)?], |r| {
        Ok(Issue {
            root: decode(r)?,
            resolved: r.get(9)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 只允许当前双方引用本轮根记录。解决和重开必须由当前评审人操作。
///
/// # Errors
/// 旧版、回复套回复、目标条目不同、未授权或超过未解决上限均不写入。
pub(super) fn discuss(
    db: &Connection,
    entry: &Entry,
    member: &str,
    role: Role,
    change: Change,
) -> Result<(), Error> {
    if !entry.may_comment(member, role)
        || (role != Role::Reviewer && !matches!(change, Change::Reply { .. }))
    {
        return Err(Error::Denied);
    }
    let version = publication(db)?;
    let (kind, parent, note) = match change {
        Change::Issue { note } => ("Issue", None, note),
        Change::Reply { parent, note } => ("Reply", Some(parent), note),
        Change::Resolve { parent, resolved } => {
            let list = issues(db)?;
            let item = list
                .iter()
                .find(|i| i.root.id == parent && i.resolved != resolved)
                .ok_or(Error::Conflict)?;
            let (kind, text) = if resolved {
                ("Resolved", "已解决")
            } else {
                ("Reopened", "已重开")
            };
            (
                kind,
                Some(parent),
                Note {
                    target: item.root.note.target.clone(),
                    text: text.into(),
                },
            )
        }
    };
    if !note.valid() {
        return Err(Error::Invalid);
    }
    if let Some(id) = parent {
        let valid:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM comments WHERE id=? AND publication=? AND parent IS NULL AND target IS ?)",params![id,version,note.target],|r|r.get(0))?;
        if !valid {
            return Err(Error::Conflict);
        }
    }
    if matches!(kind, "Issue" | "Reopened")
        && issues(db)?.iter().filter(|i| !i.resolved).count() >= 12
    {
        return Err(Error::Conflict);
    }
    db.execute("INSERT INTO comments(publication,member,target,body,at,kind,parent) VALUES(?,?,?,?,unixepoch(),?,?)",
      params![version,member,note.target,note.text,kind,parent])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Service;
    use specpilot_core::{
        limits::{TASK_LIMIT, TEAM_RESPONSE_LIMIT},
        team::{Decision, Intent, Link, Request},
    };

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
        // 比一份单份文本多一字节即拒绝；引号会让 JSON 转义翻倍，用于压满响应预算。
        // 换行用于分段，是唯一放行的控制符；回车、制表符、空字符与方向覆盖仍拒绝。
        for bad in [
            " ",
            "回\r车",
            "制\t表",
            "\0空字符",
            "\u{202e}遮挡",
            &"a".repeat(TASK_LIMIT + 1),
        ] {
            assert!(matches!(send(&b, comment(2, 0, bad)), Err(Error::Invalid)));
        }
        assert!(matches!(
            send(&c, comment(2, 0, "越权")),
            Err(Error::Denied)
        ));
        for n in 0..21 {
            // 最后一条换成多段文本：换行原样保存，客户端的讨论校验同样接受。
            let text = if n == 20 {
                "第一段\n\n第二段\n- 要点".to_owned()
            } else {
                "\"".repeat(TASK_LIMIT)
            };
            let view = send(&b, comment(2, n, &text)).unwrap();
            if n == 20 {
                assert_eq!(view.comments[0].note.text, "第一段\n\n第二段\n- 要点");
                assert!(view.discussion_valid());
            }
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
        // 十九条满额评论加一条分段评论，经转义约 9.5 MiB，远超旧的 96 KiB 响应上限，仍须落在客户端预算内。
        assert!(serde_json::to_vec(&result).unwrap().len() < TEAM_RESPONSE_LIMIT);
        assert!(result.matches(&a));
    }
}
#[cfg(test)]
mod threads {
    use super::*;
    use crate::Service;
    use specpilot_core::team::{Decision, Intent, Kind, Link, Request};

    /// 从带普通意见的 v5 库升级，跨越动态窗口后仍阻止审批。返修重新生成发布与指派两项事实。
    #[test]
    fn migrated_review_cycle() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("team");
        let service = Service::init(&path).unwrap();
        // 分别签发两种角色，服务端只保存凭证摘要。
        let issue = |name: &str, role| {
            let file = tmp.path().join(name);
            service
                .grant(name, "https://example.org", &file, role)
                .unwrap();
            serde_json::from_slice::<Link>(&std::fs::read(file).unwrap()).unwrap()
        };
        let author = issue("author", Role::Publisher);
        let reviewer = issue("reviewer", Role::Reviewer);
        // 所有请求使用真实事务及各自的令牌，避免直接改写审批结果。
        let send = |link: &Link, intent| {
            service.exchange(
                &link.token,
                Request {
                    space: link.space.clone(),
                    intent,
                },
            )
        };
        let revision = "a".repeat(64);
        send(
            &author,
            Intent::Publish {
                expected: 0,
                revision: revision.clone(),
                commit: None,
            },
        )
        .unwrap();
        send(
            &author,
            Intent::Review {
                expected: 1,
                revision: revision.clone(),
                seen: 0,
                decision: Decision::Assign {
                    reviewer: "reviewer".into(),
                },
            },
        )
        .unwrap();
        let (db, _) = service.connection().unwrap();
        db.execute_batch("DROP INDEX replies; DROP INDEX discussion; ALTER TABLE comments DROP COLUMN parent; ALTER TABLE comments DROP COLUMN kind;
        INSERT INTO comments(publication,member,target,body,at) VALUES (1,'author',NULL,'旧意见',unixepoch()); PRAGMA user_version=5;").unwrap();
        Service::upgrade(&path).unwrap();
        assert_eq!(
            send(&author, Intent::Read).unwrap().comments[0].kind,
            CommentKind::Note
        );
        // 固定在一个真实条目，回复必须保持同一目标。
        let note = || Note {
            target: Some("FR-1".into()),
            text: "核对".into(),
        };
        let discuss = |seen, change| Intent::Discuss {
            expected: 2,
            revision: revision.clone(),
            seen,
            change,
        };
        let resolve = |seen, resolved| {
            discuss(
                seen,
                Change::Resolve {
                    parent: 2,
                    resolved,
                },
            )
        };
        let decision = |seen, decision| Intent::Review {
            expected: 2,
            revision: revision.clone(),
            seen,
            decision,
        };
        assert!(send(&author, discuss(1, Change::Issue { note: note() })).is_err());
        send(&reviewer, discuss(1, Change::Issue { note: note() })).unwrap();
        assert!(send(&author, resolve(2, true)).is_err());
        assert!(send(
            &author,
            discuss(
                2,
                Change::Reply {
                    parent: 1,
                    note: note()
                }
            )
        )
        .is_err());
        for seen in 2..23 {
            send(
                &author,
                discuss(
                    seen,
                    Change::Reply {
                        parent: 2,
                        note: note(),
                    },
                ),
            )
            .unwrap();
        }
        let view = send(&reviewer, Intent::Read).unwrap();
        assert!(view.comments.iter().all(|c| c.parent == Some(2)));
        assert_eq!(view.issues[0].root.id, 2);
        assert!(view.matches(&reviewer));
        assert!(send(&reviewer, decision(23, Decision::Approve)).is_err());
        assert!(send(&reviewer, resolve(22, true)).is_err());
        assert!(send(&reviewer, resolve(23, true)).unwrap().issues[0].resolved);
        assert!(send(&reviewer, resolve(24, true)).is_err());
        send(&reviewer, resolve(24, false)).unwrap();
        send(&reviewer, decision(25, Decision::Reject)).unwrap();
        // 同摘要、错误评审人和过期版本均不能产生部分发布。
        let resubmit = |revision: String, name: &str| Intent::Resubmit {
            expected: 3,
            revision,
            seen: 25,
            commit: None,
            reviewer: name.into(),
        };
        assert!(send(&author, resubmit(revision.clone(), "reviewer")).is_err());
        assert!(send(&author, resubmit("b".repeat(64), "other")).is_err());
        let next = send(&author, resubmit("b".repeat(64), "reviewer")).unwrap();
        assert_eq!(next.entries[0].kind, Kind::Assigned);
        assert_eq!(next.publication, 4);
        assert!(next.issues.is_empty());
        assert!(send(&reviewer, decision(25, Decision::Approve)).is_err());
        assert!(send(
            &author,
            Intent::Discuss {
                expected: 5,
                revision: "b".repeat(64),
                seen: 25,
                change: Change::Reply {
                    parent: 2,
                    note: note()
                }
            }
        )
        .is_err());
        let approved = send(
            &reviewer,
            Intent::Review {
                expected: 5,
                revision: "b".repeat(64),
                seen: 25,
                decision: Decision::Approve,
            },
        )
        .unwrap();
        assert_eq!(approved.entries[0].kind, Kind::Approved);
    }
}
