//! 模型输入、输出与人工指令文本的统一字节上限，以及与之配套的时限。
//!
//! 这些上限只有一个出处，执行器、存储、桌面、服务端与界面都引用同一组常量。定值原则：
//! 模型一轮写出的回复必须能原样成为下一轮的材料——单份文本统一为 [`TASK_LIMIT`] 与
//! [`REPLY_LIMIT`]，单次发送合计为 [`PROMPT_LIMIT`]；人工写的审批意见、审阅意见和
//! 团队评论同属单份人工文本，知识条目与受控运行的输出则由它们各自的真实去处反推。
//! 汉字在 UTF-8 中占 3 个字节，下文的字数换算均按汉字估算。

use std::time::Duration;

/// 单轮模型回复正文的字节上限（256 KiB，约 8.7 万个汉字）。
///
/// 超出即中止本轮，不把超长输出当作候选。文档发布上限是 1 MiB，单轮回复远低于它，
/// 避免模型正常写完一份文档却被拦下。
pub const REPLY_LIMIT: usize = 256 * 1024;

/// 人工填写的任务、角色提示词、节点模板、审批意见与团队评论的字节上限，与单份回复相同（256 KiB）。
///
/// 角色提示词套用后就是任务正文。旧值 2048 字节（约 680 个汉字）是 8 KiB 提示预算下的
/// 子预算，一份稍详细的角色要求就不够用。审批意见原为界面 500 字、团队评论原为
/// 480 字节，都是按“一句话短评”估的，逐条核对意见时经常写不下。
pub const TASK_LIMIT: usize = 256 * 1024;

/// 单次发送给模型的提示总字节上限（1 MiB）。
///
/// 提示由任务、候选和评审意见组成，各不超过一份单份文本，再为角色指令、附加材料和
/// JSON 转义留出一份单份文本的余量。知识引用不限制条数，合计体积也由它约束。
pub const PROMPT_LIMIT: usize = 1024 * 1024;

/// 受控运行单个输出通道的字节上限（4 MiB），标准输出与标准错误各自计算。
///
/// 这里读取的是 rustc、cargo、单测和被测程序的真实输出，与模型无关。旧值 64 KiB 装不下
/// 稍大工程的编译诊断，一旦超限整个节点只报“输出超限”，反而看不到真正的编译错误。
/// 仍须有界：被测程序可能死循环打印，超限时不比较截断结果，也不签收。
pub const OUTPUT_LIMIT: usize = 4 * PROMPT_LIMIT;

/// 团队服务单次请求体的字节上限，与单次发送相同（1 MiB）。
///
/// 请求只带一条评论（至多一份单份文本）以及固定长度的空间号与修订摘要，JSON 转义至多
/// 翻倍。旧值 2048 字节是按 480 字节的评论定的。
pub const TEAM_REQUEST_LIMIT: usize = PROMPT_LIMIT;

/// 团队服务单次响应的字节上限（约 16 MiB）。
///
/// 响应携带最近二十条评论和至多十二个阻塞问题，每条都含一份完整评论，JSON 转义至多
/// 翻倍，再为成员名单和发布事件留出一份单份文本。旧值 96 KiB 同样按 480 字节的评论
/// 推导；评论放开后若不同步放大，客户端会把正常响应判成“空间响应不匹配”。
pub const TEAM_RESPONSE_LIMIT: usize = (20 + 12) * 2 * TASK_LIMIT + REPLY_LIMIT;

/// 单条冻结用例参数列的字节上限（30 KiB）。
///
/// 参数会原样进入被测程序的命令行。Windows 的 CreateProcess 把整条命令行限制在 32767 个
/// 字符，扣除程序路径与引号后取整为此值；UTF-8 字节数不少于字符数，按字节约束足够。
/// 旧值 4096 字节加至多 32 个参数，是按短命令行的小工具估的。
pub const ARGUMENT_LIMIT: usize = 30 * 1024;

/// 团队服务单次请求的总时限（60 秒），桌面客户端与服务端的单连接时限共用。
///
/// 一次请求可能要等数据库写锁，并传完最多约 16 MiB 的响应。旧值是客户端 8 秒、服务端
/// 10 秒，按 480 字节的评论估的；评论放开后，慢速链路上的正常响应也会被切断。
pub const TEAM_TIMEOUT: Duration = Duration::from_secs(60);

/// 团队客户端建立连接的时限（10 秒）。
///
/// 与 [`TEAM_TIMEOUT`] 分开：服务不可达时仍然快速失败，只有已建立的连接才允许慢慢传。
pub const TEAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
mod tests {
    use super::*;
    /// 单次发送恰好容得下任务、候选、评审意见各一份，外加一份单份文本的余量。
    #[test]
    fn prompt_holds_a_task_a_candidate_and_feedback() {
        assert_eq!(TASK_LIMIT, REPLY_LIMIT);
        assert_eq!(PROMPT_LIMIT, TASK_LIMIT + 3 * REPLY_LIMIT);
    }

    /// 团队请求沿用单次发送上限，一条满额评论转义后只占一半；响应恰好容得下两个窗口里的全部评论再加一份余量。
    #[test]
    fn team_budgets_hold_full_size_comments() {
        assert_eq!(TEAM_REQUEST_LIMIT, PROMPT_LIMIT);
        assert_eq!(2 * TASK_LIMIT, PROMPT_LIMIT / 2);
        assert_eq!(
            TEAM_RESPONSE_LIMIT,
            (20 + 12) * 2 * TASK_LIMIT + REPLY_LIMIT
        );
        assert_eq!(OUTPUT_LIMIT, 4 * PROMPT_LIMIT);
        // 扣除参数预算后，Windows 命令行还剩 2047 个字符给程序路径和引号。
        assert_eq!(32_767 - ARGUMENT_LIMIT, 2047);
    }
}
