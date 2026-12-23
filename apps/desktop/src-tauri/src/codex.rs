//! 只接受连接检查和固定模型消息。原生对话框逐次核对运行位置和发送权限。
use crate::probe::ProbeState;
use specpilot_executor::codex::{CodexReport, Installation, PROMPT};
use tauri::{ipc::Channel, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

/// 与内置自检共用互斥机制，编号和取消范围独立。
#[derive(Default)]
pub(crate) struct CodexState(ProbeState);

/// 取得一次执行资格，使用系统对话框展示实际程序及授权范围。
///
/// # Errors
/// 未找到 CLI、拒绝授权、断开或取消时不重放请求。
#[tauri::command]
pub(crate) async fn check_codex(
    window: WebviewWindow,
    state: State<'_, CodexState>,
    model: bool,
    on_started: Channel<u32>,
) -> Result<CodexReport, String> {
    let run = state.0.begin()?;
    tauri::async_runtime::spawn_blocking(move ||{
        let cli=Installation::locate().ok_or("未发现 Codex 原生程序，请检查安装位置。")?;
        let scope=if model{format!("将使用 OPENAI_API_KEY 连接 OpenAI，可能产生费用。只发送固定测试消息及 CLI 必需上下文。\n消息内容为「{PROMPT}」")}else{"只检查临时会话，不传凭证，不发模型请求。".to_string()};
        let notice=format!("{}\n\n{scope}\n不会提供项目目录。临时工作区无法保证系统级隔离，请仅运行可信程序。",cli.path().display());
        if !window.dialog().message(notice).parent(&window).title("允许本次 Codex 检查？").buttons(MessageDialogButtons::OkCancel).blocking_show(){return Err("已放弃本次检查。".into())}
        on_started.send(run.id).map_err(|_|"窗口已关闭。")?;
        cli.check(u64::from(run.id)+1,model,&run.cancelled).map_err(String::from)
    }).await.map_err(|_|"Codex 检查意外中断。".to_string())?
}

/// 仅允许取消当前编号，不接受 PID。
///
/// # Errors
/// 状态锁损坏时不能确认已取消。
#[tauri::command]
pub(crate) fn cancel_codex(state: State<'_, CodexState>, id: u32) -> Result<bool, String> {
    state.0.cancel(id)
}
