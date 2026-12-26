//! 从源条目反查所有引用。展示进度和报告正文无法替代宿主证据。
use super::{rows, Documents, Evidence, Report, Row};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

/// 稳定条目标识，避免从更长英文单词中截取局部编号。
static IDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u:\b)(?:N?FR-|AC-|M-|IF-|TC-)[A-Za-z0-9]+(?:-[A-Za-z0-9]+)*(?-u:\b)")
        .expect("固定编号表达式")
});
/// 任务依赖只解析独立任务标识。
static TASK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^T[1-9][0-9]*$").expect("固定任务表达式"));
/// 一条源编号只对应一个定义位置。
type Index<'a> = BTreeMap<&'a str, &'a Row>;

/// 九列任务表的首列必须为 T 加正整数。
pub(super) fn task_id(text: &str) -> bool {
    TASK.is_match(text)
}
/// 仅取显式编号，排序去重方便覆盖集合比对。
pub(super) fn ids(text: &str) -> BTreeSet<&str> {
    IDS.find_iter(text).map(|m| m.as_str()).collect()
}
/// 判断需求编号，拒绝空后缀和嵌入正文的编号。
pub(super) fn requirement(id: &str) -> bool {
    (id.starts_with("FR-") || id.starts_with("NFR-")) && ids(id).contains(id)
}
/// 提取定义并检查重复与必填内容。相同 ID 不得以末行覆盖前行。
fn index<'a>(
    rows: &'a [Row],
    include: impl Fn(&Row) -> bool,
    gate: u8,
    file: usize,
    report: &mut Report,
) -> Index<'a> {
    let mut map = Index::new();
    for row in rows.iter().filter(|r| include(r)) {
        if map.insert(row.get(0), row).is_some() {
            report.issue(gate, file, row.line, "duplicate", "编号重复")
        }
        if row.cells.len() < 2 || row.cells.iter().any(|s| s.is_empty()) {
            report.issue(gate, file, row.line, "blank", "条目缺少必填内容")
        }
    }
    if map.is_empty() {
        report.issue(gate, file, 0, "empty", "缺少有效定义表")
    }
    map
}

/// 识别任务依赖的显式列表和 T1~Tn 区间，非法输入不降级成无依赖。
///
/// 依赖数量只受任务表自身规模约束。旧值限制表达式 1024 字节、128 项、区间不超过 128：
/// 任务较多时，最后一个集成或验证任务无法声明依赖全部前序任务，被判成依赖无效。
fn dependencies(text: &str, count: usize) -> Option<BTreeSet<String>> {
    let mut result = BTreeSet::new();
    if text == "无" {
        return Some(result);
    }
    for item in text.split(['、', ',', '，', '/']).map(str::trim) {
        if let Some((a, b)) = item.split_once('~') {
            let start = a.strip_prefix('T')?.parse::<usize>().ok()?;
            let end = b.strip_prefix('T')?.parse::<usize>().ok()?;
            // 区间必须落在当前任务表之内。
            if end < start || end - start >= count {
                return None;
            }
            for n in start..=end {
                result.insert(format!("T{n}"));
            }
        } else if task_id(item) {
            result.insert(item.to_owned());
        } else {
            return None;
        }
    }
    Some(result)
}

/// 按拓扑顺序消去依赖，拒绝未知目标、跨阶段倒置与环。
fn tasks(table: &Index<'_>, modules: &Index<'_>, e: &Evidence, r: &mut Report) {
    let mut edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut degrees = BTreeMap::new();
    let mut covered = BTreeSet::new();
    for (&id, row) in table {
        let deps = dependencies(row.get(7), table.len());
        let verify = row.get(1).starts_with("验证");
        let targets = ids(row.get(3));
        if row.cells.len() != 9
            || targets.is_empty()
            || targets.iter().any(|m| !modules.contains_key(m))
        {
            r.issue(3, 3, row.line, "task", "任务列或引用模块无效")
        }
        if !verify {
            covered.extend(targets);
            if !e.completed.contains(id) {
                r.issue(4, 3, row.line, "pending", "缺少编码任务完成记录")
            }
        }
        let Some(deps) = deps else {
            r.issue(3, 3, row.line, "dependency", "依赖表达式无效");
            continue;
        };
        degrees.insert(id, deps.len());
        for dep in &deps {
            if let Some((&name, parent)) = table.get_key_value(dep.as_str()) {
                if !verify && parent.get(1).starts_with("验证") {
                    r.issue(3, 3, row.line, "phase", "编码不能等待后置验证")
                }
                edges.entry(name).or_default().push(id);
            } else {
                r.issue(3, 3, row.line, "unknown", "依赖任务不存在")
            }
        }
    }
    let mut ready: Vec<_> = degrees
        .iter()
        .filter_map(|(&id, &n)| (n == 0).then_some(id))
        .collect();
    while let Some(id) = ready.pop() {
        for child in edges.get(id).into_iter().flatten() {
            if let Some(n) = degrees.get_mut(child) {
                *n -= 1;
                if *n == 0 {
                    ready.push(child)
                }
            }
        }
    }
    for (id, n) in degrees {
        if n > 0 {
            r.issue(3, 3, table[id].line, "cycle", "依赖成环或上游无法解析")
        }
    }
    for (id, row) in modules {
        if !covered.contains(id) {
            r.issue(3, 2, row.line, "module", "模块缺少编码任务")
        }
    }
}

/// 对照源需求、设计、用例与矩阵，删除矩阵行不能缩小检查范围。
pub(super) fn validate(d: &Documents, e: &Evidence, r: &mut Report) {
    let [_, srs, design, work, plan, _, test, _] = d.0.each_ref().map(|s| rows(s));
    let req = index(&srs, |row| requirement(row.get(0)), 1, 1, r);
    let criteria = acceptance(d, &srs, &req, r);
    if e.confirmation.trim().is_empty() {
        r.issue(1, 1, 0, "approval", "缺少当前需求确认与环境核验记录")
    }
    let modules = index(
        &design,
        |row| row.get(0).starts_with("M-") && ids(row.get(0)).contains(row.get(0)),
        2,
        2,
        r,
    );
    let interfaces = index(
        &design,
        |row| row.get(0).starts_with("IF-") && ids(row.get(0)).contains(row.get(0)),
        2,
        2,
        r,
    );
    for row in interfaces.values() {
        if !modules.contains_key(row.get(1)) {
            r.issue(2, 2, row.line, "interface", "接口所属模块不存在")
        }
    }
    let links = index(
        &design,
        |row| row.section.contains("需求覆盖") && requirement(row.get(0)),
        2,
        2,
        r,
    );
    let matrix = index(
        &plan,
        |row| row.section.contains("覆盖矩阵") && requirement(row.get(0)),
        3,
        4,
        r,
    );
    let cases = index(
        &plan,
        |row| row.get(0).starts_with("TC-") && ids(row.get(0)).contains(row.get(0)),
        3,
        4,
        r,
    );
    coverage(
        &req,
        &criteria,
        &modules,
        &interfaces,
        (&links, &matrix),
        &cases,
        r,
    );
    if e.review.trim().is_empty() {
        r.issue(2, 2, 0, "review", "缺少本次独立设计评审记录")
    }
    let task = index(&work, |row| task_id(row.get(0)), 3, 3, r);
    tasks(&task, &modules, e, r);
    if e.frozen.trim().is_empty() {
        r.issue(3, 4, 0, "freeze", "任务与用例尚未冻结")
    }
    if e.code.trim().is_empty()
        || e.required.is_empty()
        || e.required
            .iter()
            .any(|id| id.trim().is_empty() || e.commands.get(id) != Some(&0))
    {
        r.issue(4, 5, 0, "checks", "缺少代码评审、快照或必需检查成功记录")
    }
    results(d, &test, &cases, e, r);
    if e.revision != r.revision {
        r.issue(1, 1, 0, "revision", "未绑定当前文档修订的证据")
    }
    if e.reconciliation.trim().is_empty() {
        r.issue(6, 0, 0, "reconcile", "缺少约束、工时、NFR 与候选一致性复核")
    }
}

/// G1 单独建立标准到源需求的映射，不能把同一个 AC 分配给多个来源。
fn acceptance<'a>(
    d: &Documents,
    srs: &[Row],
    req: &Index<'a>,
    r: &mut Report,
) -> BTreeMap<&'a str, &'a str> {
    for prefix in ["FR-", "NFR-"] {
        if !req.keys().any(|id| id.starts_with(prefix)) {
            r.issue(1, 1, 0, "requirements", "功能或非功能需求表为空")
        }
    }
    for title in ["功能需求", "非功能需求", "待确认问题"] {
        if !d.0[1].lines().any(|s| {
            s.starts_with('#')
                && s.ends_with(title)
                && (title != "功能需求" || !s.ends_with("非功能需求"))
        }) {
            r.issue(1, 1, 0, "section", "缺少需求或待确认章节")
        }
    }
    for row in srs {
        if row.section.contains("待确认问题")
            && row.get(0).parse::<u32>().is_ok()
            && !row.get(3).starts_with("已确认")
        {
            r.issue(1, 1, row.line, "open", "待确认问题未解决")
        }
    }
    let mut criteria = BTreeMap::new();
    for (&id, row) in req {
        let last = row.cells.last().map(String::as_str).unwrap_or("");
        let ac: Vec<_> = IDS
            .find_iter(last)
            .map(|m| m.as_str())
            .filter(|s| s.starts_with("AC-"))
            .collect();
        if ac.is_empty()
            || row.cells.len() < 4
            || ac.iter().any(|key| criteria.insert(*key, id).is_some())
            || ac.contains(&last)
        {
            r.issue(
                1,
                1,
                row.line,
                "acceptance",
                "补充唯一 AC 编号和验证标准，旧格式须映射",
            )
        }
    }
    criteria
}

/// G2 和 G3 共用源集合，双向核对模块、验收标准、接口、用例和覆盖矩阵。
fn coverage(
    req: &Index<'_>,
    criteria: &BTreeMap<&str, &str>,
    modules: &Index<'_>,
    interfaces: &Index<'_>,
    (links, matrix): (&Index<'_>, &Index<'_>),
    cases: &Index<'_>,
    r: &mut Report,
) {
    let mut reverse: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut targets = BTreeSet::new();
    for (&id, row) in cases {
        let refs = ids(row.get(1));
        if row.cells.len() != 7
            || !refs.iter().any(|s| req.contains_key(s))
            || matches!(row.get(6), "无" | "——" | "-")
        {
            r.issue(3, 4, row.line, "case", "检查来源、预期和失效检测点")
        }
        for source in &refs {
            if req.contains_key(source) {
                reverse.entry(*source).or_default().insert(id);
                if req[source].cells.iter().any(|s| s == "性能") && !row.get(2).contains("负载")
                {
                    r.issue(3, 4, row.line, "load", "性能用例缺少负载构造")
                }
            } else if !interfaces.contains_key(source)
                && !criteria
                    .get(source)
                    .is_some_and(|parent| refs.contains(parent))
            {
                r.issue(3, 4, row.line, "source", "用例引用悬空或验收标准与需求不符")
            }
        }
        targets.extend(refs);
    }
    for (&id, row) in req {
        if let Some(link) = links.get(id) {
            let dest = ids(link.cells.last().map(String::as_str).unwrap_or(""));
            if dest.is_empty() || dest.iter().any(|m| !modules.contains_key(m)) {
                r.issue(2, 2, link.line, "target", "需求覆盖须指向真实模块")
            }
        } else {
            r.issue(2, 1, row.line, "design", "需求缺少设计覆盖行")
        }
        if !matrix
            .get(id)
            .is_some_and(|m| reverse.get(id) == Some(&ids(m.get(1))))
        {
            r.issue(3, 1, row.line, "matrix", "需求缺少覆盖行或与用例来源不符")
        }
    }
    for (&id, row) in links {
        if !req.contains_key(id) {
            r.issue(2, 2, row.line, "extra", "设计引用未知需求")
        }
    }
    for (&id, row) in matrix {
        if !req.contains_key(id) {
            r.issue(3, 4, row.line, "extra", "矩阵引用未知需求")
        }
    }
    for (id, parent) in criteria {
        if !targets.contains(id) {
            r.issue(3, 1, req[parent].line, "criterion", "验收标准没有用例")
        }
    }
    for (id, row) in interfaces {
        if !targets.contains(id) {
            r.issue(3, 2, row.line, "api", "接口没有用例")
        }
    }
}

/// G5 先检查逐项证据再核对汇总结论，任意一个缺口都阻止收敛。
fn results(d: &Documents, test: &[Row], cases: &Index<'_>, e: &Evidence, r: &mut Report) {
    let actual = index(test, |row| row.get(0).starts_with("TC-"), 5, 6, r);
    for (&id, row) in cases {
        let reported = actual.get(id).is_some_and(|a| {
            a.cells.len() >= 4
                && ids(a.get(1))
                    .into_iter()
                    .filter(|v| requirement(v))
                    .eq(ids(row.get(1)).into_iter().filter(|v| requirement(v)))
                && matches!(a.get(2), "PASS" | "✅" | "通过")
        });
        if !reported
            || !e
                .results
                .get(id)
                .is_some_and(|v| v.passed && !v.execution.trim().is_empty())
        {
            r.issue(5, 4, row.line, "result", "缺少逐项通过的真实断言或报告不符")
        }
    }
    if actual.len() != cases.len() || e.results.len() != cases.len() || e.blocked {
        r.issue(5, 6, 0, "scope", "核查计划范围、未结缺陷和熔断")
    }
    let verdicts: Vec<_> = d.0[6]
        .lines()
        .filter_map(|s| s.trim().strip_prefix("- **结论**："))
        .collect();
    if !matches!(verdicts.as_slice(), ["全部通过，可交付"] | ["可交付"]) {
        r.issue(5, 6, 0, "verdict", "结论缺失、否定或矛盾")
    }
}

#[cfg(test)]
mod dependency_tests {
    use super::dependencies;
    /// 依赖数量只受任务表规模约束：五百项的区间与两百项的显式列表在旧的 128 项、1024 字节
    /// 上限下都会被判成依赖无效；越界的区间与非法项照旧拒绝。
    #[test]
    fn wide_dependencies_are_accepted() {
        let range = dependencies("T1~T500", 501).unwrap();
        assert_eq!(range.len(), 500);
        assert!(range.contains("T500"));
        let list = (1..=200)
            .map(|n| format!("T{n}"))
            .collect::<Vec<_>>()
            .join("、");
        assert_eq!(dependencies(&list, 500).unwrap().len(), 200);
        assert!(dependencies("T1~T500", 499).is_none());
        assert!(dependencies("T1、T2、错误", 500).is_none());
    }
}
