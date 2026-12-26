//! 只在用户显式选择时保存任务或已完成交接。历史读取不产生模型请求、审批或执行证据。
use crate::{collaboration::Assignment, manuscript::digest, project::ProjectStore};
use serde::{Deserialize, Serialize};
use specpilot_core::flow::{Flow, Life};
use specpilot_core::limits::{PROMPT_LIMIT, REPLY_LIMIT};
use specpilot_executor::Provider;

/// 选择保存的内容，不包含已解析的知识原文。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    /// 与交接摘要一起核对，独立于模型提示中的字段。
    provider: Provider,
    /// 原任务的编辑器目标，仅作为页面匹配条件。
    target: String,
    /// 输入草稿或完整的作者交接。
    job: Assignment,
}

/// 每次整理仅改变一个字段，不允许更新任务正文或提供方。
#[derive(Deserialize)]
pub enum Change {
    /// 单行显示名称，最多八十个字符。
    Rename(String),
    /// 是否排在普通记录之前。
    Pin(bool),
    /// 是否移入归档视图，仍占保存配额。
    Archive(bool),
}

/// 保存、查看、整理和删除项目内的指定副本。
#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Request {
    /// 新增，不覆盖历史。
    Save {
        /// 用户看到的最新研发事件。
        expected: i64,
        /// 完整保存范围。
        context: Box<Context>,
    },
    /// 查看一份副本，实时计算可恢复性。
    Read {
        /// 项目内唯一副本号。
        id: i64,
    },
    /// 只修改用户选定副本的管理属性。
    Organize {
        /// 项目内唯一副本号。
        id: i64,
        /// 显示摘要时看到的记录修订。
        expected: i64,
        /// 单一整理意图。
        change: Change,
    },
    /// 删除本地副本，不改变审计事件。
    Remove {
        /// 未复用的副本号。
        id: i64,
        /// 避免误删已在其他窗口整理过的记录。
        expected: i64,
    },
}

/// 列表只返回索引与管理属性，无须反序列化任务内容。
#[derive(Serialize)]
pub struct Summary {
    /// 选择用序号。
    id: i64,
    /// 所属运行。
    run: i64,
    /// 保存时刻，Unix 秒。
    at: i64,
    /// 初始为原任务前 36 个字符，用户可单独重命名。
    title: String,
    /// 用户选择优先展示。
    pinned: bool,
    /// 已归档记录仍可手动恢复。
    archived: bool,
    /// 独立于工作流版本，每次整理递增。
    revision: i64,
}

/// 用户选中后才读取正文。旧候选可查阅，但不能作为新交接。
#[derive(Serialize)]
pub struct Preview {
    /// 记录原文，不含凭证和已展开知识。
    context: Context,
    /// 当前运行可否接续已完成候选。
    resume: bool,
    /// 只有同一活动阶段允许保留目标。
    same: bool,
}

/// 一次项目级查询结果，不隐式读取其他记录正文。
#[derive(Serialize)]
pub struct History {
    /// 置顶优先，同组最近保存排在前面。
    items: Vec<Summary>,
    /// 最近三十次派发的开始事件，只有时间、事件号和宿主标签。
    events: Vec<(i64, i64, String)>,
    /// 选中时返回。
    preview: Option<Preview>,
}

impl Context {
    /// 检验正文上限和交接资格。任务可能由「准备 Agent 任务」带入整份参考材料，因此与单次发送
    /// 共用上限；候选和评审意见是模型回复，按单份回复限制。用完即清除展开的知识，防止二次序列化落盘。
    ///
    /// # Errors
    /// 非法输入、过期凭据或失效引用不能作为完整候选恢复。
    fn validate(&mut self, store: &ProjectStore, flow: &Flow) -> Result<(), String> {
        let job = &mut self.job;
        job.provider = self.provider;
        if self.target.len() > 1024
            || self.target.chars().any(char::is_control)
            || job.task.trim().is_empty()
            || job.task.len() > PROMPT_LIMIT
            || job.task.contains('\0')
            || job.candidate.is_none() && (job.feedback.is_some() || !job.references.is_empty())
            || [job.candidate.as_ref(), job.feedback.as_ref()]
                .into_iter()
                .flatten()
                .any(|s| s.trim().is_empty() || s.len() > REPLY_LIMIT || s.contains('\0'))
        {
            return Err("任务、目标或候选无效，草稿不保存引用。".into());
        }
        let result = store
            .resolve_knowledge(job)
            .and_then(|_| job.validate(flow));
        job.knowledge.clear();
        result
    }
}

impl ProjectStore {
    /// 独占锁内按摘要版本比较更新，只修改单个元数据字段。
    ///
    /// # Errors
    /// 拒绝空名、控制字符、超长标题、失效编号、旧修订和写盘失败。
    fn organize(&self, id: i64, expected: i64, change: Change) -> Result<(), String> {
        let (title, pinned, archived) = match change {
            Change::Rename(value) => {
                let name = value.trim();
                if name.is_empty()
                    || name.chars().count() > 80
                    || value.chars().any(char::is_control)
                {
                    return Err("名称应为 1～80 个字符的单行文字。".into());
                }
                (Some(name.to_owned()), None, None)
            }
            Change::Pin(value) => (None, Some(value), None),
            Change::Archive(value) => (None, None, Some(value)),
        };
        let count = self
            .db
            .execute(
                "UPDATE sessions SET title=coalesce(?1,title),pinned=coalesce(?2,pinned),
              archived=coalesce(?3,archived),revision=revision+1 WHERE id=?4 AND revision=?5",
                rusqlite::params![title, pinned, archived, id, expected],
            )
            .map_err(|_| "无法保存会话变更。")?;
        if count != 1 {
            return Err("会话已更改或移除，请刷新历史。".into());
        }
        Ok(())
    }

    /// 项目独占锁内保存或读取会话。展示与后续实际派发分别核对资格。
    ///
    /// # Errors
    /// 拒绝过期运行、损坏内容、超量保存或不存在的记录，保留当前编辑。
    pub fn sessions(&mut self, request: Option<Request>) -> Result<History, String> {
        let (version, flow) = self.head().map_err(|_| "无法读取运行信息。")?;
        let active = flow
            .as_ref()
            .filter(|f| f.status == Life::Active && f.pending.is_empty());
        let mut preview = None;
        let error = "无法读取或修改会话记录。";
        match request {
            None => {}
            Some(Request::Save {
                expected,
                mut context,
            }) => {
                let flow = active
                    .filter(|_| expected == version)
                    .ok_or("请先刷新或恢复当前运行。")?;
                context.validate(self, flow)?;
                let title = context.job.task.trim().chars().take(36).collect::<String>();
                let body = serde_json::to_string(&(flow.run, flow.stage, flow.knowledge, context))
                    .map_err(|_| error)?;
                let inserted = self
                    .db
                    .execute(
                        "INSERT INTO sessions(run,at,title,body,checksum)
                     SELECT ?,unixepoch(),?,?,? WHERE (SELECT count(*) FROM sessions)<100",
                        rusqlite::params![flow.run, title, body, digest(&body)],
                    )
                    .map_err(|_| error)?;
                if inserted != 1 {
                    return Err("已有 100 条记录，请先移除不再需要的副本。".into());
                }
            }
            Some(Request::Read { id }) => {
                let (body, checksum): (String, String) = self
                    .db
                    .query_row("SELECT body,checksum FROM sessions WHERE id=?", [id], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })
                    .map_err(|_| error)?;
                if digest(&body) != checksum {
                    return Err("记录校验失败。".into());
                }
                let (run, stage, knowledge, mut context): (
                    i64,
                    specpilot_core::Stage,
                    i64,
                    Context,
                ) = serde_json::from_str(&body).map_err(|_| error)?;
                let matched = active.filter(|f| f.run == run && f.stage == stage);
                let same = matched.is_some();
                let resume = context.job.candidate.is_some()
                    && matched.is_some_and(|f| {
                        f.knowledge == knowledge && context.validate(self, f).is_ok()
                    });
                preview = Some(Preview {
                    context,
                    resume,
                    same,
                });
            }
            Some(Request::Organize {
                id,
                expected,
                change,
            }) => self.organize(id, expected, change)?,
            Some(Request::Remove { id, expected }) => {
                let removed = self
                    .db
                    .execute(
                        "DELETE FROM sessions WHERE id=? AND revision=?",
                        [id, expected],
                    )
                    .map_err(|_| error)?;
                if removed != 1 {
                    return Err("会话已更改或移除，请刷新历史。".into());
                }
            }
        }
        let items = self
            .db
            .prepare("SELECT id,run,at,title,pinned,archived,revision FROM sessions ORDER BY pinned DESC,id DESC LIMIT 100")
            .map_err(|_| error)?
            .query_map([], |r| {
                Ok(Summary {
                    id: r.get(0)?,
                    run: r.get(1)?,
                    at: r.get(2)?,
                    title: r.get(3)?,
                    pinned:r.get(4)?,
                    archived:r.get(5)?,
                    revision:r.get(6)?,
                })
            })
            .map_err(|_| error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| error)?;
        let events = self
            .db
            .prepare(
                "SELECT seq,at_ms,detail FROM workflow WHERE detail LIKE '% · 开始'
             AND json_extract(state,'$.pending')!='' AND json_extract(state,'$.pending')!='Rust CLI'
             ORDER BY seq DESC LIMIT 30",
            )
            .map_err(|_| error)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|_| error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| error)?;
        Ok(History {
            items,
            events,
            preview,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{operation::Ticket, workflow::Request as ControlRequest};
    use specpilot_core::{flow::Control, Strategy};

    /// 旧版副本迁移后可整理，过期修订无法覆盖或移除，原任务与运行版本保持不变。
    #[test]
    fn organize_legacy_history() {
        let dir = tempfile::tempdir().unwrap();
        let open = || ProjectStore::open(dir.path(), dir.path()).unwrap();
        let mut db = open();
        db.workflow(
            Some(ControlRequest {
                command: "new".into(),
                control: Control::Create(Strategy::Automatic),
                expected: 0,
            }),
            None,
        )
        .unwrap();
        for task in ["第一份", "第二份"] {
            let context=serde_json::from_value(serde_json::json!({"provider":"Claude","target":"","job":{"role":"Developer","task":task}})).unwrap();
            db.sessions(Some(Request::Save {
                context,
                expected: 1,
            }))
            .unwrap();
        }
        db.db.execute_batch("DROP TABLE bookmarks; DROP TABLE project_identity; ALTER TABLE workflow DROP COLUMN audit; DROP TABLE blueprints; DROP TABLE layouts; DROP TABLE profiles; ALTER TABLE sessions DROP COLUMN pinned; ALTER TABLE sessions DROP COLUMN archived; ALTER TABLE sessions DROP COLUMN revision; PRAGMA user_version=11;").unwrap();
        drop(db);
        let mut db = open();
        let history = db.sessions(None).unwrap();
        assert_eq!(history.items[0].id, 2);
        assert!(history
            .items
            .iter()
            .all(|row| !row.pinned && !row.archived && row.revision == 0));
        let edit = |expected, change| {
            Some(Request::Organize {
                id: 1,
                expected,
                change,
            })
        };
        for name in ["   ", "两\n行", &"名".repeat(81)] {
            assert!(db.sessions(edit(0, Change::Rename(name.into()))).is_err());
        }
        db.sessions(edit(0, Change::Rename("  接口核对  ".into())))
            .unwrap();
        let pinned = db.sessions(edit(1, Change::Pin(true))).unwrap();
        assert_eq!(pinned.items[0].id, 1);
        assert!(db.sessions(edit(1, Change::Pin(false))).is_err());
        assert!(db
            .sessions(Some(Request::Remove { id: 1, expected: 1 }))
            .is_err());
        db.sessions(edit(2, Change::Archive(true))).unwrap();
        drop(db);
        let mut db = open();
        let saved = db.sessions(Some(Request::Read { id: 1 })).unwrap();
        let row = &saved.items[0];
        assert!(row.pinned && row.archived);
        assert_eq!(row.revision, 3);
        assert_eq!(row.title, "接口核对");
        assert_eq!(saved.preview.unwrap().context.job.task, "第一份");
        db.sessions(edit(3, Change::Archive(false))).unwrap();
        assert_eq!(
            db.sessions(Some(Request::Remove { id: 1, expected: 4 }))
                .unwrap()
                .items
                .len(),
            1
        );
        assert_eq!(db.head().unwrap().0, 1);
    }

    /// 本地模拟回复不会执行模型，完整交接重启后可接续。换任务后只能取回原输入。
    #[test]
    fn restore_and_expire() {
        let base = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let open = || ProjectStore::open(base.path(), project.path()).unwrap();
        let mut db = open();
        db.workflow(
            Some(ControlRequest {
                command: "new".into(),
                control: Control::Create(Strategy::Automatic),
                expected: 0,
            }),
            None,
        )
        .unwrap();
        let mut job: Assignment = serde_json::from_value(
            serde_json::json!({"provider":"Claude","role":"Developer","task":"实现示例"}),
        )
        .unwrap();
        db.operation(
            Ticket {
                command: "job".into(),
                expected: 1,
            },
            &job.label(),
            |f| {
                job.settle(f, "候选")?;
                Ok("完成".into())
            },
        )
        .unwrap();
        let history = db.sessions(None).unwrap();
        assert_eq!(history.events.len(), 1);
        assert!(history.items.is_empty());
        job.candidate = Some("候选".into());
        let context = Box::new(Context {
            provider: Provider::Claude,
            target: "src/main.rs".into(),
            job,
        });
        let id = db
            .sessions(Some(Request::Save {
                expected: 3,
                context,
            }))
            .unwrap()
            .items[0]
            .id;
        drop(db);
        let mut db = open();
        let entry = db
            .sessions(Some(Request::Read { id }))
            .unwrap()
            .preview
            .unwrap();
        assert!(entry.resume && entry.same);
        assert_eq!(entry.context.provider, Provider::Claude);
        assert_eq!(db.head().unwrap().0, 3);
        assert!(ProjectStore::open(base.path(), base.path())
            .unwrap()
            .sessions(Some(Request::Read { id }))
            .is_err());
        db.operation(
            Ticket {
                command: "next".into(),
                expected: 3,
            },
            "测试",
            |flow| {
                flow.handoff = None;
                Ok("已更换".into())
            },
        )
        .unwrap();
        let old = db
            .sessions(Some(Request::Read { id }))
            .unwrap()
            .preview
            .unwrap();
        assert!(!old.resume);
        assert!(db
            .sessions(Some(Request::Save {
                expected: 5,
                context: Box::new(old.context)
            }))
            .is_err());
        db.db.execute("UPDATE sessions SET body='bad'", []).unwrap();
        assert!(db.sessions(Some(Request::Read { id })).is_err());
        assert!(db
            .sessions(Some(Request::Remove { id, expected: 0 }))
            .unwrap()
            .items
            .is_empty());
    }
}
