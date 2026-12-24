//! 从两份有界契约和显式源码标注计算影响。只比较引用关系，不从历史观测生成通过证据。
use crate::{Documents, TraceRow};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// 一项需求的双侧原文和追踪范围。删除保留旧关系，新增仅有当前一侧。
#[derive(Serialize, Debug)]
pub struct Change {
    /// 稳定的 FR 或 NFR 编号。
    pub requirement: String,
    /// 基线的原始表格行。
    pub before: Option<String>,
    /// 目标的原始表格行。
    pub after: Option<String>,
    /// 旧合同中需要核对的实现和用例。
    pub previous: Option<TraceRow>,
    /// 新合同中需要核对的实现和用例。
    pub current: Option<TraceRow>,
}

/// 按需求编号索引对照行，同时保留未能分配给某一条需求的说明文字。
#[derive(Default)]
struct Index {
    /// 一条编号只能指向一行。
    rows: BTreeMap<String, (String, TraceRow)>,
    /// 标题、其他表格、待确认问题和正文均保留原始行尾。
    context: String,
}

/// 复用矩阵的规模限制和行号，按原始字节取回对应行。关系里不附带测试结论。
///
/// # Errors
/// 编号冲突或超过矩阵预算时拒绝给出可能遗漏的范围。
fn index(docs: &Documents, source: &[(&str, &str)]) -> Result<Index, String> {
    let mut rows = docs.trace(source, &BTreeMap::new())?.into_iter().peekable();
    let mut output = Index::default();
    for (position, text) in docs.0[1].split_inclusive('\n').enumerate() {
        if rows.peek().is_some_and(|row| row.line == position + 1) {
            let row = rows.next().ok_or("需求行号异常。")?;
            let key = row.requirement.clone();
            if output
                .rows
                .insert(key.clone(), (text.into(), row))
                .is_some()
            {
                return Err(format!("需求 {key} 编号重复，请先消除歧义。"));
            }
        } else {
            output.context.push_str(text);
        }
    }
    if rows.next().is_some() {
        return Err("无法对齐需求原文。".into());
    }
    Ok(output)
}

impl Documents {
    /// 比较本次正式输入与较早的交付。返回变更行及其他说明是否有变化。
    ///
    /// # Errors
    /// 任意一侧存在重复编号或超出追踪预算时拒绝返回不完整结果。
    pub fn changes(
        &self,
        source: &[(&str, &str)],
        base: &Documents,
        old_source: &[(&str, &str)],
    ) -> Result<(Vec<Change>, bool), String> {
        let mut earlier = index(base, old_source)?;
        let mut later = index(self, source)?;
        let keys: BTreeSet<_> = earlier
            .rows
            .keys()
            .chain(later.rows.keys())
            .cloned()
            .collect();
        let mut changes = Vec::new();
        for requirement in keys {
            let old = earlier.rows.remove(&requirement);
            let new = later.rows.remove(&requirement);
            // 保留两侧的实际行号。单纯行号移动不改变模块、任务和用例的关联。
            if let (Some((a, left)), Some((b, right))) = (&old, &new) {
                if a == b
                    && left.criteria == right.criteria
                    && left.modules == right.modules
                    && left.interfaces == right.interfaces
                    && left.tasks == right.tasks
                    && left.code == right.code
                    && left.cases == right.cases
                    && left.gaps == right.gaps
                {
                    continue;
                }
            }
            let (before, previous) = old.unzip();
            let (after, current) = new.unzip();
            changes.push(Change {
                requirement,
                before,
                after,
                previous,
                current,
            });
        }
        Ok((changes, earlier.context != later.context))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 删除后保留旧任务与源码，新增不误报其他行，重复编号不可被后一个定义覆盖。
    #[test]
    fn compare_rows_and_relations() {
        let mut old = Documents::default();
        old.0[1] = "## 功能需求\n| FR-1 | 入口 | 旧 | AC-1 |\n| FR-2 | 保留 | 原 | AC-2 |\n".into();
        old.0[2] = "| M-1 | 入口 |\n## 需求覆盖\n| FR-1 | M-1 |".into();
        old.0[3] = "| T1 | 编码 | 任务 | M-1 |".into();
        let code = [("src/main.rs", "// specpilot: T1")];
        let mut new = old.clone();
        new.0[1] = "## 功能需求\n| FR-2 | 保留 | 原 | AC-2 |\n| FR-3 | 添加 | 新 | AC-3 |\n".into();
        let (diff, context) = new.changes(&code, &old, &code).unwrap();
        assert!(!context);
        assert_eq!(diff.len(), 2);
        assert_eq!(
            diff[0].previous.as_ref().unwrap().code,
            ["T1 · src/main.rs:1"]
        );
        assert!(diff[0].current.is_none() && diff[1].previous.is_none());
        new.0[1].push_str("| FR-2 | 重复 | 条目 | AC-4 |");
        assert!(new.changes(&code, &old, &code).is_err());
        let mut other = old.clone();
        other.0[1].push_str("尚待说明");
        let (diff, context) = other.changes(&[], &old, &code).unwrap();
        assert!(context);
        assert_eq!(diff.len(), 1);
        assert_eq!(diff[0].before, diff[0].after);
    }
}
