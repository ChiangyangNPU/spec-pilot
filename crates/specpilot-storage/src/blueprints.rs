//! 项目本机自定义节点目录。快照独立于运行，写操作在同一事务中复核旧值和新目录。
use crate::{manuscript::digest, project::ProjectStore};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use specpilot_core::custom::Blueprint;
use std::collections::BTreeSet;

/// 项目内唯一条目及并发写入基准。
#[derive(Serialize)]
pub struct Entry {
    /// 自增编号，删除后不再使用。
    pub id: i64,
    /// 从一开始，每次有效更新递增。
    pub revision: i64,
    /// 可独立复制到实例的只读声明。
    pub blueprint: Blueprint,
}

/// 单次目录操作。读取不需要请求体。
#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Request {
    /// 创建新名称。
    Create {
        /// 完整声明。
        blueprint: Blueprint,
    },
    /// 替换用户看到的确切修订。
    Update {
        /// 项目内编号。
        id: i64,
        /// 修改前的版本。
        revision: i64,
        /// 提交的完整新声明。
        blueprint: Blueprint,
    },
    /// 仅删除目录中的声明，保留所有实例。
    Delete {
        /// 选中条目编号。
        id: i64,
        /// 用户确认删除时的版本。
        revision: i64,
    },
}

/// 不向界面转发 SQL、路径和私有模板正文。
const ERROR: &str = "自定义节点目录不可用，请核对项目库。";
/// 其他窗口的改动不能被旧草稿覆盖。
const STALE: &str = "自定义节点已更新或移除，请保留输入并刷新。";

/// 生成绑定项目内编号、版本和原始编码的摘要。
fn checksum(id: i64, revision: i64, body: &str) -> String {
    digest(&format!("blueprint:{id}:{revision}:{body}"))
}

/// 目录只整体交付，拒绝展示不完整或重复的定义。
///
/// # Errors
/// 数量越界、摘要损坏、名称重复或参数声明不合法时失败。
fn entries(db: &Connection) -> Result<Vec<Entry>, String> {
    let mut stmt = db
        .prepare("SELECT id,revision,body,checksum FROM blueprints ORDER BY id DESC LIMIT 65")
        .map_err(|_| ERROR)?;
    let mut rows = stmt.query([]).map_err(|_| ERROR)?;
    let mut entries = Vec::new();
    let mut names = BTreeSet::new();
    while let Some(row) = rows.next().map_err(|_| ERROR)? {
        let id: i64 = row.get(0).map_err(|_| ERROR)?;
        let revision: i64 = row.get(1).map_err(|_| ERROR)?;
        let body: String = row.get(2).map_err(|_| ERROR)?;
        let stored: String = row.get(3).map_err(|_| ERROR)?;
        if id <= 0 || revision <= 0 || checksum(id, revision, &body) != stored {
            return Err(ERROR.into());
        }
        let blueprint: Blueprint = serde_json::from_str(&body).map_err(|_| ERROR)?;
        blueprint.validate()?;
        if entries.len() >= 64 {
            return Err("每个项目最多保存 64 份自定义节点。".into());
        }
        if !names.insert(blueprint.name.clone()) {
            return Err("自定义节点名称已存在，请更换名称。".into());
        }
        entries.push(Entry {
            id,
            revision,
            blueprint,
        });
    }
    Ok(entries)
}

impl ProjectStore {
    /// 读取项目目录或按修订写入一项，只有新目录通过完整验证才提交。
    ///
    /// # Errors
    /// 旧修订、无效声明、目录冲突或数据库故障均回滚。
    pub fn blueprints(&mut self, request: Option<Request>) -> Result<Vec<Entry>, String> {
        let Some(request) = request else {
            return entries(&self.db);
        };
        let tx = self.db.transaction().map_err(|_| ERROR)?;
        let old = entries(&tx)?;
        let change = match request {
            Request::Create { blueprint } => {
                tx.execute(
                    "INSERT INTO blueprints(revision,body,checksum) VALUES(1,'','')",
                    [],
                )
                .map_err(|_| ERROR)?;
                Some((tx.last_insert_rowid(), 1, blueprint))
            }
            Request::Update {
                id,
                revision,
                blueprint,
            } => {
                let found = old
                    .iter()
                    .find(|e| e.id == id && e.revision == revision)
                    .ok_or(STALE)?;
                if found.blueprint == blueprint {
                    return Err("定义未变化。".into());
                }
                Some((id, revision.checked_add(1).ok_or(ERROR)?, blueprint))
            }
            Request::Delete { id, revision } => {
                if tx
                    .execute(
                        "DELETE FROM blueprints WHERE id=? AND revision=?",
                        params![id, revision],
                    )
                    .map_err(|_| ERROR)?
                    != 1
                {
                    return Err(STALE.into());
                }
                None
            }
        };
        if let Some((id, revision, blueprint)) = change {
            blueprint.validate()?;
            let body = serde_json::to_string(&blueprint).map_err(|_| ERROR)?;
            tx.execute(
                "UPDATE blueprints SET revision=?,body=?,checksum=? WHERE id=?",
                params![revision, body, checksum(id, revision, &body), id],
            )
            .map_err(|_| ERROR)?;
        }
        let list = entries(&tx)?;
        tx.commit().map_err(|_| ERROR)?;
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 生成仅含固定任务的声明以隔离持久化测试。
    fn sample(name: &str) -> Blueprint {
        serde_json::from_value(serde_json::json!({"name":name,"provider":"Claude","role":"Developer","template":"检查","inputs":[],"output":"reply","parameters":[]})).unwrap()
    }

    /// 迁移、重启、重复名称回滚、跨项目隔离、并发冲突与删除不回收编号。
    #[test]
    fn migrate_and_manage() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let db = ProjectStore::open(path, path).unwrap();
        db.db
            .execute_batch("DROP TABLE bookmarks; DROP TABLE project_identity; ALTER TABLE workflow DROP COLUMN audit; DROP TABLE blueprints; PRAGMA user_version=14;")
            .unwrap();
        drop(db);
        let mut db = ProjectStore::open(path, path).unwrap();
        assert!(db.blueprints(None).unwrap().is_empty());
        // 每次构造新的同名请求，验证唯一性冲突会回滚自增占位行。
        let create = || Request::Create {
            blueprint: sample("审阅"),
        };
        let id = db.blueprints(Some(create())).unwrap()[0].id;
        assert!(db.blueprints(Some(create())).is_err());
        drop(db);
        let mut db = ProjectStore::open(path, path).unwrap();
        assert_eq!(db.blueprints(None).unwrap()[0].blueprint, sample("审阅"));
        let other = tempfile::tempdir().unwrap();
        assert!(ProjectStore::open(path, other.path())
            .unwrap()
            .blueprints(None)
            .unwrap()
            .is_empty());
        // 重放同一旧修订，确保第二次写入被识别为冲突。
        let update = || Request::Update {
            id,
            revision: 1,
            blueprint: sample("审阅二"),
        };
        assert_eq!(db.blueprints(Some(update())).unwrap()[0].revision, 2);
        assert!(db.blueprints(Some(update())).is_err());
        assert!(db
            .blueprints(Some(Request::Delete { id, revision: 1 }))
            .is_err());
        assert!(db
            .blueprints(Some(Request::Delete { id, revision: 2 }))
            .unwrap()
            .is_empty());
        assert!(db.blueprints(Some(create())).unwrap()[0].id > id);
        db.db
            .execute("UPDATE blueprints SET checksum='bad'", [])
            .unwrap();
        assert!(db.blueprints(None).is_err());
        assert!(db.blueprints(Some(create())).is_err());
    }
}
