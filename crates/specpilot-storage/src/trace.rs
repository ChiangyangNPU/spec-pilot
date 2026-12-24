//! 项目锁内按需构造矩阵，不缓存正文，不接受来自页面的任何通过标志。
use crate::{
    approval::verified,
    pipeline::{candidate, load},
    project::ProjectStore,
};
use serde::Serialize;
use specpilot_workspace::{TraceRow, FILES};

/// 页面可见的单一版本。用例结果来自当前命中的执行，历史取自指定交付。
#[derive(Serialize)]
pub struct Trace {
    /// 工作区模式可以尚未创建运行。
    pub run: Option<i64>,
    /// 历史验收事件号，空表示工作树。
    pub event: Option<i64>,
    /// 绑定全部模板文件。
    pub revision: String,
    /// 命中实际行为观测才返回审计编号。
    pub execution: Option<String>,
    /// 按文档顺序展示需求。
    pub rows: Vec<TraceRow>,
    /// 门禁问题清单，独立于矩阵标记。
    pub issues: Vec<String>,
}
/// 两次签收或签收与工作树之间的只读比较，不复用任何旧审批。
#[derive(Serialize)]
pub struct Impact {
    /// 已通过签收核对的较早事件。
    pub base: i64,
    /// 指定的目标事件，空值表示当前正式工作树。
    pub event: Option<i64>,
    /// 目标矩阵的组合摘要。
    pub revision: String,
    /// 原始字节不同的文档和源码路径，包含新增与移除。
    pub files: Vec<String>,
    /// 两侧关系与需求行内容的变化。
    pub changes: Vec<specpilot_workspace::Change>,
    /// 需求说明或无法分配到单行的内容有变化，需要额外人工复核。
    pub context: bool,
}

/// 并集包含已移除的路径。只按文件名和实际字节比较，不把旧报告当成当前测试证据。
fn changed_files(
    before: &specpilot_workspace::Source,
    after: &specpilot_workspace::Source,
) -> Vec<String> {
    use std::collections::{BTreeMap, BTreeSet};
    let old = before.entries().into_iter().collect::<BTreeMap<_, _>>();
    let new = after.entries().into_iter().collect::<BTreeMap<_, _>>();
    let paths = old
        .keys()
        .chain(new.keys())
        .copied()
        .collect::<BTreeSet<_>>();
    paths
        .into_iter()
        .filter(|name| old.get(name) != new.get(name))
        .map(str::to_owned)
        .collect()
}

impl ProjectStore {
    /// 限定同项目的较早签收事件。调用者必须回传所见目标版本，历史比较绝不读取工作树。
    ///
    /// # Errors
    /// 没有更早的交付、签收损坏、序号倒置、矩阵过期或输入变化时拒绝生成范围。
    pub fn impact(
        &self,
        root: &std::path::Path,
        base: Option<i64>,
        event: Option<i64>,
        revision: &str,
    ) -> Result<Impact, String> {
        let upper = event.unwrap_or(i64::MAX);
        let base = match base {
            Some(seq) if seq > 0 && seq < upper => seq,
            Some(_) => return Err("请选择更早的验收事件。".into()),
            None => self
                .db
                .query_row(
                    "SELECT max(event) FROM deliveries WHERE event<?",
                    [upper],
                    |r| r.get::<_, Option<i64>>(0),
                )
                .map_err(|_| "无法读取交付历史。")?
                .ok_or("尚无更早的签收版本可比较。")?,
        };
        let (_, old, original) = self
            .archived(base)
            .map_err(|_| "基线不是可核验的交付事件。")?;
        let (docs, source) = if let Some(seq) = event {
            let (_, docs, source) = self.archived(seq).map_err(|_| "无法核验目标签收版本。")?;
            (docs, source)
        } else {
            load(root)?
        };
        if candidate(&docs, &source) != revision {
            return Err("当前矩阵已过期，请刷新后比较。".into());
        }
        let (changes, extra) =
            docs.changes(&source.project_entries(), &old, &original.project_entries())?;
        let context = extra
            || (docs.0[1] != old.0[1] && changes.iter().all(|item| item.before == item.after));
        let mut files = Vec::new();
        for (index, name) in FILES.iter().enumerate() {
            if docs.0[index] != old.0[index] {
                files.push((*name).into());
            }
        }
        files.extend(changed_files(&original, &source));
        if event.is_none() && load(root)? != (docs, source) {
            return Err("生成期间文件已变化，请刷新矩阵。".into());
        }
        Ok(Impact {
            base,
            event,
            revision: revision.into(),
            files,
            changes,
            context,
        })
    }

    /// 读取指定交付或当前磁盘，核对输入摘要后聚合关系与证据。
    ///
    /// # Errors
    /// 历史不完整、文件漂移、来源错误和超出关联预算时拒绝返回部分结果。
    pub fn trace(&self, root: &std::path::Path, event: Option<i64>) -> Result<Trace, String> {
        let (flow, docs, source) = if let Some(seq) = event {
            let (flow, docs, source) = self.archived(seq).map_err(|_| "无法核验交付副本。")?;
            (Some(flow), docs, source)
        } else {
            let (docs, source) = load(root)?;
            let flow = self.head().map_err(|_| "无法读取研发事件。")?.1;
            (flow, docs, source)
        };
        let revision = candidate(&docs, &source);
        let mut facts = flow
            .as_ref()
            .map(|f| verified(f, &docs, &source))
            .unwrap_or_default();
        facts.revision = docs.revision();
        let mut results = std::collections::BTreeMap::new();
        let mut execution = None;
        if let Some(active) = &flow {
            if !facts.results.is_empty() {
                execution = Some(facts.reconciliation.clone());
                results.extend(
                    facts
                        .results
                        .iter()
                        .map(|(id, observation)| (id.clone(), observation.passed)),
                );
            } else if let Some(failed) = active
                .observations
                .as_ref()
                .filter(|set| set.revision == revision)
            {
                // 失败观测不能进入审批证据，仍需让用户定位失败用例和受影响的需求。
                results.clone_from(&failed.results);
                execution = Some(failed.execution.clone());
            }
        }
        let rows = docs.trace(&source.project_entries(), &results)?;
        let report = docs.evaluate(&facts);
        let issues = report
            .issues
            .iter()
            .map(|i| format!("G{} · {}:{} · {}", i.gate, FILES[i.file], i.line, i.hint))
            .collect();
        if event.is_none() && load(root)? != (docs, source) {
            return Err("生成期间项目文件已变化，请刷新。".into());
        }
        Ok(Trace {
            run: flow.map(|f| f.run),
            event,
            revision,
            execution,
            rows,
            issues,
        })
    }
}
