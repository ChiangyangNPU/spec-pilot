//! 受控发布与补偿。预写恢复记录，再替换文件，最后将事件与日志清除一起提交。
use crate::{
    manuscript::digest,
    operation::Ticket,
    pipeline::{load, Publication},
    project::ProjectStore,
    StoreError,
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use specpilot_core::limits::{FILE_LIMIT, PROJECT_LIMIT};
use specpilot_workspace::{publish, restore};
use std::{collections::BTreeSet, path::Path};

/// 每项用宿主名称防止来源目录变动后编号错配。名称不直接参与路径拼接。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Undo {
    /// 当前阶段白名单内的文件编号。
    index: usize,
    /// 首次核验所得的相对名称。
    name: String,
    /// 写入前原文，空串表示首次创建。
    original: String,
    /// 拟写入正文的摘要，防止覆盖未知外部编辑。
    target: String,
}

impl ProjectStore {
    /// 提交一个完整审阅过的变更集。相同命令重试只返回历史成功。
    ///
    /// # Errors
    /// 过期事件、重复编号、正文越界、非阶段目标或持久化失败均拒绝。
    pub fn publish_set(
        &mut self,
        root: &Path,
        ticket: Ticket,
        changes: Vec<Publication>,
    ) -> Result<(), String> {
        let Some(key) = self
            .pending(&ticket.command, ticket.expected, &("set", &changes))
            .map_err(|_| "变更集版本已过期。")?
        else {
            return Ok(());
        };
        self.apply_set(root, ticket, key, changes)
    }

    /// 共用单份发布与整组发布的写入路径，预检整组再开始任何工作区写入。
    ///
    /// # Errors
    /// 写入前拒绝无效输入。写入后出现失败则尝试恢复，恢复冲突保留日志。
    pub(crate) fn apply_set(
        &mut self,
        root: &Path,
        ticket: Ticket,
        key: String,
        mut changes: Vec<Publication>,
    ) -> Result<(), String> {
        // 每组份数不设上限，整组只受工程正文总预算约束。
        if changes.is_empty() {
            return Err("至少发布一份文件。".into());
        }
        let mut snapshot = self.pipeline(root)?;
        let mut flow = self
            .head()
            .map_err(|_| "无法读取运行。")?
            .1
            .filter(|f| f.pending.is_empty())
            .ok_or("运行不可写。")?;
        let mut seen = BTreeSet::new();
        // 先缩小再增大源码，确保即使写到一半中断，也能在总读取预算内重新打开。
        changes.sort_by_key(|item| {
            item.index >= 8
                && snapshot
                    .files
                    .get(item.index)
                    .is_some_and(|old| item.body.len() > old.len())
        });
        let mut undo = Vec::new();
        for change in &changes {
            let i = change.index;
            if change.revision != snapshot.revision
                || !snapshot.editable.contains(&i)
                || !seen.insert(i)
                || change.body.trim().is_empty()
                || change.body.len() > FILE_LIMIT as usize
                || snapshot.files[i] == change.body
            {
                return Err("文件已变化、重复、不可编辑或正文无效。".into());
            }
            undo.push(Undo {
                index: i,
                name: snapshot.names[i].clone(),
                original: std::mem::replace(&mut snapshot.files[i], change.body.clone()),
                target: digest(&change.body),
            });
        }
        if snapshot.files[8..].iter().map(String::len).sum::<usize>() > PROJECT_LIMIT {
            return Err(format!("工程超过 {} MiB。", PROJECT_LIMIT / 1024 / 1024));
        }
        let (docs, source) = load(root)?;
        if crate::pipeline::candidate(&docs, &source) != snapshot.revision {
            return Err("工作区发生变化。".into());
        }
        let log = serde_json::to_string(&undo).map_err(|_| "无法准备恢复记录。")?;
        self.db
            .execute(
                "INSERT INTO publication VALUES(1,?,?,?,?)",
                params![ticket.command, key, ticket.expected, log],
            )
            .map_err(|_| "无法保存恢复记录，未写入。")?;
        // 自此之后的每一个错误出口都必须经过补偿。复读包含未修改的文件及完整名称列表。
        let mut write = || -> Result<(), String> {
            for (change, prior) in changes.iter().zip(&undo) {
                if change.index >= 8 {
                    source.publish(root, change.index - 8, &change.body)?;
                } else {
                    publish(root, change.index, &prior.original, &change.body)
                        .map_err(|_| format!("无法发布 {}。", prior.name))?;
                }
            }
            let verified = self.pipeline(root)?;
            if verified.names != snapshot.names || verified.files != snapshot.files {
                return Err("工作区复核未通过。".into());
            }
            flow.proof = None;
            flow.reviewed = None;
            flow.observations = None;
            let detail = undo
                .iter()
                .map(|entry| format!("发布 {} · {}", entry.name, entry.target))
                .collect::<Vec<_>>()
                .join("\n");
            let files = undo
                .iter()
                .map(|item| specpilot_core::audit::Artifact {
                    name: item.name.clone(),
                    revision: item.target.clone(),
                    bytes: verified.files[item.index].len(),
                })
                .collect();
            let event = self
                .audit
                .local(&flow, specpilot_core::audit::Action::Publication { files });
            self.record(
                &ticket.command,
                ticket.expected,
                &key,
                &flow,
                &detail,
                event,
            )
            .map_err(|_| "无法记录发布。".into())
        };
        if let Err(reason) = write() {
            return if self.recover_set(root).is_ok() {
                Err(format!("{reason} 已恢复原文。"))
            } else {
                Err(format!(
                    "{reason} 恢复尚未完成，请保留现场并检查外部编辑及权限。"
                ))
            };
        }
        Ok(())
    }

    /// 操作失败或重启时幂等撤销未提交的替换。先检查所有目标，再逆序补偿。
    ///
    /// # Errors
    /// 版本、名称或内容冲突时停止并保留日志，避免用历史内容覆盖外部修改。
    pub(crate) fn recover_set(&self, root: &Path) -> Result<(), StoreError> {
        let record: Option<(i64, String)> = self
            .db
            .query_row(
                "SELECT expected,undo FROM publication WHERE id=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((expected, log)) = record else {
            return Ok(());
        };
        let undo: Vec<Undo> = serde_json::from_str(&log).map_err(|_| StoreError::Recovery)?;
        let state = self.pipeline(root).map_err(|_| StoreError::Recovery)?;
        let (docs, source) = load(root).map_err(|_| StoreError::Recovery)?;
        if crate::pipeline::candidate(&docs, &source) != state.revision {
            return Err(StoreError::Recovery);
        }
        let mut seen = BTreeSet::new();
        if state.version != expected
            || undo.is_empty()
            || undo.iter().any(|prior| {
                let i = prior.index;
                !state.editable.contains(&i)
                    || !seen.insert(i)
                    || state.names[i] != prior.name
                    || (state.files[i] != prior.original && digest(&state.files[i]) != prior.target)
            })
        {
            return Err(StoreError::Recovery);
        }
        for prior in undo.iter().rev() {
            let current = &state.files[prior.index];
            if current != &prior.original {
                restore(root, &source, prior.index, current, &prior.original)
                    .map_err(|_| StoreError::Recovery)?;
            }
        }
        self.db.execute("DELETE FROM publication WHERE id=1", [])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use specpilot_core::{flow::Control, Stage, Strategy};
    use specpilot_workspace::{artifact, FILES};

    /// 用设计阶段的两个固定文档验证中断与写入失败，不依赖外部进程。
    fn setup(root: &Path) -> ProjectStore {
        let mut store = ProjectStore::open(root, root).unwrap();
        let mut flow =
            specpilot_core::flow::Flow::transition(None, 1, Control::Create(Strategy::Automatic))
                .unwrap();
        flow.stage = Stage::Design;
        store
            .record(
                "start",
                0,
                "init",
                &flow,
                "设计",
                store.audit.local(
                    &flow,
                    specpilot_core::audit::Action::Control {
                        control: Control::Create(flow.strategy),
                    },
                ),
            )
            .unwrap();
        store
    }

    /// 模拟落盘后记账失败，以及第二份只读导致部分写出。两者都必须恢复缺失与已有文件。
    #[test]
    fn rollback_set() {
        for readonly in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let mut store = setup(root);
            publish(root, 3, "", "旧任务").unwrap();
            let path = root.join(FILES[3]);
            let permissions = path.metadata().unwrap().permissions();
            if readonly {
                let mut flags = permissions.clone();
                flags.set_readonly(true);
                std::fs::set_permissions(&path, flags).unwrap();
            } else {
                store.db.execute_batch("CREATE TRIGGER reject_event BEFORE INSERT ON workflow BEGIN SELECT RAISE(ABORT,'reject'); END;").unwrap();
            }
            let revision = store.pipeline(root).unwrap().revision;
            let files = [2, 3]
                .into_iter()
                .map(|index| Publication {
                    index,
                    body: "新内容".into(),
                    revision: revision.clone(),
                })
                .collect();
            let err = store
                .publish_set(
                    root,
                    Ticket {
                        command: "batch".into(),
                        expected: 1,
                    },
                    files,
                )
                .unwrap_err();
            assert!(err.contains("已恢复"), "{err}");
            assert!(!root.join(FILES[2]).exists());
            assert_eq!(artifact(root, 3).unwrap(), "旧任务");
            assert_eq!(store.head().unwrap().0, 1);
            if readonly {
                std::fs::set_permissions(path, permissions).unwrap()
            }
        }
    }

    /// 重开时第三方改动不被覆盖。解决冲突后再打开才能撤销中断写入。
    #[test]
    fn recover_interrupted_set() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = setup(root);
        let undo = Undo {
            index: 2,
            name: FILES[2].into(),
            original: "旧设计".into(),
            target: digest("新设计"),
        };
        let log = serde_json::to_string(&[undo]).unwrap();
        store
            .db
            .execute(
                "INSERT INTO publication VALUES(1,'batch','fingerprint',1,?)",
                [log],
            )
            .unwrap();
        publish(root, 2, "", "第三方").unwrap();
        drop(store);
        assert!(matches!(
            ProjectStore::open(root, root),
            Err(StoreError::Recovery)
        ));
        publish(root, 2, "第三方", "新设计").unwrap();
        let store = ProjectStore::open(root, root).unwrap();
        assert_eq!(store.pipeline(root).unwrap().files[2], "旧设计");
    }
}
