//! 空间名与成员目录。角色仍由签发流程维护，目录只展示有效性。
use crate::{Error, Service};
use rusqlite::Connection;
use specpilot_core::team::{Directory, Member, Role};

/// v5 保留旧空间号与授权，管理员可稍后命名。
pub(super) const UPGRADE: &str =
    "ALTER TABLE space ADD COLUMN name TEXT NOT NULL DEFAULT ''; PRAGMA user_version=5;";

/// 在当前事务按有效性和账号排序，多取一行用于判断截断。
///
/// # Errors
/// 名称损坏或查询失败时拒绝整个快照。
pub(super) fn read(db: &Connection, limit: Option<usize>) -> Result<Directory, Error> {
    let name: String = db.query_row("SELECT name FROM space", [], |r| r.get(0))?;
    if !Directory::valid_name(&name) {
        return Err(Error::Storage);
    }
    let mut statement=db.prepare("SELECT name,reviewer,credential IS NOT NULL AS active FROM members ORDER BY active DESC,name LIMIT ?")?;
    // 只读取显示所需字段，避免将凭证摘要放入结果。
    let mut members = statement
        .query_map([limit.map_or(-1, |n| n as i64 + 1)], |r| {
            Ok(Member {
                name: r.get(0)?,
                role: if r.get(1)? {
                    Role::Reviewer
                } else {
                    Role::Publisher
                },
                active: r.get(2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let more = limit.is_some_and(|n| members.len() > n);
    if more {
        members.pop();
    }
    Ok(Directory {
        name,
        members,
        more,
    })
}

impl Service {
    /// 更改显示名，传入空串可清除名称。空间号、历史及令牌保持不变。
    ///
    /// # Errors
    /// 输入非法或库不可写时保留原名称。
    pub fn rename(&self, name: &str) -> Result<(), Error> {
        if !Directory::valid_name(name) {
            return Err(Error::Invalid);
        }
        self.connection()?
            .0
            .execute("UPDATE space SET name=?", [name])?;
        Ok(())
    }

    /// 仅主机管理入口返回完整名单，HTTP 按上限读取。
    ///
    /// # Errors
    /// 库无法访问或结构异常时失败。
    pub fn directory(&self) -> Result<Directory, Error> {
        let (mut db, _) = self.connection()?;
        let tx = db.transaction()?;
        read(&tx, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 升级前的成员和令牌继续生效，停用留痕，线上投影最多 80 人。
    #[test]
    fn migrate_and_limit_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.db");
        let service = Service::init(&path).unwrap();
        service
            .issue("alice", "https://example.org", &dir.path().join("alice"))
            .unwrap();
        let (db, _) = service.connection().unwrap();
        db.execute_batch("DROP INDEX replies; DROP INDEX discussion; ALTER TABLE comments DROP COLUMN parent; ALTER TABLE comments DROP COLUMN kind; ALTER TABLE space DROP COLUMN name; PRAGMA user_version=4;")
            .unwrap();
        Service::upgrade(&path).unwrap();
        assert!(service.directory().unwrap().members[0].active);
        service.revoke("alice").unwrap();
        assert!(!service.directory().unwrap().members[0].active);
        assert!(service.rename("bad\nname").is_err());
        for id in 0..80 {
            db.execute(
                "INSERT INTO members(name) VALUES(?)",
                [format!("member{id}")],
            )
            .unwrap();
        }
        let view = read(&db, Some(80)).unwrap();
        assert!(view.more && view.members.len() == 80);
        assert_eq!(service.directory().unwrap().members.len(), 81);
    }
}
