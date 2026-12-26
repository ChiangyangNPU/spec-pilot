//! 有界逐行比较。只返回有序区段，前端按原始字符串展示，不构造可执行补丁。
use crate::limits::EDIT_LIMIT;
use serde::Serialize;

/// 公共行同时消耗两侧行号，增删各消耗一侧。
#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
pub enum Kind {
    /// 原样保留。
    Same,
    /// 仅见于旧版本。
    Remove,
    /// 仅见于新版本。
    Add,
}

/// 连续同类操作。长度以逻辑行计，包含未以换行结尾的末行。
#[derive(Serialize)]
pub struct Span {
    /// 两侧游标如何移动。
    pub kind: Kind,
    /// 至少一行，相邻同类操作已合并。
    pub length: usize,
}

/// 可从任一边界完整重建两份输入的比较结果。
#[derive(Default, Serialize)]
pub struct Diff {
    /// 顺序与原文一致。
    pub spans: Vec<Span>,
    /// 候选新增行数。
    pub added: usize,
    /// 基线被移除的行数。
    pub removed: usize,
    /// 超过比较预算时改用中间区段整体替换。
    pub coarse: bool,
}
impl Diff {
    /// 合并相邻同类操作并同步增删统计。
    fn push(&mut self, kind: Kind, length: usize) {
        if length == 0 {
            return;
        }
        match kind {
            Kind::Add => self.added += length,
            Kind::Remove => self.removed += length,
            Kind::Same => {}
        }
        if let Some(span) = self.spans.last_mut().filter(|span| span.kind == kind) {
            span.length += length
        } else {
            self.spans.push(Span { kind, length })
        }
    }
    /// 对齐去掉首尾公共区域的内容，等价路径优先展示删除，确保重复行结果稳定。
    fn middle(&mut self, a: &[&str], b: &[&str]) {
        let (m, n) = (a.len(), b.len());
        self.coarse = m.saturating_mul(n) > 1_000_000;
        if self.coarse || m == 0 || n == 0 {
            self.push(Kind::Remove, m);
            self.push(Kind::Add, n);
            return;
        }
        let offset = |i: usize, j: usize| i * (n + 1) + j;
        let mut table = vec![0u32; (m + 1) * (n + 1)];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                table[offset(i, j)] = if a[i] == b[j] {
                    1 + table[offset(i + 1, j + 1)]
                } else {
                    table[offset(i + 1, j)].max(table[offset(i, j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < m && j < n {
            if a[i] == b[j] {
                self.push(Kind::Same, 1);
                i += 1;
                j += 1;
            } else if table[offset(i + 1, j)] >= table[offset(i, j + 1)] {
                self.push(Kind::Remove, 1);
                i += 1;
            } else {
                self.push(Kind::Add, 1);
                j += 1;
            }
        }
        self.push(Kind::Remove, m - i);
        self.push(Kind::Add, n - j);
    }
}

/// 比较原始 UTF-8 文本，保留行尾字节差异。大输入按中间区段替换，绝不截断。
///
/// # Errors
/// 单侧超过窗口可编辑上限（[`crate::limits::EDIT_LIMIT`]）时拒绝计算；窗口本来也不会
/// 持有这么大的正文。
pub fn compare(before: &str, after: &str) -> Result<Diff, String> {
    if before.len().max(after.len()) > EDIT_LIMIT {
        return Err(format!(
            "单个文件不能超过 {} MiB。",
            EDIT_LIMIT / 1024 / 1024
        ));
    }
    let a = before.split_inclusive('\n').collect::<Vec<_>>();
    let b = after.split_inclusive('\n').collect::<Vec<_>>();
    let prefix = a.iter().zip(&b).take_while(|(l, r)| l == r).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(l, r)| l == r)
        .count();
    let mut result = Diff::default();
    result.push(Kind::Same, prefix);
    result.middle(&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    result.push(Kind::Same, suffix);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 穷举短序列，验证两边游标、公共行、行尾与增删统计可逆。
    #[test]
    fn round_trip() {
        let inputs = [
            "",
            "相同\n",
            "相同",
            "相同\r\n",
            "甲\n乙\n甲\n",
            "\n",
            "甲\n甲\n乙",
            "乙\n甲\n",
        ];
        for a in inputs {
            for b in inputs {
                let result = compare(a, b).unwrap();
                let mut old = a.split_inclusive('\n');
                let mut new = b.split_inclusive('\n');
                let mut rebuilt = String::new();
                for span in result.spans {
                    for _ in 0..span.length {
                        match span.kind {
                            Kind::Same => {
                                let line = old.next().unwrap();
                                assert_eq!(Some(line), new.next());
                                rebuilt.push_str(line);
                            }
                            Kind::Remove => {
                                old.next().unwrap();
                            }
                            Kind::Add => rebuilt.push_str(new.next().unwrap()),
                        }
                    }
                }
                assert_eq!(rebuilt, b);
                assert_eq!((old.next(), new.next()), (None, None));
                assert_eq!(a == b, result.added + result.removed == 0);
            }
        }
    }
    /// 单处修改不会因长公共前缀而触发降级，整片重写有界并保留精确行数。
    #[test]
    fn bounded_matrix() {
        let left = "a\n".repeat(2000);
        let right = "b\n".repeat(2000);
        let result = compare(&left, &right).unwrap();
        assert!(result.coarse);
        assert_eq!((result.added, result.removed), (2000, 2000));
        assert!(!compare(&left, &format!("{left}新")).unwrap().coarse);
        // 超过窗口可编辑上限的正文拒绝比较。
        assert!(compare("", &"长".repeat(EDIT_LIMIT / 3 + 1)).is_err());
        // 上限之内的大输入照常比较：旧的 1 MiB 上限会在这里拒绝，现在走整体替换，
        // 不会为七十万行建立比较表。
        let large = "长\n".repeat(700_000);
        let result = compare(&large, &"久\n".repeat(700_000)).unwrap();
        assert!(result.coarse);
        assert_eq!((result.added, result.removed), (700_000, 700_000));
    }
}
