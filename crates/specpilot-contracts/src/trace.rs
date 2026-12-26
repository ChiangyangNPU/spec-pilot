//! 从契约关系生成只读矩阵。使用同一编号和表格解析器，禁止根据报告文字推断通过。
use crate::{
    rows,
    rules::{ids, requirement, task_id},
    Documents, Row,
};
use serde::Serialize;
use specpilot_core::limits::TRACE_LIMIT;
use std::collections::{BTreeMap, BTreeSet};

/// 一行对应一项源需求，缺口与独立的 G1～G6 诊断同时保留。
#[derive(Serialize, Default, Debug)]
pub struct TraceRow {
    /// FR 或 NFR 标识。
    pub requirement: String,
    /// 需求短名称。
    pub title: String,
    /// 需求原文中的行号，从一开始。
    pub line: usize,
    /// 声明的验收条件。
    pub criteria: Vec<String>,
    /// 由设计覆盖表声明的模块。
    pub modules: Vec<String>,
    /// 上述模块定义的接口。
    pub interfaces: Vec<String>,
    /// 包含编码任务和后续验证任务。
    pub tasks: Vec<String>,
    /// 人工声明的任务、文件及行号。
    pub code: Vec<String>,
    /// 用例编号对应的实测结论，空值表示缺少有效观测。
    pub cases: BTreeMap<String, Option<bool>>,
    /// 该需求直接缺失或矛盾的关系。
    pub gaps: Vec<String>,
}

/// 读取一列中属于指定类别的显式编号，自动消除重复。
fn names(text: &str, prefix: &str) -> Vec<String> {
    ids(text)
        .into_iter()
        .filter(|s| s.starts_with(prefix))
        .map(str::to_owned)
        .collect()
}

/// 从已核对的源文件收集显式任务位置。仅记录完整独占行，普通正文不作为引用。
///
/// 标注数量随源码规模增长，只受工程自身的文件上限约束，不另设计数上限。
fn markers(files: &[(&str, &str)]) -> BTreeMap<String, Vec<String>> {
    let mut locations: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for &(path, body) in files {
        // 仅认包根后的首个 src 或 tests，避免把集成测试里的嵌套 src 当实现。
        if path
            .split('/')
            .find(|part| matches!(*part, "src" | "tests"))
            != Some("src")
            || !path.ends_with(".rs")
        {
            continue;
        }
        for (number, line) in body.lines().enumerate() {
            if let Some(key) = line
                .trim()
                .strip_prefix("// specpilot: ")
                .filter(|s| task_id(s))
            {
                locations
                    .entry(key.to_string())
                    .or_default()
                    .push(format!("{key} · {path}:{}", number + 1));
            }
        }
    }
    locations
}

/// 取指定章节内每个编号的首行，与逐行查找的结果一致。
fn first<'a>(rows: &'a [Row], section: &str) -> BTreeMap<&'a str, &'a Row> {
    let mut map = BTreeMap::new();
    for row in rows.iter().filter(|r| r.section.contains(section)) {
        map.entry(row.get(0)).or_insert(row);
    }
    map
}

impl Documents {
    /// 使用与追踪矩阵相同的源码位置规则，空任务或异常标注不予通过。
    pub fn trace_complete(&self, files: &[(&str, &str)]) -> bool {
        let tasks = self.coding_tasks();
        !tasks.is_empty() && {
            let locations = markers(files);
            tasks.iter().all(|k| locations.contains_key(k))
        }
    }
    /// 按源需求定义顺序建立关系。调用者只可传入同一版本的用例观测。
    ///
    /// # Errors
    /// 展开后的返回体超过 [`TRACE_LIMIT`] 时拒绝，绝不以部分结果估算覆盖。
    pub fn trace(
        &self,
        files: &[(&str, &str)],
        results: &BTreeMap<String, bool>,
    ) -> Result<Vec<TraceRow>, String> {
        let req = rows(&self.0[1]);
        let design = rows(&self.0[2]);
        let work = rows(&self.0[3]);
        let plan = rows(&self.0[4]);
        let locations = markers(files);
        let defined: BTreeSet<_> = design
            .iter()
            .map(|r| r.get(0))
            .filter(|s| s.starts_with("M-") && ids(s).contains(s))
            .collect();
        let coverage = first(&design, "需求覆盖");
        let matrix = first(&plan, "覆盖矩阵");
        // 各类关系按被引用的编号建索引，每条需求只展开与自己相关的行，开销与输出成正比。
        let mut interfaces: BTreeMap<&str, Vec<(usize, &str)>> = BTreeMap::new();
        for (position, row) in design.iter().enumerate() {
            if row.get(0).starts_with("IF-") {
                interfaces
                    .entry(row.get(1))
                    .or_default()
                    .push((position, row.get(0)));
            }
        }
        let targets: Vec<BTreeSet<&str>> = work.iter().map(|r| ids(r.get(3))).collect();
        let mut tasks: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (position, row) in work.iter().enumerate() {
            if task_id(row.get(0)) {
                for target in &targets[position] {
                    tasks.entry(target).or_default().push(position);
                }
            }
        }
        let mut sources: Vec<(&str, BTreeSet<&str>)> = Vec::new();
        let mut cases: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for row in &plan {
            let key = row.get(0);
            if key.starts_with("TC-") && ids(key).contains(key) {
                for reference in ids(row.get(1)) {
                    cases.entry(reference).or_default().push(sources.len());
                }
                sources.push((key, ids(row.get(1))));
            }
        }
        let mut seen = BTreeSet::new();
        let mut output = Vec::new();
        let mut budget = TRACE_LIMIT;
        for row in req.iter().filter(|r| requirement(r.get(0))) {
            let id = row.get(0);
            let mut item = TraceRow {
                requirement: id.into(),
                line: row.line,
                title: row.get(1).into(),
                criteria: names(row.cells.last().map(String::as_str).unwrap_or(""), "AC-"),
                ..Default::default()
            };
            if !seen.insert(id) {
                item.gaps.push("需求编号重复".into())
            }
            if item.criteria.is_empty() {
                item.gaps.push("缺少验收条件".into())
            }
            if let Some(link) = coverage.get(id) {
                item.modules = names(link.cells.last().map(String::as_str).unwrap_or(""), "M-");
            }
            if item.modules.is_empty() {
                item.gaps.push("缺少设计模块".into())
            }
            let modules: BTreeSet<_> = item.modules.iter().map(String::as_str).collect();
            // 关联按各自文档的原始顺序列出，接口取设计表顺序，任务取任务表顺序。
            let mut found: Vec<_> = modules
                .iter()
                .filter_map(|module| interfaces.get(*module))
                .flatten()
                .copied()
                .collect();
            found.sort_unstable();
            item.interfaces = found.into_iter().map(|(_, id)| id.to_owned()).collect();
            let mut related: BTreeSet<usize> = BTreeSet::new();
            for module in &modules {
                if let Some(list) = tasks.get(*module) {
                    related.extend(list.iter().copied());
                }
            }
            let mut covered = BTreeSet::new();
            for position in related {
                let task = &work[position];
                let key = task.get(0);
                item.tasks.push(key.into());
                if !task.get(1).starts_with("验证") {
                    covered.extend(targets[position].intersection(&modules).copied());
                    if let Some(lines) = locations.get(key) {
                        item.code.extend(lines.iter().cloned());
                    } else {
                        item.gaps.push(format!("{key} 缺少源码标注"))
                    }
                }
            }
            for module in &modules {
                if !defined.contains(module) {
                    item.gaps.push(format!("{module} 未定义"))
                } else if !covered.contains(module) {
                    item.gaps.push(format!("{module} 缺少编码任务"))
                }
            }
            let mut tested = BTreeSet::new();
            if let Some(list) = cases.get(id) {
                for position in list {
                    let (key, references) = &sources[*position];
                    tested.extend(references.iter().copied());
                    item.cases.insert((*key).into(), results.get(*key).copied());
                }
            }
            if item.cases.is_empty() {
                item.gaps.push("缺少关联用例".into())
            }
            for criterion in &item.criteria {
                if !tested.contains(criterion.as_str()) {
                    item.gaps.push(format!("{criterion} 未覆盖"))
                }
            }
            if matrix.get(id).is_none_or(|r| {
                !ids(r.get(1))
                    .into_iter()
                    .eq(item.cases.keys().map(String::as_str))
            }) {
                item.gaps.push("覆盖矩阵与用例来源不一致".into())
            }
            // 按展开后的总量计费，避免同一模块关联大量需求造成返回体膨胀。
            let bytes = item
                .modules
                .iter()
                .chain(&item.interfaces)
                .chain(&item.criteria)
                .chain(&item.tasks)
                .chain(&item.code)
                .chain(&item.gaps)
                .chain(item.cases.keys())
                .map(|s| s.len() + 16)
                .sum::<usize>()
                + item.requirement.len()
                + item.title.len()
                + 128;
            budget = budget
                .checked_sub(bytes)
                .ok_or("矩阵关联过多，请缩小项目范围。")?;
            output.push(item);
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 多对多引用从真实定义提取。围栏、错误矩阵和报告中的 PASS 都不能替代结果。
    #[test]
    fn coverage_and_provenance() {
        let mut docs = Documents::default();
        docs.0[1] =
            "| FR-1 | 编辑 | 文本 | AC-1 可保存 |\n| NFR-2 | 延迟 | 有限 | AC-2 计时 |".into();
        docs.0[2] =
            "| M-1 | 编辑器 |\n| IF-1 | M-1 |\n## 需求覆盖\n| FR-1 | M-1 |\n| NFR-2 | M-2 |".into();
        docs.0[3] = "| T1 | 编码 | 写入 | M-1 |\n| T2 | 验证 | 复测 | M-1 |".into();
        docs.0[4]="| TC-1 | FR-1、AC-1、IF-1、NFR-2 |\n```\n| TC-9 | FR-1 |\n```\n## 需求覆盖矩阵\n| FR-1 | TC-1 |".into();
        docs.0[6] = "| TC-1 | FR-1 | PASS |".into();
        let files = [
            ("src/save.rs", "// specpilot: T1\nfn save() {}"),
            ("tests/view.rs", "// specpilot: T1"),
        ];
        let trace = docs.trace(&files, &BTreeMap::new()).unwrap();
        assert_eq!(trace.len(), 2);
        assert!(trace[0].gaps.is_empty());
        assert_eq!(trace[0].tasks, ["T1", "T2"]);
        assert_eq!(trace[0].interfaces, ["IF-1"]);
        assert_eq!(trace[0].code, ["T1 · src/save.rs:1"]);
        assert_eq!(trace[0].cases["TC-1"], None);
        assert!(trace[1].gaps.iter().any(|s| s.contains("未定义")));
        assert!(trace[1].gaps.iter().any(|s| s.contains("AC-2")));
        assert_eq!(
            docs.trace(&files, &BTreeMap::from([("TC-1".into(), false)]))
                .unwrap()[1]
                .cases["TC-1"],
            Some(false)
        );
        // 表格行数不再设限：五百一十三行任务表照常生成矩阵，与模块无关的任务不产生关联。
        docs.0[3] = "| T1 | 编码 |\n".repeat(513);
        let trace = docs.trace(&files, &BTreeMap::new()).unwrap();
        assert_eq!(trace.len(), 2);
        assert!(trace[0].tasks.is_empty());
        assert!(trace[0].gaps.iter().any(|s| s.contains("缺少编码任务")));
    }
    /// 八千条需求、任务、用例和源码标注照常建立一一对应的关系：旧的 512 行、1024 个
    /// 标注和 200 万字节预算都会在这里拒绝。
    #[test]
    fn large_matrix_is_built() {
        const COUNT: usize = 8000;
        let mut docs = Documents::default();
        for i in 1..=COUNT {
            docs.0[1] += &format!("| FR-{i} | 名称 | 说明 | AC-{i} 可测 |\n");
            docs.0[2] += &format!("| M-{i} | 模块 |\n| IF-{i} | M-{i} |\n");
            if i == 1 {
                docs.0[2] += "## 需求覆盖\n";
            }
            docs.0[2] += &format!("| FR-{i} | M-{i} |\n");
            docs.0[3] += &format!("| T{i} | 编码 | 说明 | M-{i} |\n");
            docs.0[4] += &format!("| TC-{i} | FR-{i}、AC-{i} |\n");
            if i == 1 {
                docs.0[4] += "## 需求覆盖矩阵\n";
            }
            docs.0[4] += &format!("| FR-{i} | TC-{i} |\n");
        }
        let source = (1..=COUNT)
            .map(|i| format!("// specpilot: T{i}\n"))
            .collect::<String>();
        let files = [("src/lib.rs", source.as_str())];
        assert!(docs.trace_complete(&files));
        let trace = docs.trace(&files, &BTreeMap::new()).unwrap();
        assert_eq!(trace.len(), COUNT);
        assert!(
            trace.iter().all(|item| item.gaps.is_empty()),
            "{:?}",
            trace[7]
        );
        assert_eq!(
            trace[COUNT - 1].code,
            [format!("T{COUNT} · src/lib.rs:{COUNT}")]
        );
        assert_eq!(trace[COUNT - 1].interfaces, [format!("IF-{COUNT}")]);
    }
    /// 同一模块挂上两万个任务时，每条需求都会带出全部任务和源码位置；返回体超过预算
    /// 直接报告，不拿部分行冒充完整覆盖。
    #[test]
    fn expansion_is_bounded() {
        const TASKS: usize = 20_000;
        let mut docs = Documents::default();
        docs.0[1] = (1..=4)
            .map(|i| format!("| FR-{i} | 名称 | 说明 | AC-{i} 可测 |\n"))
            .collect();
        docs.0[2] = "| M-1 | 模块 |\n## 需求覆盖\n".to_owned();
        docs.0[2] += &(1..=4)
            .map(|i| format!("| FR-{i} | M-1 |\n"))
            .collect::<String>();
        docs.0[3] = (1..=TASKS)
            .map(|i| format!("| T{i} | 编码 | 说明 | M-1 |\n"))
            .collect();
        let source = (1..=TASKS)
            .map(|i| format!("// specpilot: T{i}\n"))
            .collect::<String>();
        let files = [("src/lib.rs", source.as_str())];
        let error = docs.trace(&files, &BTreeMap::new()).unwrap_err();
        assert!(error.contains("矩阵关联过多"), "{error}");
        // 少一条需求时返回体落在预算之内，全部任务照常带出。
        docs.0[1] = "| FR-1 | 名称 | 说明 | AC-1 可测 |\n".into();
        docs.0[2] = "| M-1 | 模块 |\n## 需求覆盖\n| FR-1 | M-1 |\n".into();
        let trace = docs.trace(&files, &BTreeMap::new()).unwrap();
        assert_eq!(trace[0].tasks.len(), TASKS);
        assert_eq!(trace[0].code.len(), TASKS);
    }
}
