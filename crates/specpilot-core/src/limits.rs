//! 模型输入、输出与人工指令文本的统一字节上限。
//!
//! 这些上限只有一个出处，执行器、存储、桌面与界面都引用同一组常量。定值原则：
//! 模型一轮写出的回复必须能原样成为下一轮的材料——单份文本统一为 [`TASK_LIMIT`] 与
//! [`REPLY_LIMIT`]，单次发送合计为 [`PROMPT_LIMIT`]。汉字在 UTF-8 中占 3 个字节，
//! 下文的字数换算均按汉字估算。

/// 单轮模型回复正文的字节上限（256 KiB，约 8.7 万个汉字）。
///
/// 超出即中止本轮，不把超长输出当作候选。文档发布上限是 1 MiB，单轮回复远低于它，
/// 避免模型正常写完一份文档却被拦下。
pub const REPLY_LIMIT: usize = 256 * 1024;

/// 人工填写的任务、角色提示词与节点模板的字节上限，与单份回复相同（256 KiB）。
///
/// 角色提示词套用后就是任务正文。旧值 2048 字节（约 680 个汉字）是 8 KiB 提示预算下的
/// 子预算，一份稍详细的角色要求就不够用。
pub const TASK_LIMIT: usize = 256 * 1024;

/// 单次发送给模型的提示总字节上限（1 MiB）。
///
/// 提示由任务、候选和评审意见组成，各不超过一份单份文本，再为角色指令、附加材料和
/// JSON 转义留出一份单份文本的余量。
pub const PROMPT_LIMIT: usize = 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;
    /// 单次发送恰好容得下任务、候选、评审意见各一份，外加一份单份文本的余量。
    #[test]
    fn prompt_holds_a_task_a_candidate_and_feedback() {
        assert_eq!(TASK_LIMIT, REPLY_LIMIT);
        assert_eq!(PROMPT_LIMIT, TASK_LIMIT + 3 * REPLY_LIMIT);
    }
}
