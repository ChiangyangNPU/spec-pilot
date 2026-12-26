//! 本机需求编辑。草稿保存和明确发布有不同副作用，发布前先持久化可恢复副本。
use crate::{project::ProjectStore, StoreError};
use rusqlite::{params, Transaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use specpilot_core::limits::EDIT_LIMIT;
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
    /// 正式版或草稿超过窗口可编辑上限时记录触发者的字节数，此时对应文本已清空。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oversized: Option<usize>,
}

impl Manuscript {
    /// 超过窗口可编辑上限的正文不送入窗口，避免整份装入文本框卡住界面。
    ///
    /// 清空后的文本不可能通过发布校验：空正文被拒，窗口据此只读展示。磁盘上的文件
    /// 与本机草稿不受影响。只在送往窗口之前调用，内部比较仍使用完整正文。
    pub fn withhold_oversized(&mut self) {
        let too_large = |text: &str| text.len() > EDIT_LIMIT;
        let mut trigger = None;
        if too_large(&self.text) {
            trigger = Some(self.text.len());
            self.text = String::new();
        }
        if let Some(draft) = self.draft.as_mut().filter(|draft| too_large(draft)) {
            trigger = trigger.max(Some(draft.len()));
            draft.clear();
        }
        self.oversized = trigger;
    }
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
            oversized: None,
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
    /// 窗口提交的正文以 [`EDIT_LIMIT`] 为界，而不是磁盘上的单文件上限：草稿只能经由窗口
    /// 修改和发布，超过窗口可载入大小的草稿将无法再打开。磁盘上更大的需求文档仍可读取，
    /// 送往窗口前由 [`Manuscript::withhold_oversized`] 改为只读。
    ///
    /// # Errors
    /// 冲突、超过窗口可编辑上限、文件替换或记账失败均不得宣称成功。
    pub fn edit(&mut self, root: &Path, edit: Edit) -> Result<Manuscript, StoreError> {
        let previous = self.manuscript(root)?;
        if edit.generation != previous.generation || edit.base != previous.base {
            return Err(StoreError::Busy);
        }
        if edit.text.len() > EDIT_LIMIT || (edit.publish && edit.text.trim().is_empty()) {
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
    /// 超过窗口可编辑上限的正文不送入窗口：正式版与草稿分别清空并报告触发者的字节数，
    /// 上限之内原样保留，字节数按 UTF-8 计。
    #[test]
    fn oversized_is_withheld() {
        let bytes = 3 * (EDIT_LIMIT / 3 + 1);
        let mut view = Manuscript {
            base: String::new(),
            text: "a".repeat(EDIT_LIMIT),
            draft: Some("b".repeat(EDIT_LIMIT + 1)),
            conflict: false,
            generation: 0,
            versions: vec![],
            oversized: None,
        };
        view.withhold_oversized();
        assert_eq!(view.text.len(), EDIT_LIMIT);
        assert!(view.draft.as_ref().unwrap().is_empty());
        assert_eq!(view.oversized, Some(EDIT_LIMIT + 1));
        view.text = "文".repeat(EDIT_LIMIT / 3 + 1);
        view.withhold_oversized();
        assert!(view.text.is_empty());
        assert_eq!(view.oversized, Some(bytes));
        view.text = "上限之内".into();
        view.withhold_oversized();
        assert_eq!(view.text, "上限之内");
        assert_eq!(view.oversized, None);
    }
    /// 磁盘上超过窗口上限的需求文档照常读取，只对窗口只读；窗口提交的正文以上限为界，
    /// 不会留下重开时无法载入的草稿。
    #[test]
    fn large_requirement_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let open = || ProjectStore::open(root, root).unwrap();
        let text = "需".repeat(EDIT_LIMIT / 3 + 1);
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/01-srs.md"), &text).unwrap();
        let mut view = open().manuscript(root).unwrap();
        assert_eq!(view.text, text);
        view.withhold_oversized();
        assert!(view.text.is_empty());
        assert_eq!(view.oversized, Some(text.len()));
        let edit = Edit {
            base: digest(&text),
            generation: 0,
            text: "a".repeat(EDIT_LIMIT + 1),
            publish: false,
        };
        assert!(matches!(
            open().edit(root, edit),
            Err(StoreError::Unsupported)
        ));
        assert_eq!(
            std::fs::read_to_string(root.join("docs/01-srs.md")).unwrap(),
            text
        );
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
