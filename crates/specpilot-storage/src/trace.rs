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
impl ProjectStore {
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
        let rows = docs.trace(&source.entries(), &results)?;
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
