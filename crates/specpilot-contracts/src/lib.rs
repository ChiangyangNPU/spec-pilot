//! 固定版 Markdown 契约。仅分析快照，绝不执行文档中的命令、链接和代码块。
#![deny(missing_docs)]
mod impact;
mod rules;
pub use impact::Change;
mod trace;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
pub use trace::TraceRow;

/// 编号固定，最后一项位于根目录。
pub const FILES: [&str; 8] = [
    "docs/00-constitution.md",
    "docs/01-srs.md",
    "docs/02-design.md",
    "docs/03-tasks.md",
    "docs/04-test-cases.md",
    "docs/05-dev-doc.md",
    "docs/06-test-report.md",
    "README.md",
];

/// 未读取到的文档用空串表示，缺项始终阻塞。
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Documents(pub [String; 8]);

/// 宿主从已核验运行中提供的逐项断言。被测程序的非零退出可为预期结果。
pub struct CaseResult {
    /// 执行证据引用，空白不算证据。
    pub execution: String,
    /// 来自实际断言的结论，不能直接取测试进程退出值。
    pub passed: bool,
}

/// 只接受 Rust 运行层按当前快照聚合的事实。没有反序列化或前端写入口。
#[derive(Default)]
pub struct Evidence {
    /// 证据绑定的文档版本。
    pub revision: String,
    /// 已解决所有环境前置与未决事项的需求确认记录。
    pub confirmation: String,
    /// 本轮独立设计评审通过的事件引用。
    pub review: String,
    /// 已冻结的设计、任务和用例快照引用。
    pub frozen: String,
    /// 已通过代码评审的代码版本。
    pub code: String,
    /// 本轮所需的全部检查编号。
    pub required: BTreeSet<String>,
    /// 对应代码快照的真实运行器退出码，缺项不得放行。
    pub commands: BTreeMap<String, i32>,
    /// 已完成编码任务编号，不含后置验证任务。
    pub completed: BTreeSet<String>,
    /// 冻结计划的逐项运行结果。
    pub results: BTreeMap<String, CaseResult>,
    /// 未关闭缺陷、未解决的阻塞或活动熔断均为真。
    pub blocked: bool,
    /// 实际工时、NFR 和无漂移复核的记录编号。
    pub reconciliation: String,
}

/// 稳定规则定位。只输出预定义原因与规范编号，不保存原文。
#[derive(Debug)]
pub struct Issue {
    /// G1 到 G6 的数字部分。
    pub gate: u8,
    /// 规则短名，供测试与界面分类。
    pub rule: &'static str,
    /// FILES 索引。
    pub file: usize,
    /// 从 1 开始，0 表示整份材料。
    pub line: usize,
    /// 固定的处理提示。
    pub hint: &'static str,
}

/// 一个固定版本的全部检查结果。
#[derive(Default, Debug)]
pub struct Report {
    /// 当前文档摘要，不含任务展示进度。
    pub revision: String,
    /// 按检查顺序保留所有阻塞原因。
    pub issues: Vec<Issue>,
}
impl Report {
    /// 上游未通过时后续关卡不能独立放行。
    pub fn passed(&self, gate: u8) -> bool {
        (1..=6).contains(&gate) && self.issues.iter().all(|i| i.gate > gate)
    }
    /// 生成有界历史文字，按关卡分别保留前六项，避免前一关耗尽预算。
    pub fn summary(&self) -> String {
        let mut lines = vec![format!(
            "文档修订 {} · {} 项待处理",
            &self.revision[..self.revision.len().min(12)],
            self.issues.len()
        )];
        for gate in 1..=6 {
            let issues: Vec<_> = self.issues.iter().filter(|i| i.gate == gate).collect();
            if issues.is_empty() {
                lines.push(format!(
                    "G{gate} · {}",
                    if self.passed(gate) {
                        "核对通过"
                    } else {
                        "等待上游"
                    }
                ));
            }
            for item in issues.iter().take(6) {
                let location = if item.line > 0 {
                    format!(" 第 {} 行", item.line)
                } else {
                    String::new()
                };
                lines.push(format!(
                    "G{gate}.{} · {}{} · {}",
                    item.rule, FILES[item.file], location, item.hint
                ));
            }
            if issues.len() > 6 {
                lines.push(format!("G{gate} 另有 {} 项", issues.len() - 6))
            }
        }
        lines.join("\n")
    }
    /// 追加阻塞原因，文件序号仅由规则内部提供。
    fn issue(
        &mut self,
        gate: u8,
        file: usize,
        line: usize,
        rule: &'static str,
        hint: &'static str,
    ) {
        self.issues.push(Issue {
            gate,
            file,
            line,
            rule,
            hint,
        })
    }
}

/// 保留来源行，避免把缺口仅显示成整个项目失败。
struct Row {
    /// 当前所属标题。
    section: String,
    /// 从 1 开始的行号。
    line: usize,
    /// 解码后的单元格。
    cells: Vec<String>,
}
impl Row {
    /// 缺列按空值校验，破损输入不触发越界。
    fn get(&self, index: usize) -> &str {
        self.cells.get(index).map(String::as_str).unwrap_or("")
    }
}

/// 解析模板规定的带边框表格，保留转义竖线并忽略 Markdown 围栏。
fn rows(source: &str) -> Vec<Row> {
    let mut section = String::new();
    let mut output = vec![];
    let mut fence = None;
    for (i, line) in source.lines().enumerate() {
        let text = line.trim();
        if let Some(marker) = fence {
            if text.starts_with(marker) {
                fence = None
            }
            continue;
        }
        if text.starts_with("```") || text.starts_with("~~~") {
            fence = Some(&text[..3]);
            continue;
        }
        if text.starts_with('#') {
            section = text.chars().take(100).collect();
            continue;
        }
        if text.len() < 3 || !text.starts_with('|') || !text.ends_with('|') {
            continue;
        }
        let mut cells = vec![];
        let mut cell = String::new();
        for ch in text[1..].chars() {
            if ch == '|' && cell.ends_with('\\') {
                cell.pop();
                cell.push('|')
            } else if ch == '|' {
                cells.push(cell.trim().to_owned());
                cell.clear()
            } else {
                cell.push(ch)
            }
        }
        if !cells.is_empty() {
            output.push(Row {
                section: section.clone(),
                line: i + 1,
                cells,
            })
        }
    }
    output
}

impl Documents {
    /// 列出正式需求表格首列的唯一编号，复用围栏及编号规则，重复定义不能成为评论目标。
    pub fn requirement_ids(text: &str) -> Vec<String> {
        let mut counts = BTreeMap::new();
        for row in rows(text) {
            let id = row.get(0);
            if id.len() <= 48 && rules::requirement(id) {
                *counts.entry(id.to_owned()).or_insert(0usize) += 1;
            }
        }
        counts
            .into_iter()
            .filter(|(_, count)| *count == 1)
            .map(|(id, _)| id)
            .collect()
    }

    /// SHA-256 按文件分隔计算版本。归一换行，任务实际工时与状态列不参与定义冻结。
    pub fn revision(&self) -> String {
        let mut digest = Sha256::new();
        for (index, source) in self.0.iter().enumerate() {
            let mut text = source.replace("\r\n", "\n");
            if index == 3 {
                let mut lines: Vec<_> = text.lines().map(String::from).collect();
                for mut row in rows(&text) {
                    if rules::task_id(row.get(0)) && row.cells.len() == 9 {
                        row.cells[6].clear();
                        row.cells[8].clear();
                        lines[row.line - 1] = row
                            .cells
                            .iter()
                            .map(|s| format!("{}:{s}", s.len()))
                            .collect();
                    }
                }
                text = lines.join("\n")
            }
            digest.update((text.len() as u64).to_be_bytes());
            digest.update(text.as_bytes());
        }
        format!("{:x}", digest.finalize())
    }

    /// 对同一输入做六道累积检查。无证据时仍给出所有可定位的结构错误。
    pub fn evaluate(&self, evidence: &Evidence) -> Report {
        let mut report = Report {
            revision: self.revision(),
            ..Report::default()
        };
        for (i, body) in self.0.iter().enumerate() {
            if body.trim().is_empty() {
                report.issue(
                    [6, 1, 2, 3, 3, 4, 5, 4][i],
                    i,
                    0,
                    "file",
                    "缺少非空普通文件或无法安全读取",
                )
            }
        }
        rules::validate(self, evidence, &mut report);
        report
    }
}

/// 复用契约表格解析，避免执行器错误读取围栏中的示例。
impl Documents {
    /// 返回需要人工核对的编码任务集合。验证任务由后续节点承担。
    pub fn coding_tasks(&self) -> BTreeSet<String> {
        rows(&self.0[3])
            .iter()
            .filter(|r| rules::task_id(r.get(0)) && !r.get(1).starts_with("验证"))
            .map(|r| r.get(0).to_owned())
            .collect()
    }
    /// 提取正式用例的七个单元格，结构和引用仍须经过 G3。
    pub fn plan_rows(&self) -> Vec<Vec<String>> {
        rows(&self.0[4])
            .into_iter()
            .filter(|r| r.get(0).starts_with("TC-"))
            .map(|r| r.cells)
            .collect()
    }
}
