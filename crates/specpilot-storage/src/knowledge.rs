//! 项目知识的不可变修订、运行快照与实际引用。所有操作都在项目独占锁内进行。
use crate::{
    collaboration::{Assignment, Role},
    manuscript::digest,
    operation::Ticket,
    project::ProjectStore,
    StoreError,
};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use specpilot_core::{
    flow::Life,
    limits::{PROMPT_LIMIT, TASK_LIMIT},
};

/// 人工维护的项目知识。明文只进入项目库、窗口预览与授权后的模型请求。
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Material {
    /// 可选的项目分类，空值保持旧版 JSON 与交接内容一致。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub category: String,
    /// 标题供本地检索。
    pub title: String,
    /// 可为空格分段的纯文本，禁止空白条目和空字符。
    pub body: String,
    /// 无限定时所有作者角色均可选择。
    pub role: Option<Role>,
    /// 禁用后历史可查，禁止继续发送。
    pub enabled: bool,
}

/// 一份不可变修订。序号为项目级单调版本，前驱用于逐版回看。
#[derive(Serialize)]
pub struct Revision {
    /// 条目标识，等于初版序号。
    pub item: i64,
    /// 当前修订号。
    pub seq: i64,
    /// 上一版的项目修订号。
    pub previous: Option<i64>,
    /// 标识、前驱与原文的摘要。
    pub hash: String,
    /// 经校验的角色、标题和正文。
    pub material: Material,
}

/// 窗口主动选择的引用，不允许提交知识正文。
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    /// 用户预览的实际版本。
    pub seq: i64,
    /// 所见条目的完整摘要。
    pub hash: String,
}

/// 在同一项目锁下投影的最新条目与运行可选条目。
#[derive(Serialize)]
pub struct Knowledge {
    /// 最新项目知识版本。
    pub version: i64,
    /// 当前活动运行号。
    pub run: Option<i64>,
    /// 运行冻结的知识上界。
    pub baseline: i64,
    /// 同步快照前需要比较的研发事件号。
    pub expected: i64,
    /// 本地检索及维护的全部最新条目，包含停用项。
    pub items: Vec<Revision>,
    /// 本次运行固定且仍有发送资格的条目，尚未按作者筛选。
    pub pinned: Vec<Revision>,
}

/// 单条编辑和运行快照切换分开提交，防止编辑时影响当前运行。
#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Request {
    /// 旧版号为空表示创建，非空必须为条目最新修订。
    Save {
        /// 当前预览的项目知识版本。
        version: i64,
        /// 被替换的条目版本。
        previous: Option<i64>,
        /// 新内容及角色。
        material: Material,
    },
    /// 仅创建新条目，按用户核对后的文本一次性拆分并追加。
    Import {
        /// 对话框开启前见到的最新版本。
        version: i64,
        /// 已经人工核对的文档及分类。
        material: Material,
    },
    /// 主动接受已展示的知识库版本，仅影响后续任务。
    Apply {
        /// 用户核对过的知识库序号。
        version: i64,
        /// 活动运行的命令号与事件版本。
        ticket: Ticket,
    },
}

/// 用稳定的元数据、修订关系与实际持久化内容绑定引用，禁止按标题猜测身份。
fn fingerprint(item: i64, seq: i64, previous: Option<i64>, text: &str) -> String {
    digest(&format!(
        "knowledge-1:{item}:{seq}:{}:{text}",
        previous.unwrap_or(0)
    ))
}

/// 读取一行存储记录。列顺序固定为修订号、条目号、前驱、启用标记、正文与摘要，
/// 单条回读与列表查询共用，见 [`ProjectStore::knowledge_revision`]。
fn stored(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(i64, i64, Option<i64>, bool, String, String)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

/// 把一行存储记录还原为修订并复核摘要，历史正文只在本地显示。
///
/// # Errors
/// 编码失败、启用标记与正文不一致或摘要不符时拒绝返回。
fn decode_revision(
    row: &(i64, i64, Option<i64>, bool, String, String),
) -> Result<Revision, String> {
    let (seq, item, previous, enabled, text, hash) = row;
    let material: Material = serde_json::from_str(text).map_err(|_| "知识格式无效。")?;
    if !material.valid()
        || material.enabled != *enabled
        || fingerprint(*item, *seq, *previous, text) != *hash
    {
        return Err("知识版本校验失败。".into());
    }
    Ok(Revision {
        item: *item,
        seq: *seq,
        previous: *previous,
        hash: hash.clone(),
        material,
    })
}

impl Material {
    /// 写入和反序列化后使用相同的字节预算，避免把损坏内容带入授权框。
    ///
    /// 正文与任务、回复共用单份文本上限。旧值 4096 字节把一份接口约定或决策记录也拦在外面。
    fn valid(&self) -> bool {
        !self.title.trim().is_empty()
            && !self.body.trim().is_empty()
            && self.category.len() <= 48
            && !self.category.chars().any(char::is_control)
            && self.category.trim() == self.category
            && self.title.len() <= 160
            && self.body.len() <= TASK_LIMIT
            && !self.title.chars().any(char::is_control)
            && !self.body.contains('\0')
    }

    /// 以 UTF-8 边界切分正文，后半段有换行时优先保持整行，禁止无声截断。
    ///
    /// 整份文档最多 [`PROMPT_LIMIT`]，单段最多 [`TASK_LIMIT`]。绝大多数文档一段即可存下，
    /// 只有超过单条上限的长文档才会拆成多条。
    ///
    /// # Errors
    /// 文档超限或分段后存在空白条目、非法元数据时返回错误。
    fn parts(&self) -> Result<Vec<Material>, String> {
        if self.title.trim().is_empty()
            || self.title.len() > 140
            || self.body.trim().is_empty()
            || self.body.len() > PROMPT_LIMIT
        {
            return Err("导入需要非空标题和正文，分别最多 140 字节和 1 MiB。".into());
        }
        let mut rest = self.body.as_str();
        let mut chunks = Vec::new();
        while rest.len() > TASK_LIMIT {
            let mut end = TASK_LIMIT;
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            if let Some(pos) = rest[..end].rfind('\n').filter(|pos| *pos >= TASK_LIMIT / 2) {
                end = pos + 1;
            }
            chunks.push(&rest[..end]);
            rest = &rest[end..];
        }
        chunks.push(rest);
        let count = chunks.len();
        let mut result = Vec::with_capacity(count);
        for (index, chunk) in chunks.into_iter().enumerate() {
            let part = Material {
                title: if count == 1 {
                    self.title.clone()
                } else {
                    format!("{} · {}/{count}", self.title, index + 1)
                },
                body: chunk.into(),
                category: self.category.clone(),
                role: self.role,
                enabled: self.enabled,
            };
            if !part.valid() {
                return Err("请检查分类、标题和正文，移除空白分段或非法字符。".into());
            }
            result.push(part);
        }
        Ok(result)
    }
}

/// 单条编辑与批量导入复用同一摘要格式，事务范围由调用者决定。
///
/// # Errors
/// 编码失败或序号冲突时拒绝追加。
fn append_material(
    db: &Connection,
    seq: i64,
    item: i64,
    previous: Option<i64>,
    material: &Material,
) -> Result<(), String> {
    let text = serde_json::to_string(material).map_err(|_| "无法编码知识。")?;
    let hash = fingerprint(item, seq, previous, &text);
    db.execute(
        "INSERT INTO knowledge(seq,item,previous,enabled,material,hash) VALUES(?,?,?,?,?,?)",
        params![seq, item, previous, material.enabled, text, hash],
    )
    .map_err(|_| "无法保存知识版本。")?;
    Ok(())
}

impl ProjectStore {
    /// 取得运行快照可绑定的知识上界，旧项目默认零条目。
    ///
    /// # Errors
    /// 序号缺失或查询失败时拒绝新建运行。
    pub(crate) fn knowledge_version(&self) -> Result<i64, StoreError> {
        let (count, last): (i64, i64) = self.db.query_row(
            "SELECT count(*),coalesce(max(seq),0) FROM knowledge",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count != last {
            return Err(StoreError::Unsupported);
        }
        Ok(last)
    }

    /// 按项目修订号回读并复核摘要，历史正文只在本地显示。
    ///
    /// # Errors
    /// 未知版本、启用标记与正文不一致或正文损坏时拒绝返回。
    pub fn knowledge_revision(&self, seq: i64) -> Result<Revision, String> {
        let row = self
            .db
            .query_row(
                "SELECT seq,item,previous,enabled,material,hash FROM knowledge WHERE seq=?",
                [seq],
                stored,
            )
            .map_err(|_| "知识版本不存在。")?;
        decode_revision(&row)
    }

    /// 以每条知识在上界内的最后一版构造列表。已停用过的旧引用不会因重启用自动恢复。
    ///
    /// 条目数不设配额，因此一次查询取回全部候选行，再逐行复核摘要，不按条目逐次查询。
    ///
    /// # Errors
    /// 存储损坏或无法完整读取时拒绝部分列表。
    fn revisions(&self, limit: i64, active: bool) -> Result<Vec<Revision>, String> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT k.seq,k.item,k.previous,k.enabled,k.material,k.hash FROM knowledge k
            WHERE k.seq IN (SELECT max(seq) FROM knowledge WHERE seq<=? GROUP BY item)
            AND (?=0 OR (k.enabled=1 AND NOT EXISTS
            (SELECT 1 FROM knowledge n WHERE n.item=k.item AND n.seq>k.seq AND n.enabled=0)))
            ORDER BY k.seq DESC",
            )
            .map_err(|_| "无法查询项目知识。")?;
        let rows = stmt
            .query_map(params![limit, active], stored)
            .map_err(|_| "知识列表不可用。")?;
        rows.map(|row| {
            row.map_err(|_| "知识序号无效。".to_owned())
                .and_then(|row| decode_revision(&row))
        })
        .collect()
    }

    /// 判断条目在指定修订号之后是否已有更新的修订。
    ///
    /// # Errors
    /// 查询失败时拒绝保存。
    fn superseded(&self, item: i64, seq: i64) -> Result<bool, String> {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM knowledge WHERE item=?1 AND seq>?2)",
                params![item, seq],
                |row| row.get(0),
            )
            .map_err(|_| "无法查询项目知识。".into())
    }

    /// 在核对旧版本后追加一条修订，更新与停用均保留完整历史。条目数不设配额。
    ///
    /// # Errors
    /// 过期、无变化、无效正文或写入失败时不覆盖既有条目。
    fn save_knowledge(
        &self,
        version: i64,
        previous: Option<i64>,
        material: Material,
    ) -> Result<(), String> {
        if !material.valid() {
            return Err("请检查标题、正文和分类，分别最多 160 字节、256 KiB 和 48 字节。".into());
        }
        let seq = version + 1;
        let item = if let Some(prior) = previous {
            // 只回读被替换的那一版并复核摘要，不为了保存一条而加载整个知识库。
            let stale = "该条目已有更新，请刷新。";
            let current = self.knowledge_revision(prior).map_err(|_| stale)?;
            if self.superseded(current.item, prior)? {
                return Err(stale.into());
            }
            if current.material == material {
                return Err("本次没有修改。".into());
            }
            current.item
        } else {
            seq
        };
        append_material(&self.db, seq, item, previous, &material)
    }

    /// 先校验整个文档，再在单一事务内创建连续的新条目。条目数不设配额。
    ///
    /// # Errors
    /// 任意段失败时回滚，绝不留下部分条目。
    fn import_document(&mut self, mut version: i64, material: Material) -> Result<i64, String> {
        let parts = material.parts()?;
        let tx = self.db.transaction().map_err(|_| "无法开始导入。")?;
        for part in parts {
            version += 1;
            append_material(&tx, version, version, None, &part)?;
        }
        tx.commit().map_err(|_| "文档导入失败。")?;
        Ok(version)
    }

    /// 在项目独占锁中提交可选意图，再返回更新后的知识及运行基线。
    ///
    /// # Errors
    /// 数据不完整、版本冲突或运行不可更新时保留原版本。
    pub fn knowledge(&mut self, request: Option<Request>) -> Result<Knowledge, String> {
        let mut version = self.knowledge_version().map_err(|_| "知识库版本异常。")?;
        let (mut expected, current) = self.head().map_err(|_| "无法核对运行。")?;
        let mut active = current.filter(|f| f.status == Life::Active && f.pending.is_empty());
        match request {
            Some(Request::Save {
                version: seen,
                previous,
                material,
            }) if seen == version => {
                self.save_knowledge(version, previous, material)?;
                version += 1;
            }
            Some(Request::Import {
                version: seen,
                material,
            }) if seen == version => {
                version = self.import_document(version, material)?;
            }
            Some(Request::Apply {
                version: seen,
                ticket,
            }) if seen == version => {
                let flow = active.as_mut().ok_or("请先恢复或新建运行。")?;
                let key = self
                    .pending(&ticket.command, ticket.expected, &("knowledge", version))
                    .map_err(|_| "运行版本已变化。")?;
                if let Some(key) = key {
                    if version <= flow.knowledge {
                        return Err("没有更新的知识。".into());
                    }
                    flow.knowledge = version;
                    flow.reviewed = None;
                    flow.handoff = None;
                    self.record(
                        &ticket.command,
                        expected,
                        &key,
                        flow,
                        &format!("应用项目知识快照 v{version}"),
                        self.audit
                            .local(flow, specpilot_core::audit::Action::Knowledge),
                    )
                    .map_err(|_| "无法更新知识快照。")?;
                    expected += 1;
                }
            }
            Some(_) => return Err("知识库已有更新，请保留修改并刷新后合并。".into()),
            None => {}
        }
        let baseline = active.as_ref().map_or(0, |f| f.knowledge);
        if !(0..=version).contains(&baseline) {
            return Err("运行知识快照无效。".into());
        }
        Ok(Knowledge {
            version,
            run: active.map(|f| f.run),
            baseline,
            expected,
            items: self.revisions(version, false)?,
            pinned: self.revisions(baseline, true)?,
        })
    }

    /// 只将运行快照允许、摘要匹配且属于作者角色的条目交给任务。
    ///
    /// 条数不设上限。每条正文至多一份单份文本，合计体积由 [`Assignment::prompt`] 的
    /// 单次发送预算约束，超限时在原生授权前拒绝。
    ///
    /// # Errors
    /// 失效、重复或越权引用一律在原生授权前拒绝。
    pub fn resolve_knowledge(&self, job: &mut Assignment) -> Result<(), String> {
        job.knowledge.clear();
        if job.references.is_empty() {
            return Ok(());
        }
        let flow = self
            .head()
            .map_err(|_| "无法读取运行。")?
            .1
            .filter(|f| f.status == Life::Active)
            .ok_or("需要活动运行。")?;
        let mut allowed = self.revisions(flow.knowledge, true)?;
        for reference in &job.references {
            let index = allowed
                .iter()
                .position(|entry| {
                    entry.seq == reference.seq
                        && entry.hash == reference.hash
                        && entry.material.role.is_none_or(|role| role == job.role)
                })
                .ok_or("知识已停用、版本过期、重复或不适用于当前角色。")?;
            job.knowledge.push(allowed.remove(index));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow;
    use specpilot_core::{flow::Control, Strategy};
    use std::sync::atomic::AtomicBool;

    /// 从测试中上一次知识版本构造保存意图，每次编辑都产生独立修订。
    fn save(version: i64, body: &str, enabled: bool) -> Option<Request> {
        Some(Request::Save {
            version,
            previous: (version > 0).then_some(version),
            material: Material {
                category: String::new(),
                title: "项目规范".into(),
                body: body.into(),
                role: Some(Role::Developer),
                enabled,
            },
        })
    }

    /// 创建时固定知识上界，恢复、修订与交接不可静默提升到更新的材料。
    #[test]
    fn freeze_and_authorize() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::open(dir.path(), dir.path()).unwrap();
        let before = store.knowledge(save(0, "资料甲", true)).unwrap();
        assert!(before.pinned.is_empty());
        store
            .workflow(
                Some(workflow::Request {
                    command: "new".into(),
                    expected: 0,
                    control: Control::Create(Strategy::Automatic),
                }),
                None,
            )
            .unwrap();
        let view = store.knowledge(save(1, "资料乙", true)).unwrap();
        assert_eq!(view.baseline, 1);
        assert_eq!(view.items[0].previous, Some(1));
        assert_eq!(view.pinned[0].material.body, "资料甲");
        assert!(store.knowledge(save(1, "过期修改", true)).is_err());
        let hash = view.pinned[0].hash.clone();
        let task = |role| Assignment {
            provider: Default::default(),
            task: "核对输出".into(),
            candidate: None,
            feedback: None,
            role,
            references: vec![Reference {
                seq: 1,
                hash: hash.clone(),
            }],
            knowledge: vec![],
        };
        assert!(store.resolve_knowledge(&mut task(Role::Tester)).is_err());
        let mut wrong = task(Role::Developer);
        wrong.references[0].hash = "伪造".into();
        assert!(store.resolve_knowledge(&mut wrong).is_err());
        let mut duplicate = task(Role::Developer);
        duplicate.references.push(Reference {
            seq: 1,
            hash: hash.clone(),
        });
        assert!(store.resolve_knowledge(&mut duplicate).is_err());
        let result = store
            .schedule(
                Ticket {
                    command: "roles".into(),
                    expected: 1,
                },
                task(Role::Developer),
                &AtomicBool::new(false),
                |_, prompt| {
                    assert!(prompt.contains("资料甲") && !prompt.contains("资料乙"));
                    Ok(())
                },
                |_, prompt| {
                    assert!(prompt.contains("资料甲"));
                    Ok("有效结果".into())
                },
            )
            .unwrap();
        assert_eq!(result.completed, 3);
        let history = store.workflow(None, None).unwrap();
        assert!(history.events[0].detail.contains(&hash));
        assert!(!serde_json::to_string(&history).unwrap().contains("资料甲"));
        drop(store);
        let mut store = ProjectStore::open(dir.path(), dir.path()).unwrap();
        let update = |version| {
            Some(Request::Apply {
                version,
                ticket: Ticket {
                    command: "switch".into(),
                    expected: 7,
                },
            })
        };
        assert!(store.knowledge(update(1)).is_err());
        assert_eq!(store.knowledge(update(2)).unwrap().baseline, 2);
        assert_eq!(store.knowledge(update(2)).unwrap().expected, 8);
        let flow = store.head().unwrap().1.unwrap();
        assert!(flow.handoff.is_none());
        assert_eq!(flow.revise().unwrap().knowledge, 2);
        assert!(store.resolve_knowledge(&mut task(Role::Developer)).is_err());
        assert!(store
            .knowledge(save(2, "资料乙", false))
            .unwrap()
            .pinned
            .is_empty());
        assert!(store
            .knowledge(save(3, "资料乙", true))
            .unwrap()
            .pinned
            .is_empty());
        assert_eq!(store.knowledge_revision(1).unwrap().material.body, "资料甲");
    }

    /// 旧项目升级为空知识库。非法输入、伪造正文、损坏的修订及跨项目引用不能使用。
    #[test]
    fn invalid_knowledge() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::open(dir.path(), dir.path()).unwrap();
        store
            .db
            .execute_batch("DROP TABLE bookmarks; DROP TABLE project_identity; ALTER TABLE workflow DROP COLUMN audit; DROP TABLE blueprints; DROP TABLE layouts; DROP TABLE profiles; DROP TABLE node_logs; DROP TABLE resume; DROP TABLE sessions; DROP TABLE recipes; DROP TABLE knowledge; PRAGMA user_version=6;")
            .unwrap();
        drop(store);
        let mut store = ProjectStore::open(dir.path(), dir.path()).unwrap();
        assert_eq!(store.knowledge(None).unwrap().version, 0);
        assert!(store.knowledge(save(0, "  ", true)).is_err());
        assert!(store
            .knowledge(save(0, &"大".repeat(TASK_LIMIT / 3 + 1), true))
            .is_err());
        // 恰好一份单份文本的正文整条保存，不再按 4096 字节拒绝。
        assert_eq!(
            store
                .knowledge(save(0, &"大".repeat(TASK_LIMIT / 3), true))
                .unwrap()
                .version,
            1
        );
        assert!(serde_json::from_str::<Assignment>(
            r#"{"role":"Developer","task":"test","knowledge":[]}"#
        )
        .is_err());
        store.knowledge(save(1, "资料", true)).unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut local = ProjectStore::open(dir.path(), other.path()).unwrap();
        assert!(local.knowledge(None).unwrap().items.is_empty());
        store
            .db
            .execute("UPDATE knowledge SET hash='broken'", [])
            .unwrap();
        assert!(store.knowledge(None).is_err());
    }

    /// 旧版原文与摘要不变。超过单条上限的中文长文档在字符边界拆分且可还原，分类在当前版本和冻结后均随条目保存。
    #[test]
    fn documents_and_legacy_material() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = ProjectStore::open(dir.path(), dir.path()).unwrap();
        let raw = r#"{"title":"旧条目","body":"约定","role":null,"enabled":true}"#;
        let mut material: Material = serde_json::from_str(raw).unwrap();
        assert_eq!(serde_json::to_string(&material).unwrap(), raw);
        db.knowledge(Some(Request::Save {
            version: 0,
            previous: None,
            material,
        }))
        .unwrap();
        material = db.knowledge_revision(1).unwrap().material;
        assert!(material.category.is_empty());
        material.category = "接口".into();
        // 264000 字节略超单条上限，切点落在“约定”两个字之间，必须退到字符边界。
        material.body = "约定".repeat(44_000);
        let expected = material.body.clone();
        let view = db
            .knowledge(Some(Request::Import {
                version: 1,
                material,
            }))
            .unwrap();
        assert_eq!(view.version, 3);
        assert_eq!(view.items[0].material.category, "接口");
        assert_eq!(
            view.items[..2]
                .iter()
                .rev()
                .map(|e| e.material.body.as_str())
                .collect::<String>(),
            expected
        );
        assert!(view.pinned.is_empty());
    }

    /// 中间段写入错误必须回滚，失效版本不可导入，分类和整份文档有独立上限。
    #[test]
    fn import_is_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = ProjectStore::open(dir.path(), dir.path()).unwrap();
        db.db.execute_batch("CREATE TRIGGER reject_second BEFORE INSERT ON knowledge WHEN NEW.seq=2 BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
        let mut material = Material {
            title: "分段".into(),
            category: "大".repeat(17),
            body: "a".repeat(TASK_LIMIT + 1),
            role: None,
            enabled: true,
        };
        assert!(material.parts().is_err());
        material.category.clear();
        assert_eq!(material.parts().unwrap().len(), 2);
        assert!(db
            .knowledge(Some(Request::Import {
                version: 0,
                material
            }))
            .is_err());
        assert_eq!(db.knowledge_version().unwrap(), 0);
        let mut material = Material {
            title: "文档".into(),
            category: String::new(),
            body: "a".repeat(PROMPT_LIMIT + 1),
            role: None,
            enabled: true,
        };
        assert!(material.parts().is_err());
        // 恰好 1 MiB 的文档按单条上限正好分成四段。
        material.body = "a".repeat(PROMPT_LIMIT);
        assert_eq!(material.parts().unwrap().len(), 4);
        material.body = "合法".into();
        assert!(db
            .knowledge(Some(Request::Import {
                version: 1,
                material
            }))
            .is_err());
    }

    /// 引用不再限制条数，五条知识全部随任务发送；合计体积仍由单次发送预算约束。
    #[test]
    fn references_are_bounded_by_bytes_not_count() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::open(dir.path(), dir.path()).unwrap();
        let mut version = 0;
        let mut references = Vec::new();
        let mut first = String::new();
        for i in 0..5 {
            let view = store
                .knowledge(Some(Request::Save {
                    version,
                    previous: None,
                    material: Material {
                        category: String::new(),
                        title: format!("资料{i}"),
                        body: format!("第{i}份资料"),
                        role: None,
                        enabled: true,
                    },
                }))
                .unwrap();
            version = view.version;
            let hash = view.items[0].hash.clone();
            if i == 0 {
                first = hash.clone();
            }
            references.push(Reference { seq: version, hash });
        }
        store
            .workflow(
                Some(workflow::Request {
                    command: "new".into(),
                    expected: 0,
                    control: Control::Create(Strategy::Automatic),
                }),
                None,
            )
            .unwrap();
        let mut job = Assignment {
            provider: Default::default(),
            task: "核对输出".into(),
            candidate: None,
            feedback: None,
            role: Role::Developer,
            references,
            knowledge: vec![],
        };
        store.resolve_knowledge(&mut job).unwrap();
        assert_eq!(job.knowledge.len(), 5);
        let prompt = job.prompt().unwrap();
        for i in 0..5 {
            assert!(prompt.contains(&format!("第{i}份资料")));
        }
        assert_eq!(job.label().matches("项目知识").count(), 5);
        // 重复引用仍被拒绝，不能靠重复条目放大同一条材料。
        job.references.push(Reference {
            seq: 1,
            hash: first,
        });
        assert!(store.resolve_knowledge(&mut job).is_err());
        // 五条满额正文合计 1.25 MiB：条数合法但超过单次发送上限，必须在授权前拒绝。
        // 运行固定知识版本，改大的条目要显式应用到当前运行后才能被引用。
        let expected = store.knowledge(None).unwrap().expected;
        let mut references = Vec::new();
        for i in 0..5 {
            let view = store
                .knowledge(Some(Request::Save {
                    version,
                    previous: Some(i + 1),
                    material: Material {
                        category: String::new(),
                        title: format!("资料{i}"),
                        body: "a".repeat(TASK_LIMIT),
                        role: None,
                        enabled: true,
                    },
                }))
                .unwrap();
            version = view.version;
            references.push(Reference {
                seq: version,
                hash: view.items[0].hash.clone(),
            });
        }
        let mut heavy = Assignment {
            provider: Default::default(),
            task: "核对输出".into(),
            candidate: None,
            feedback: None,
            role: Role::Developer,
            references,
            knowledge: vec![],
        };
        assert!(store.resolve_knowledge(&mut heavy).is_err());
        store
            .knowledge(Some(Request::Apply {
                version,
                ticket: Ticket {
                    command: "heavy".into(),
                    expected,
                },
            }))
            .unwrap();
        store.resolve_knowledge(&mut heavy).unwrap();
        assert_eq!(heavy.knowledge.len(), 5);
        assert!(heavy.prompt().unwrap_err().contains("超过 1 MiB 上限"));
    }

    /// 条目数不设配额：超过旧的 128 条仍可继续保存，长文档照常导入，修改旧条目只回读被替换的那一版。
    #[test]
    fn entries_are_not_capped() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::open(dir.path(), dir.path()).unwrap();
        let mut version = 0;
        for i in 0..130 {
            let view = store
                .knowledge(Some(Request::Save {
                    version,
                    previous: None,
                    material: Material {
                        category: String::new(),
                        title: format!("条目{i}"),
                        body: format!("第{i}条"),
                        role: None,
                        enabled: true,
                    },
                }))
                .unwrap();
            version = view.version;
        }
        assert_eq!(version, 130);
        // 修改最早的一条：只回读该版本，条目数不变，也不串到别的条目。
        let view = store
            .knowledge(Some(Request::Save {
                version,
                previous: Some(1),
                material: Material {
                    category: String::new(),
                    title: "条目0".into(),
                    body: "第0条·已修订".into(),
                    role: None,
                    enabled: true,
                },
            }))
            .unwrap();
        assert_eq!((view.version, view.items.len()), (131, 130));
        assert_eq!(view.items[0].item, 1);
        let view = store
            .knowledge(Some(Request::Import {
                version: 131,
                material: Material {
                    category: String::new(),
                    title: "长文档".into(),
                    body: "a".repeat(PROMPT_LIMIT),
                    role: None,
                    enabled: true,
                },
            }))
            .unwrap();
        assert_eq!((view.version, view.items.len()), (135, 134));
        assert_eq!(view.items[0].material.title, "长文档 · 4/4");
    }
}
