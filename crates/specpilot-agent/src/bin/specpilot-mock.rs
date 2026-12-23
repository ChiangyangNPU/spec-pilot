//! 确定性测试用 CLI。只读一份任务，按固定场景输出，不调用工具、模型或 Shell。
use serde_json::json;
use specpilot_agent::Task;
use std::io::{self, BufRead, Write};

/// 以逐行 JSON 交换任务，--approval 场景还要求收到明确拒绝。
///
/// # Errors
/// 输入、输出或拒绝协议错误时退出失败，测试不能只核对输出文本。
fn main() -> io::Result<()> {
    let mut input = io::stdin().lock().lines();
    let task: Task = serde_json::from_str(&input.next().transpose()?.unwrap_or_default())?;
    let id = task.id;
    let mut out = io::stdout().lock();
    writeln!(out, "{}", json!({"id":id,"type":"session"}))?;
    if std::env::args().nth(1).as_deref() == Some("--approval") {
        writeln!(out, "{}", json!({"id":id,"type":"approval"}))?;
        out.flush()?;
        let answer: serde_json::Value =
            serde_json::from_str(&input.next().transpose()?.unwrap_or_default())?;
        if answer != json!({"id":id,"allow":false}) {
            return Err(io::Error::other("未明确拒绝"));
        }
    } else {
        writeln!(out, "{}", json!({"id":id,"type":"text","text":task.prompt}))?;
        writeln!(out, "{}", json!({"id":id,"type":"completed"}))?;
    }
    Ok(())
}
