//! 本机项目的团队书签。连接文件只用来比较和提取公开字段。
use crate::{project::ProjectStore, StoreError};
use rusqlite::params;
use serde::Serialize;
use specpilot_core::team::Link;

/// 唯一索引由三个身份字段组成，显示名允许刷新，删除后编号不复用。
#[derive(Serialize)]
pub struct Bookmark {
    /// 项目库内的稳定编号。
    pub id: i64,
    /// 用户曾确认的规范原点。
    pub origin: String,
    /// 固定空间标识。
    pub space: String,
    /// 用户账号。
    pub member: String,
    /// 上次收藏时的显示名。
    pub name: String,
}
impl Bookmark {
    /// 重连时允许同一身份的令牌轮换，拒绝借用其他空间或服务的凭据。
    pub fn matches(&self, link: &Link) -> bool {
        self.space == link.space && self.member == link.member && self.origin == link.origin
    }
}

impl ProjectStore {
    /// 只查询本项目的本地书签，按新建顺序倒排。
    ///
    /// # Errors
    /// 记录损坏或数据库不可用时不返回部分结果。
    pub fn bookmarks(&self) -> Result<Vec<Bookmark>, StoreError> {
        let mut stmt = self
            .db
            .prepare("SELECT id,origin,space,member,name FROM bookmarks ORDER BY id DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok(Bookmark {
                id: row.get(0)?,
                origin: row.get(1)?,
                space: row.get(2)?,
                member: row.get(3)?,
                name: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// 从已认证会话收藏，满额时仍允许更新同一身份的名称。
    ///
    /// # Errors
    /// 超过 32 条或事务失败时不改动已有书签。
    pub fn remember_space(&mut self, link: &Link, name: &str) -> Result<(), StoreError> {
        let tx = self.db.transaction()?;
        tx.execute("INSERT INTO bookmarks(origin,space,member,name) VALUES(?,?,?,?) ON CONFLICT(origin,space,member) DO UPDATE SET name=excluded.name",params![link.origin,link.space,link.member,name])?;
        if tx.query_row("SELECT count(*) FROM bookmarks", [], |r| r.get::<_, i64>(0))? > 32 {
            return Err(StoreError::Unsupported);
        }
        Ok(tx.commit()?)
    }

    /// 只删除指定编号，保留服务端成员和本机已连接会话。
    ///
    /// # Errors
    /// 已删除或不可写时拒绝操作。
    pub fn forget_space(&self, id: i64) -> Result<(), StoreError> {
        if self.db.execute("DELETE FROM bookmarks WHERE id=?", [id])? != 1 {
            return Err(StoreError::Unsupported);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// v16 迁移后按项目隔离，验证去重、上限、身份核对、重开与离线删除。
    #[test]
    fn project_private_bookmarks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = ProjectStore::open(root, root).unwrap();
        store
            .db
            .execute_batch("DROP TABLE bookmarks; PRAGMA user_version=16;")
            .unwrap();
        drop(store);
        let mut store = ProjectStore::open(root, root).unwrap();
        let mut link = Link {
            format: 1,
            origin: "https://example.org".into(),
            space: "a".repeat(32),
            member: "bob".into(),
            token: "secret".into(),
        };
        store.remember_space(&link, "first").unwrap();
        store.remember_space(&link, "second").unwrap();
        drop(store);
        let mut store = ProjectStore::open(root, root).unwrap();
        let list = store.bookmarks().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "second");
        assert!(!serde_json::to_string(&list).unwrap().contains("secret"));
        assert!(list[0].matches(&link));
        link.member = "alice".into();
        assert!(!list[0].matches(&link));
        for n in 0..31 {
            link.space = format!("{n:032x}");
            store.remember_space(&link, "").unwrap();
        }
        link.origin = "https://example.com".into();
        assert!(store.remember_space(&link, "").is_err());
        store.forget_space(list[0].id).unwrap();
        assert_eq!(store.bookmarks().unwrap().len(), 31);
        assert!(ProjectStore::open(root, &root.join("projects"))
            .unwrap()
            .bookmarks()
            .unwrap()
            .is_empty());
    }
}
