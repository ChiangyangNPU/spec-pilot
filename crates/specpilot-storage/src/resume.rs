//! 只缓存明确获准的角色回复。重开只读，申请恢复时再次验证完整输入与依赖。
use crate::{manuscript::digest, nodes::prepare, pipeline::Review, project::ProjectStore};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use specpilot_core::limits::REPLY_LIMIT;
use specpilot_core::{flow::Flow, recipe::Route};
use specpilot_workspace::Documents;
use std::collections::BTreeMap;

/// 供窗口选择恢复范围的只读投影。
#[derive(Serialize, Default)]
pub struct Recovery {
    /// 只有范围和每份输入均复核通过才能申请恢复。
    pub valid: bool,
    /// 本机已保存的有效路径。
    pub completed: Vec<String>,
    /// 尚需取得结果的路径，按拓扑排序。
    pub remaining: Vec<String>,
}

/// 本机快照。禁止由 IPC 构造或向窗口下发。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    /// 快照格式，独立于数据库表版本。
    format: u8,
    /// 运行上下文与全部材料的摘要。
    binding: String,
    /// 仅保存完整且已校验的回复。
    replies: BTreeMap<String, Reply>,
}

/// 重建请求时必须匹配包含上游正文的实际提示。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    /// 授权提示的摘要。
    input: String,
    /// 用于下游材料交接的完整原文。
    text: String,
}

/// 仅协调线程可以更新的恢复会话。
pub(crate) struct Resume<'a> {
    /// 复用现有持锁连接。
    store: &'a ProjectStore,
    /// 只包含先前可复用与本次已完成的结果。
    snapshot: Snapshot,
}

/// 运行开始前后临时的 pending 名称不同，其余运行状态必须完全一致。
///
/// # Errors
/// 无法确定输入身份时拒绝保存或恢复。
fn binding(flow: &Flow, revision: &str) -> Result<String, String> {
    let mut stable = flow.clone();
    stable.pending.clear();
    let serialized =
        serde_json::to_string(&(stable, revision)).map_err(|_| "无法核对断点范围。")?;
    Ok(digest(&serialized))
}

impl ProjectStore {
    /// 返回与当前图相关的路径清单。损坏与过期记录仍可由用户主动删除。
    ///
    /// # Errors
    /// 数据库不可用时不猜测是否存在断点。
    pub(crate) fn recovery(
        &self,
        flow: &Flow,
        revision: &str,
        route: &Route,
        docs: &Documents,
    ) -> Result<Option<Recovery>, String> {
        let Some((body, checksum)) = self.read_resume()? else {
            return Ok(None);
        };
        let Ok(snapshot) = Snapshot::verify(body, checksum, binding(flow, revision)?, route, docs)
        else {
            return Ok(Some(Recovery::default()));
        };
        let (completed, remaining) = route
            .jobs
            .iter()
            .map(|j| j.id.clone())
            .partition(|id| snapshot.replies.contains_key(id));
        Ok(Some(Recovery {
            valid: true,
            completed,
            remaining,
        }))
    }

    /// 只读取本项目唯一记录，不回退到历史运行。
    ///
    /// # Errors
    /// 存储错误时不能默认为无记录。
    fn read_resume(&self) -> Result<Option<(String, String)>, String> {
        self.db
            .query_row("SELECT body,checksum FROM resume WHERE id=1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(|_| "无法读取断点。".into())
    }

    /// 主动清除前核对所见事件号，避免误删另一轮刚写入的结果。
    ///
    /// # Errors
    /// 旧版本或删除失败须重新读取。
    pub fn clear_resume(&self, expected: i64) -> Result<(), String> {
        if self.head().map_err(|_| "无法核对运行。")?.0 != expected {
            return Err("运行已变化，请刷新。".into());
        }
        self.delete_resume()
    }

    /// 发布新尝试或完成真实测试后清除旧断点。只影响本项目临时表。
    ///
    /// # Errors
    /// 删除失败时不能报告已经清除。
    pub(crate) fn delete_resume(&self) -> Result<(), String> {
        self.db
            .execute("DELETE FROM resume", [])
            .map_err(|_| "无法清除断点。")?;
        Ok(())
    }
}

impl Snapshot {
    /// 拒绝伪造路径、缺失上游、漂移输入和损坏的正文，确保任何复用发生前已检查整份快照。
    ///
    /// # Errors
    /// 无法按同一拓扑重建提示时要求从头执行。
    fn verify(
        body: String,
        checksum: String,
        binding: String,
        route: &Route,
        docs: &Documents,
    ) -> Result<Self, String> {
        let invalid = "断点已损坏或输入有变化，请从头执行。";
        // 每个任务至多保存一份回复，控制符经 JSON 转义后至多六倍，另留任务编号与输入
        // 摘要的余量。旧值固定 4 MiB：回复上限放开到 256 KiB 后，八份满额回复的运行就
        // 无法续跑。
        let budget = route.jobs.len() * (6 * REPLY_LIMIT + 512);
        if body.len() > budget || digest(&body) != checksum {
            return Err(invalid.into());
        }
        let snapshot: Self = serde_json::from_str(&body).map_err(|_| invalid)?;
        if snapshot.format != 1 || snapshot.binding != binding {
            return Err(invalid.into());
        }
        let mut verified = BTreeMap::new();
        let mut available = std::collections::BTreeSet::new();
        for job in &route.jobs {
            // 独占操作没有可复用的正文，恢复时会在派发下游前再次逐一确认。
            if matches!(job.task, specpilot_core::node::Task::Local(_)) {
                if job.after.is_subset(&available) {
                    available.insert(job.id.clone());
                }
                continue;
            }
            let Some(entry) = snapshot.replies.get(&job.id) else {
                continue;
            };
            if !job.after.is_subset(&available)
                || entry.text.len() > REPLY_LIMIT
                || entry.text.contains('\0')
                || entry.text.trim().is_empty()
                || digest(&prepare(job, docs, &verified)?.prompt) != entry.input
            {
                return Err(invalid.into());
            }
            available.insert(job.id.clone());
            verified.insert(job.id.clone(), entry.text.clone());
        }
        if verified.len() != snapshot.replies.len() {
            return Err(invalid.into());
        }
        Ok(snapshot)
    }
}

impl<'a> Resume<'a> {
    /// 处理显式保存与重试意图，先原子撤销目标及传递后继，再允许本轮派发。
    ///
    /// # Errors
    /// 版本失效、未知目标、用户未允许本地存储或写入失败时不继续。
    pub(crate) fn begin(
        store: &'a ProjectStore,
        flow: &Flow,
        review: &Review,
        route: &Route,
        docs: &Documents,
    ) -> Result<Option<Self>, String> {
        if !review.keep {
            if review.resume.is_some() {
                return Err("继续运行需要允许本机断点。".into());
            }
            store.delete_resume()?;
            return Ok(None);
        }
        let binding = binding(flow, &review.revision)?;
        let snapshot = if let Some(target) = &review.resume {
            let (body, checksum) = store.read_resume()?.ok_or("断点已经清除。")?;
            let mut old = Snapshot::verify(body, checksum, binding, route, docs)?;
            if target != "Continue" && !route.jobs.iter().any(|j| &j.id == target) {
                return Err("重试目标不属于本次运行。".into());
            }
            let mut invalid = std::collections::BTreeSet::new();
            for job in &route.jobs {
                if job.id == *target || !job.after.is_disjoint(&invalid) {
                    invalid.insert(job.id.clone());
                    old.replies.remove(&job.id);
                }
            }
            old
        } else {
            Snapshot {
                format: 1,
                binding,
                replies: BTreeMap::new(),
            }
        };
        let result = Self { store, snapshot };
        result.persist()?;
        Ok(Some(result))
    }

    /// 只有本轮已验证的原文才能参与后继提示的构造。
    pub(crate) fn reuse(&self, id: &str) -> Option<&str> {
        self.snapshot.replies.get(id).map(|r| r.text.as_str())
    }

    /// 逐项提交成功节点。进程中断时最多丢失尚未提交的工作。
    ///
    /// # Errors
    /// 磁盘写入失败时停止后继派发。
    pub(crate) fn save(&mut self, id: &str, input: String, text: &str) -> Result<(), String> {
        self.snapshot.replies.insert(
            id.into(),
            Reply {
                input,
                text: text.into(),
            },
        );
        self.persist()
    }

    /// 单条 SQL 在同一事务替换原文与完整性摘要。
    ///
    /// # Errors
    /// 编码或落盘失败保留上一次完整记录。
    fn persist(&self) -> Result<(), String> {
        let body = serde_json::to_string(&self.snapshot).map_err(|_| "断点编码失败。")?;
        self.store
            .db
            .execute(
                "INSERT OR REPLACE INTO resume(id,body,checksum) VALUES(1,?,?)",
                params![body, digest(&body)],
            )
            .map_err(|_| "断点保存失败。")?;
        Ok(())
    }
}
