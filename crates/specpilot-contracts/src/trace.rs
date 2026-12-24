//! 从契约关系生成只读矩阵。使用同一编号和表格解析器，禁止根据报告文字推断通过。
use crate::{
    rows,
    rules::{ids, requirement, task_id},
    Documents, Row,
};
use serde::Serialize;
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

/// 限制关联展开前的工作量。超预算统一返回错误，不截断需求范围。
///
/// # Errors
/// 单表超过 512 行或表格单元过长时拒绝生成矩阵。
fn table(text: &str) -> Result<Vec<Row>, String> {
    let result = rows(text);
    if result.len() > 512
        || result
            .iter()
            .any(|r| r.cells.iter().map(String::len).sum::<usize>() > 8192)
    {
        return Err("矩阵仅支持每份文档 512 个表格行，每行最多 8192 字节。".into());
    }
    Ok(result)
}

/// 从已核对的源文件收集显式任务位置。仅记录完整独占行，普通正文不作为引用。
///
/// # Errors
/// 标注超量时告知用户收敛范围，避免复制过多路径。
fn markers(files: &[(&str, &str)]) -> Result<BTreeMap<String, Vec<String>>, String> {
    let mut locations: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut count = 0;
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
                count += 1;
                if count > 1024 || key.len() > 64 {
                    return Err("源码任务标注超过矩阵预算。".into());
                }
                locations
                    .entry(key.to_string())
                    .or_default()
                    .push(format!("{key} · {path}:{}", number + 1));
            }
        }
    }
    Ok(locations)
}

impl Documents {
    /// 使用与追踪矩阵相同的源码位置规则，空任务或异常标注不予通过。
    pub fn trace_complete(&self, files: &[(&str, &str)]) -> bool {
        let tasks = self.coding_tasks();
        !tasks.is_empty()
            && markers(files).is_ok_and(|map| tasks.iter().all(|k| map.contains_key(k)))
    }
    /// 按源需求定义顺序建立关系。调用者只可传入同一版本的用例观测。
    ///
    /// # Errors
    /// 规模超过显示预算时拒绝，绝不以部分结果估算覆盖。
    pub fn trace(
        &self,
        files: &[(&str, &str)],
        results: &BTreeMap<String, bool>,
    ) -> Result<Vec<TraceRow>, String> {
        let req = table(&self.0[1])?;
        let design = table(&self.0[2])?;
        let work = table(&self.0[3])?;
        let plan = table(&self.0[4])?;
        let locations = markers(files)?;
        let defined: BTreeSet<_> = design
            .iter()
            .map(|r| r.get(0))
            .filter(|s| s.starts_with("M-") && ids(s).contains(s))
            .collect();
        let tasks: Vec<_> = work
            .iter()
            .filter(|r| task_id(r.get(0)))
            .map(|r| (r, ids(r.get(3))))
            .collect();
        let cases: Vec<_> = plan
            .iter()
            .filter(|r| r.get(0).starts_with("TC-") && ids(r.get(0)).contains(r.get(0)))
            .map(|r| (r.get(0), ids(r.get(1))))
            .collect();
        let mut seen = BTreeSet::new();
        let mut output = Vec::new();
        let mut budget = 2_000_000usize;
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
            if let Some(link) = design
                .iter()
                .find(|r| r.section.contains("需求覆盖") && r.get(0) == id)
            {
                item.modules = names(link.cells.last().map(String::as_str).unwrap_or(""), "M-");
            }
            if item.modules.is_empty() {
                item.gaps.push("缺少设计模块".into())
            }
            let modules: BTreeSet<_> = item.modules.iter().map(String::as_str).collect();
            item.interfaces = design
                .iter()
                .filter(|r| r.get(0).starts_with("IF-") && modules.contains(r.get(1)))
                .map(|r| r.get(0).to_owned())
                .collect();
            let mut covered = BTreeSet::new();
            for (task, targets) in &tasks {
                if targets.is_disjoint(&modules) {
                    continue;
                }
                let key = task.get(0);
                item.tasks.push(key.into());
                if !task.get(1).starts_with("验证") {
                    covered.extend(targets.intersection(&modules).copied());
                    if let Some(lines) = locations.get(key) {
                        item.code.extend(lines.iter().cloned());
                    } else {
                        item.gaps.push(format!("{key} 缺少源码标注"))
                    }
                }
            }
            for module in &item.modules {
                if !defined.contains(module.as_str()) {
                    item.gaps.push(format!("{module} 未定义"))
                } else if !covered.contains(module.as_str()) {
                    item.gaps.push(format!("{module} 缺少编码任务"))
                }
            }
            let mut tested = BTreeSet::new();
            for (key, refs) in &cases {
                if refs.contains(id) {
                    tested.extend(refs.iter().copied());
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
            let mapping = plan
                .iter()
                .find(|r| r.section.contains("覆盖矩阵") && r.get(0) == id);
            if mapping.is_none_or(|r| {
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
        docs.0[3] = "| T1 | 编码 |\n".repeat(513);
        assert!(docs.trace(&files, &BTreeMap::new()).is_err());
    }
}
