//! 本机需求编辑。草稿保存和明确发布有不同副作用，发布前先持久化可恢复副本。
use crate::{project::ProjectStore, StoreError};
use rusqlite::{params, Transaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use specpilot_workspace::{publish_requirement, requirement};
use std::path::Path;

/// 本次读取的基线和本机草稿，历史仅返回编号。
#[derive(Serialize)]
pub struct Manuscript {
    /// 磁盘原始字节摘要。
    pub base: String,
    /// 当前正式版，尚未创建时为空。
    pub text: String,
    /// 最近一次手动保存的草稿。
    pub draft: Option<String>,
    /// 草稿来自不同基线时要求人工合并。
    pub conflict: bool,
    /// 草稿比较并交换版本。
    pub generation: i64,
    /// 从新到旧的可回看版本。
    pub versions: Vec<i64>,
}

/// 只能编辑固定位置的需求。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    /// 读取时的磁盘版本。
    pub base: String,
    /// 读取时的草稿版本。
    pub generation: i64,
    /// UTF-8 正文。
    pub text: String,
    /// 仅显式发布才允许替换工作树文件。
    pub publish: bool,
}

/// 计算原文摘要，保留换行和空白差异。
pub fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// 按顺序保存不同版本，连续发布相同内容不产生重复历史。
///
/// # Errors
/// 追加失败时由调用方回滚事务。
fn archive(tx: &Transaction<'_>, body: &str) -> Result<(), StoreError> {
    if !body.is_empty() {
        let hash = digest(body);
        tx.execute("INSERT INTO revisions(digest,body) SELECT ?1,?2 WHERE ?1 IS NOT (SELECT digest FROM revisions ORDER BY id DESC LIMIT 1)",params![hash,body])?;
    }
    Ok(())
}
impl ProjectStore {
    /// 返回原文、草稿及历史索引。只读打开不会导入原文。
    ///
    /// # Errors
    /// 不可读的需求或损坏的项目库不允许降级成空白编辑器。
    pub fn manuscript(&self, root: &Path) -> Result<Manuscript, StoreError> {
        let text = requirement(root).map_err(|_| StoreError::Unavailable)?;
        let base = digest(&text);
        let (generation, origin, draft): (i64, String, Option<String>) = self.db.query_row(
            "SELECT generation,base,body FROM draft WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut query = self
            .db
            .prepare("SELECT id FROM revisions ORDER BY id DESC")?;
        let versions = query
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Manuscript {
            conflict: draft.is_some() && origin != base,
            generation,
            base,
            draft,
            text,
            versions,
        })
    }

    /// 按项目内编号取回历史原文，加载不会替换当前文件。
    ///
    /// # Errors
    /// 编号缺失或摘要不匹配时终止。
    pub fn revision(&self, id: i64) -> Result<String, StoreError> {
        let (hash, text): (String, String) =
            self.db
                .query_row("SELECT digest,body FROM revisions WHERE id=?", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
        if digest(&text) != hash {
            return Err(StoreError::Unsupported);
        }
        Ok(text)
    }

    /// 以双版本保护草稿和原文。发布中断后，用户可通过重新读取恢复草稿。
    ///
    /// # Errors
    /// 冲突、超限、文件替换或记账失败均不得宣称成功。
    pub fn edit(&mut self, root: &Path, edit: Edit) -> Result<Manuscript, StoreError> {
        let previous = self.manuscript(root)?;
        if edit.generation != previous.generation || edit.base != previous.base {
            return Err(StoreError::Busy);
        }
        if edit.text.len() > 1024 * 1024 || (edit.publish && edit.text.trim().is_empty()) {
            return Err(StoreError::Unsupported);
        }
        let tx = self.db.transaction()?;
        if edit.publish {
            archive(&tx, &previous.text)?;
        }
        tx.execute(
            "UPDATE draft SET generation=generation+1,base=?,body=? WHERE id=1",
            params![edit.base, edit.text],
        )?;
        tx.commit()?;
        if edit.publish {
            publish_requirement(root, &previous.text, &edit.text)
                .map_err(|_| StoreError::Unavailable)?;
            let tx = self.db.transaction()?;
            archive(&tx, &edit.text)?;
            tx.execute("UPDATE draft SET body=NULL WHERE id=1", [])?;
            tx.commit()?;
        }
        self.manuscript(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 草稿重开、首次创建、外部冲突及历史读取都不能覆盖未经确认的原件。
    #[test]
    fn draft_publish_and_drift() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let open = || ProjectStore::open(root, root).unwrap();
        let change = |generation, base: &str, text: &str, publish| Edit {
            generation,
            base: digest(base),
            text: text.into(),
            publish,
        };
        open().edit(root, change(0, "", "草稿", false)).unwrap();
        assert!(!root.join("docs").exists());
        assert_eq!(
            open().manuscript(root).unwrap().draft.as_deref(),
            Some("草稿")
        );
        assert!(open().edit(root, change(0, "", "无效", true)).is_err());
        open().edit(root, change(1, "", "初稿", true)).unwrap();
        std::fs::write(root.join("docs/01-srs.md"), "外部").unwrap();
        assert!(open().edit(root, change(2, "初稿", "冲突", true)).is_err());
        let saved = open().edit(root, change(2, "外部", "新版", true)).unwrap();
        assert_eq!(saved.versions, vec![3, 2, 1]);
        assert_eq!(open().revision(2).unwrap(), "外部");
        assert_eq!(saved.text, "新版");
        assert!(saved.draft.is_none());
    }
    /// 父目录链接必须在创建临时文件之前拒绝。
    #[cfg(unix)]
    #[test]
    fn reject_link() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), dir.path().join("docs")).unwrap();
        assert!(publish_requirement(dir.path(), "", "危险").is_err());
        assert!(!other.path().join("01-srs.md").exists());
    }
}
