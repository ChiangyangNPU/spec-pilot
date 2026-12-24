//! 持锁协调线程写入的节点审计记录。只保存固定字段，避免把任意诊断文本当作观测值。
use crate::{nodes::NodeState, project::ProjectStore, StoreError};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use specpilot_core::{
    node::{Action, Task},
    recipe::Route,
};
use std::collections::BTreeMap;

/// 限定可记录的失败环节。具体报错只由当前窗口展示。
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Issue {
    /// 缺少上游、材料不完整或输入过大。
    Preparation,
    /// 原生确认或程序预检失败。
    Authorization,
    /// 命令、模型或执行协议失败。
    Execution,
    /// 断点未保存成功。
    Checkpoint,
    /// 运行前后材料不再匹配。
    Changed,
    /// 程序完成但未满足行为判据。
    Assertions,
}

/// 业务字段由调度器和执行器构造，窗口只能读取。
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// 完整调用路径，同一子图的不同调用实例独立记录。
    pub path: String,
    /// 从一开始的调度批次，根出口排在所有批次之后。
    pub batch: usize,
    /// 固定动作或提供方与角色，不含任务正文。
    pub kind: String,
    /// 缺失表示从未持久化终态，读取时不可推断成功或失败。
    pub state: Option<NodeState>,
    /// 单调时钟观测的毫秒数，未启动时留空。
    pub ms: Option<u64>,
    /// 有序的进程类别与真实退出码，含完成读取的非零值。
    pub codes: Vec<(String, i32)>,
    /// 实际发送候选的内容摘要。
    pub(crate) input: Option<String>,
    /// 成功回复的内容摘要。
    pub(crate) output: Option<String>,
    /// 仅记录失败环节，取消或阻断时不附加诊断。
    pub(crate) issue: Option<Issue>,
}

/// 本次尝试的内存缓冲，仅在项目服务的协调线程上修改。
pub(crate) struct Journal<'a> {
    /// 同一把项目锁下的唯一连接。
    store: &'a ProjectStore,
    /// 与工作流开始事件一致。
    attempt: i64,
    /// 只保留尚未提交终态的节点，防止重复记账。
    pending: BTreeMap<String, Record>,
}

/// 记录不完整时不能继续颁发阶段证明。
const WRITE_ERROR: &str = "无法保存节点日志，请核对本机项目库。";

impl<'a> Journal<'a> {
    /// 在派发外部任务前原子注册整份计划。逆序写入便于倒序分页时同批按计划展示。
    ///
    /// # Errors
    /// 未知节点、重复路径、缺少事件或写入失败时拒绝启动。
    pub(crate) fn begin(
        store: &'a ProjectStore,
        run: i64,
        attempt: i64,
        route: &Route,
    ) -> Result<Self, String> {
        let mut plan = Vec::new();
        for (i, batch) in route.batches.iter().enumerate() {
            for path in &batch.nodes {
                let job = route
                    .jobs
                    .iter()
                    .find(|j| &j.id == path)
                    .ok_or(WRITE_ERROR)?;
                let kind = match &job.task {
                    Task::Agent(spec) => format!("{} · {}", spec.provider.name(), spec.role.name()),
                    Task::Local(Action::Check) => "代码检查".into(),
                    Task::Local(Action::Build) => "构建".into(),
                    Task::Local(Action::Test) => "单元测试".into(),
                    Task::Local(Action::Approval(_)) => "人工审批".into(),
                };
                plan.push(Record {
                    path: path.clone(),
                    batch: i + 1,
                    kind,
                    ..Default::default()
                });
            }
        }
        plan.push(Record {
            path: "Execute".into(),
            batch: route.batches.len() + 1,
            kind: "根验证".into(),
            ..Default::default()
        });
        let tx = store.db.unchecked_transaction().map_err(|_| WRITE_ERROR)?;
        let mut pending = BTreeMap::new();
        for item in plan.into_iter().rev() {
            let body = serde_json::to_string(&item).map_err(|_| WRITE_ERROR)?;
            tx.execute(
                "INSERT INTO node_logs(run,attempt,path,body) VALUES(?,?,?,?)",
                params![run, attempt, item.path, body],
            )
            .map_err(|_| WRITE_ERROR)?;
            pending.insert(item.path.clone(), item);
        }
        tx.commit().map_err(|_| WRITE_ERROR)?;
        Ok(Self {
            store,
            attempt,
            pending,
        })
    }

    /// 限定到本轮尚未结算的节点，不提供任意路径的写入接口。
    ///
    /// # Errors
    /// 不在计划中或重复结算时拒绝。
    pub(crate) fn entry(&mut self, path: &str) -> Result<&mut Record, String> {
        self.pending.get_mut(path).ok_or_else(|| WRITE_ERROR.into())
    }

    /// 提交单个节点结果。终态之前进程退出时，数据库仍为未知状态。
    ///
    /// # Errors
    /// 路径不存在、重复结算或写盘失败都阻断后继。
    pub(crate) fn finish(&mut self, path: &str, state: NodeState) -> Result<(), String> {
        let mut record = self.pending.remove(path).ok_or(WRITE_ERROR)?;
        record.state = Some(state);
        if state != NodeState::Failed {
            record.issue = None;
        }
        let body = serde_json::to_string(&record).map_err(|_| WRITE_ERROR)?;
        let count=self.store.db.execute("UPDATE node_logs SET body=? WHERE attempt=? AND path=? AND json_extract(body,'$.state') IS NULL",params![body,self.attempt,path]).map_err(|_|WRITE_ERROR)?;
        if count != 1 {
            return Err(WRITE_ERROR.into());
        }
        Ok(())
    }
}

/// 日志查询仅接受项目内编号、文本片段及状态，不接受路径或动态 SQL。
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    /// 仅查看指定运行，空值表示整个项目。
    pub run: Option<i64>,
    /// 开始事件号，可用于比对重复执行。
    pub attempt: Option<i64>,
    /// 节点调用路径的字面子串，忽略 ASCII 大小写。
    pub path: String,
    /// 限定终态，空串为全部，Unknown 为中断时缺失终态。
    pub state: String,
    /// 上页最小行号，排他。
    pub before: Option<i64>,
}

/// 一条可直接定位到工作流的只读记录。
#[derive(Serialize)]
pub struct Row {
    /// 项目运行号。
    pub run: i64,
    /// 本次开始事件号。
    pub attempt: i64,
    /// 尝试开始的 Unix 毫秒数。
    pub at: i64,
    /// 调度结果。
    pub record: Record,
}

/// 一次有界查询的结果。只有实际存在更多记录时才返回下一页。
#[derive(Serialize)]
pub struct Page {
    /// 同次尝试按计划顺序排列。
    pub items: Vec<Row>,
    /// 供下次原条件查询的游标。
    pub before: Option<i64>,
}

impl ProjectStore {
    /// 在当前项目锁内按编号读取日志，采用稳定游标，新增尝试不扰动翻页。
    ///
    /// # Errors
    /// 筛选超限、记录损坏或数据库不可用时拒绝展示不完整结果。
    pub fn node_logs(&self, filter: Filter) -> Result<Page, StoreError> {
        if filter.path.len() > 256 || filter.state.len() > 32 {
            return Err(StoreError::Unsupported);
        }
        let mut query = self.db.prepare(
            "SELECT l.id,l.run,l.attempt,w.at_ms,l.body,l.path FROM node_logs l
            JOIN workflow w ON w.seq=l.attempt WHERE l.id<?1 AND (?2 IS NULL OR l.run=?2)
            AND (?3 IS NULL OR l.attempt=?3) AND instr(lower(l.path),lower(?4))>0
            AND (?5='' OR coalesce(json_extract(l.body,'$.state'),'Unknown')=?5)
            ORDER BY l.id DESC LIMIT 31",
        )?;
        let mut rows = query.query(params![
            filter.before.unwrap_or(i64::MAX),
            filter.run,
            filter.attempt,
            filter.path,
            filter.state
        ])?;
        let mut items = Vec::new();
        let mut cursor = None;
        while let Some(row) = rows.next()? {
            if items.len() == 30 {
                return Ok(Page {
                    items,
                    before: cursor,
                });
            }
            let record: Record = serde_json::from_str(&row.get::<_, String>(4)?)
                .map_err(|_| StoreError::Unsupported)?;
            if record.path != row.get::<_, String>(5)? {
                return Err(StoreError::Unsupported);
            }
            cursor = Some(row.get(0)?);
            items.push(Row {
                run: row.get(1)?,
                attempt: row.get(2)?,
                at: row.get(3)?,
                record,
            });
        }
        Ok(Page {
            items,
            before: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::Request;
    use specpilot_core::{
        flow::Control,
        recipe::{Library, Recipe},
        Strategy,
    };

    /// 模拟 v10 升级与宿主崩溃，验证旧库备份、未知终态及分页隔离。
    #[test]
    fn migration_and_unsettled_nodes() {
        let dir = tempfile::tempdir().unwrap();
        let open = || ProjectStore::open(dir.path(), dir.path()).unwrap();
        let mut db = open();
        let mut flow = db
            .workflow(
                Some(Request {
                    command: "new".into(),
                    expected: 0,
                    control: Control::Create(Strategy::Automatic),
                }),
                None,
            )
            .unwrap()
            .current
            .unwrap();
        db.db
            .execute_batch("DROP TABLE bookmarks; DROP TABLE project_identity; ALTER TABLE workflow DROP COLUMN audit; DROP TABLE blueprints; DROP TABLE layouts; DROP TABLE profiles; DROP TABLE node_logs; ALTER TABLE sessions DROP COLUMN pinned; ALTER TABLE sessions DROP COLUMN archived; ALTER TABLE sessions DROP COLUMN revision; PRAGMA user_version=10;")
            .unwrap();
        drop(db);
        let mut db = open();
        let location = std::path::Path::new(db.db.path().unwrap())
            .parent()
            .unwrap();
        assert!(std::fs::read_dir(location)
            .unwrap()
            .flatten()
            .any(|file| file
                .file_name()
                .to_string_lossy()
                .starts_with("before-v11-")));
        let route = Recipe::default().expand(&Library::new(), |_| true).unwrap();
        for index in 1..=31 {
            let attempt = index * 2;
            flow.pending = "Rust CLI".into();
            db.record(
                &format!("start-{index}"),
                attempt - 1,
                "internal",
                &flow,
                "开始",
                db.audit
                    .local(&flow, specpilot_core::audit::Action::Dispatch),
            )
            .unwrap();
            let mut journal = Journal::begin(&db, 1, attempt, &route).unwrap();
            if index == 31 {
                break;
            }
            journal.finish("Execute", NodeState::Succeeded).unwrap();
            assert!(journal.finish("Execute", NodeState::Failed).is_err());
            flow.pending.clear();
            db.record(
                &format!("end-{index}"),
                attempt,
                "internal",
                &flow,
                "完成",
                crate::audit::Event {
                    actor: specpilot_core::audit::Actor::Runtime,
                    stage: flow.stage,
                    action: specpilot_core::audit::Action::Settlement,
                    archive: None,
                },
            )
            .unwrap();
        }
        drop(db);
        let db = open();
        let page = db.node_logs(Filter::default()).unwrap();
        assert_eq!(page.items.len(), 30);
        assert_eq!(page.items[0].record.state, None);
        let tail = db
            .node_logs(Filter {
                before: page.before,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(tail.items.len(), 1);
        assert_eq!(tail.items[0].attempt, 2);
        assert!(tail.before.is_none());
        assert!(db
            .node_logs(Filter {
                run: Some(2),
                ..Default::default()
            })
            .unwrap()
            .items
            .is_empty());
        let unknown = db
            .node_logs(Filter {
                state: "Unknown".into(),
                path: "exec".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(unknown.items.len(), 1);
        assert_eq!(unknown.items[0].attempt, 62);
    }
}
