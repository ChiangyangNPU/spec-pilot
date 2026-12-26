//! 本机项目角色目录。读取核对内容，变更按单个角色的修订号比较后提交。
use crate::{manuscript::digest, project::ProjectStore};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use specpilot_core::node::Profile;

/// 角色列表和写入回执共用的投影。
#[derive(Serialize)]
pub struct Entry {
    /// 项目内单调分配的编号，删除不复用。
    pub id: i64,
    /// 初始为一，每次更新递增。
    pub revision: i64,
    /// 复制到任务的配置，独立于执行凭据。
    pub profile: Profile,
}

/// 只有明确的编辑意图才能写入项目库。
#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Request {
    /// 新建或另存副本。
    Create {
        /// 完整的草稿。
        profile: Profile,
    },
    /// 按已展示的原修订更新配置。
    Update {
        /// 稳定的角色编号。
        id: i64,
        /// 窗口读取的原修订。
        revision: i64,
        /// 替换后的完整配置。
        profile: Profile,
    },
    /// 删除不回收编号，已复制的内容保持独立。
    Delete {
        /// 目标角色。
        id: i64,
        /// 用户确认时见到的修订。
        revision: i64,
    },
}

/// 屏蔽数据库错误中的路径和 SQL。
const FAILURE: &str = "角色目录不可用，请检查项目库。";
/// 过期窗口的修改不会自动重试。
const STALE: &str = "角色已更新或删除，请保留输入并刷新。";

/// 核对存储身份、修订和原始 JSON，避免损坏的角色静默参与任务。
///
/// # Errors
/// 任何条目损坏、超限或读取失败时拒绝整份列表。
fn entries(db: &Connection) -> Result<Vec<Entry>, String> {
    let mut stmt = db
        .prepare("SELECT id,revision,body,checksum FROM profiles ORDER BY id DESC LIMIT 65")
        .map_err(|_| FAILURE)?;
    let mut rows = stmt.query([]).map_err(|_| FAILURE)?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().map_err(|_| FAILURE)? {
        let id: i64 = row.get(0).map_err(|_| FAILURE)?;
        let revision: i64 = row.get(1).map_err(|_| FAILURE)?;
        let text: String = row.get(2).map_err(|_| FAILURE)?;
        let checksum: String = row.get(3).map_err(|_| FAILURE)?;
        if result.len() >= 64
            || id <= 0
            || revision <= 0
            || digest(&format!("{id}:{revision}:{text}")) != checksum
        {
            return Err(FAILURE.into());
        }
        let profile: Profile = serde_json::from_str(&text).map_err(|_| FAILURE)?;
        profile.validate()?;
        result.push(Entry {
            id,
            revision,
            profile,
        });
    }
    Ok(result)
}

impl ProjectStore {
    /// 在单一事务内检查旧目录、写入并回读。未指定操作时仅读取。
    ///
    /// # Errors
    /// 无效配置、容量已满、并发冲突和校验异常均不会提交局部修改。
    pub fn profiles(&mut self, request: Option<Request>) -> Result<Vec<Entry>, String> {
        let Some(request) = request else {
            return entries(&self.db);
        };
        let tx = self.db.transaction().map_err(|_| FAILURE)?;
        let list = entries(&tx)?;
        let change = match request {
            Request::Create { profile } => {
                if list.len() >= 64 {
                    return Err("每个项目最多保存 64 个角色。".into());
                }
                // 先分配自增编号以便将它绑定到摘要，事务内回填正文后才可提交。
                tx.execute(
                    "INSERT INTO profiles(revision,body,checksum) VALUES(1,'','')",
                    [],
                )
                .map_err(|_| FAILURE)?;
                Some((tx.last_insert_rowid(), 1, profile))
            }
            Request::Update {
                id,
                revision,
                profile,
            } => {
                let row = list
                    .iter()
                    .find(|row| row.id == id && row.revision == revision)
                    .ok_or(STALE)?;
                if row.profile == profile {
                    return Err("角色配置未变化。".into());
                }
                Some((id, revision.checked_add(1).ok_or(FAILURE)?, profile))
            }
            Request::Delete { id, revision } => {
                if tx
                    .execute(
                        "DELETE FROM profiles WHERE id=? AND revision=?",
                        params![id, revision],
                    )
                    .map_err(|_| FAILURE)?
                    != 1
                {
                    return Err(STALE.into());
                }
                None
            }
        };
        if let Some((id, revision, profile)) = change {
            profile.validate()?;
            let body = serde_json::to_string(&profile).map_err(|_| FAILURE)?;
            let checksum = digest(&format!("{id}:{revision}:{body}"));
            tx.execute(
                "UPDATE profiles SET revision=?,body=?,checksum=? WHERE id=?",
                params![revision, body, checksum, id],
            )
            .map_err(|_| FAILURE)?;
        }
        let result = entries(&tx)?;
        tx.commit().map_err(|_| FAILURE)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use specpilot_core::limits::TASK_LIMIT;
    use specpilot_core::node::{Provider, Role};

    /// 生成与角色界面共用协议的最小配置。
    fn sample(prompt: &str) -> Profile {
        Profile {
            name: "接口作者".into(),
            provider: Provider::Claude,
            role: Role::Architect,
            prompt: prompt.into(),
        }
    }

    /// 从旧项目升级并真实重开，过期更新和删除都不能覆盖新修订。
    #[test]
    fn migrate_reopen_and_compare() {
        let dir = tempfile::tempdir().unwrap();
        let db = ProjectStore::open(dir.path(), dir.path()).unwrap();
        db.db
            .execute_batch("DROP TABLE bookmarks; DROP TABLE project_identity; ALTER TABLE workflow DROP COLUMN audit; DROP TABLE blueprints; DROP TABLE layouts; DROP TABLE profiles; PRAGMA user_version=12;")
            .unwrap();
        drop(db);
        let mut db = ProjectStore::open(dir.path(), dir.path()).unwrap();
        assert!(db.profiles(None).unwrap().is_empty());
        let first = db
            .profiles(Some(Request::Create {
                profile: sample("约定输入"),
            }))
            .unwrap();
        let id = first[0].id;
        drop(db);
        let mut db = ProjectStore::open(dir.path(), dir.path()).unwrap();
        assert_eq!(db.profiles(None).unwrap()[0].profile, sample("约定输入"));
        let next = db
            .profiles(Some(Request::Update {
                id,
                revision: 1,
                profile: sample("输出约定"),
            }))
            .unwrap();
        assert_eq!(next[0].revision, 2);
        assert!(db
            .profiles(Some(Request::Update {
                id,
                revision: 1,
                profile: sample("过期")
            }))
            .is_err());
        assert!(db
            .profiles(Some(Request::Delete { id, revision: 1 }))
            .is_err());
        assert!(db
            .profiles(Some(Request::Delete { id, revision: 2 }))
            .unwrap()
            .is_empty());
        assert!(
            db.profiles(Some(Request::Create {
                profile: sample("新建")
            }))
            .unwrap()[0]
                .id
                > id
        );
    }

    /// 限制配置结构和字节长度，拒绝损坏列表并回滚失败的新建；超过旧 2048 字节上限的提示词可以保存。
    #[test]
    fn malformed_profile_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = ProjectStore::open(dir.path(), dir.path()).unwrap();
        assert!(serde_json::from_str::<Profile>(
            r#"{"role":"Tester","provider":"Codex","name":"a","prompt":"p","path":"x"}"#
        )
        .is_err());
        for text in [" ", "a\0b", &"测".repeat(TASK_LIMIT / 3 + 1)] {
            assert!(db
                .profiles(Some(Request::Create {
                    profile: sample(text)
                }))
                .is_err());
        }
        assert!(db.profiles(None).unwrap().is_empty());
        db.profiles(Some(Request::Create {
            profile: sample(&"测".repeat(2_000)),
        }))
        .unwrap();
        assert_eq!(db.profiles(None).unwrap().len(), 1);
        db.db.execute("UPDATE profiles SET body='{}'", []).unwrap();
        assert!(db.profiles(None).is_err());
    }
}
