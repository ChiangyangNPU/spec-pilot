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
/// 超出即中止本轮，不把超长输出当作候选。窗口可编辑的单份文件上限是 [`EDIT_LIMIT`]，
/// 单轮回复远低于它，避免模型正常写完一份文档却被拦下。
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

/// Cargo 工程快照的文件数上限（4096），含清单、源码与 vendor 目录源。
///
/// 旧值 128 个文件把第三方依赖的目录源也算了进去：一个稍大的工作区再加两三个单包库
/// 就会触顶，而目录源本来就是把依赖的每个文件都带进工程。
pub const PROJECT_FILES: usize = 4096;

/// Cargo 工程快照的正文总字节上限（64 MiB），变更集沿用同一预算。
///
/// 快照会整体进入项目库、交付归档和窗口，因此仍须有界。旧值 4 MiB 与 128 个文件配套。
pub const PROJECT_LIMIT: usize = 64 * 1024 * 1024;

/// 单个文件的字节上限，与工程总预算相同（64 MiB）。
///
/// 文档、源码、清单与 vendor 文件共用同一个读取函数，发布、快照复核和需求编辑也用
/// 同一数字。旧值 1 MiB：从外部导入的数据表或生成的源码经常超过它，读取时整份被拒，
/// 文档被当成空文件。八份文档合计也受 [`PROJECT_LIMIT`] 约束。
pub const FILE_LIMIT: u64 = PROJECT_LIMIT as u64;

/// 窗口可编辑的单个文件上限（4 MiB）。
///
/// 超过此值的正文不送入窗口：文本框装入几十兆字节会卡住界面，每次刷新还要重新传输。
/// 这类文件只显示名称和大小，编译、验证和交付照常使用磁盘上的完整内容；需要修改时
/// 在项目目录中用外部编辑器打开。旧值等于单份文件上限 1 MiB。
pub const EDIT_LIMIT: usize = 4 * PROMPT_LIMIT;

/// 追踪矩阵展开后的返回体估算上限（4 MiB），与窗口可编辑的单个文件上限相同。
///
/// 矩阵是按需求展开的派生数据，每条需求带出它的模块、接口、任务、源码位置和用例。
/// 同一模块挂上大量任务，或一条用例关联全部需求时，返回体会成倍膨胀，所以输出仍须
/// 有界：超限直接报告，不拿部分行冒充完整覆盖。表格行数、行长与源码标注数量不再设限，
/// 只受文档和工程自身的文件上限约束。旧值 200 万字节，且每份文档至多 512 个表格行、
/// 每行 8192 字节、源码标注至多 1024 个，都是按示例规模的模板估的。
pub const TRACE_LIMIT: usize = EDIT_LIMIT;

/// 工作区成员目录的数量上限（256），旧值 16 个，按小型模板估的。
pub const MEMBER_LIMIT: usize = 256;

/// 单个根包可直接依赖的外部库数量上限（64），旧值 8 个。
///
/// 外部库仍须是已锁定的单包 crates.io 库，这一能力边界不随数量放宽。
pub const DEPENDENCY_LIMIT: usize = 64;

/// 受控运行中编译步骤的超时（30 分钟），覆盖 rustc 与 cargo build / test --no-run。
///
/// 旧值 45 至 60 秒是按单文件小工具估的，稍大的工程冷编译就会被判成“命令超时”。
/// 这只是兜底，期间随时可以取消。
pub const COMPILE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// 单个单测程序运行的超时（30 分钟），旧值 20 秒。
pub const TEST_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// 单条行为用例可声明的耗时上限（60 分钟）。
///
/// 耗时上限是用例自己的断言，由测试作者声明。旧值 10 秒同时充当运行器的硬超时，
/// 一条需要等待外部资源的用例无从声明更长的预算。取值与模型轮次的总时长兜底相同。
pub const CASE_LIMIT: u64 = 60 * 60 * 1000;

/// 行为用例的硬超时在声明值之上留出的余量（10 秒）。
///
/// 进程超过声明预算即判定失败，余量只用来保证进程有机会自行退出并留下诊断。
pub const CASE_GRACE: Duration = Duration::from_secs(10);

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
        // 每个文件仍受单次发送上限约束，文件数与总量两档预算互相独立。
        assert_eq!(PROJECT_LIMIT, 16 * OUTPUT_LIMIT);
        assert_eq!(CASE_LIMIT, 60 * 60 * 1000);
        // 窗口只接收两类上限之内的正文：可编辑的文件与展开后的追踪矩阵。
        assert_eq!(FILE_LIMIT as usize, 16 * EDIT_LIMIT);
        assert_eq!(TRACE_LIMIT, EDIT_LIMIT);
    }
}
