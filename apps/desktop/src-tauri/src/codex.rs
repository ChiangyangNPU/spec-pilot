//! 分别处理连接检查、固定模型验证与单轮用户输入。原生对话框逐次核对运行位置和发送权限。
use crate::probe::ProbeState;
use specpilot_executor::{
    codex::{CodexReport, PROMPT},
    providers::Installation,
    Provider,
};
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
    provider: Provider,
    model: bool,
    on_started: Channel<u32>,
) -> Result<CodexReport, String> {
    let run = state.0.begin()?;
    tauri::async_runtime::spawn_blocking(move ||{
        let cli=Installation::find(provider)?;
        let scope=if model{format!("将使用 {} 连接 {} 的模型服务，可能产生费用。只发送固定测试消息及 CLI 必需上下文。\n消息内容为「{PROMPT}」",provider.key(),provider.name())}else{"只检查本机版本或建立临时会话，不传凭证，不发模型请求。".to_string()};
        let notice=format!("{}\n\n{scope}\n不会提供项目目录。临时工作区无法保证系统级隔离，请仅运行可信程序。",cli.description());
        if !window.dialog().message(notice).parent(&window).title("允许本次 Agent 检查？").buttons(MessageDialogButtons::OkCancel).blocking_show(){return Err("已放弃本次检查。".into())}
        on_started.send(run.id).map_err(|_|"窗口已关闭。")?;
        cli.check(u64::from(run.id)+1,model,&run.cancelled).map_err(String::from)
    }).await.map_err(|_|"Agent 检查意外中断。".to_string())?
}

/// 仅允许取消当前编号，不接受 PID。
///
/// # Errors
/// 状态锁损坏时不能确认已取消。
#[tauri::command]
pub(crate) fn cancel_codex(state: State<'_, CodexState>, id: u32) -> Result<bool, String> {
    state.0.cancel(id)
}

/// 流式增量只供预览。完整终态返回同一批文本，避免跨通道到达次序影响交接。
#[derive(serde::Serialize)]
pub(crate) struct Answer {
    /// 延续会话状态与版本的平铺字段。
    #[serde(flatten)]
    report: CodexReport,
    /// 只向发起窗口返回已确认的完整正文。
    body: Option<String>,
}

/// 将用户提交的单轮文本送至隔离配置的临时会话，输出经专属通道返回。
///
/// # Errors
/// 超限、拒绝授权、运行过期、通道断开或协议异常均停止执行。
#[tauri::command]
pub(crate) async fn agent_turn(
    window: WebviewWindow,
    state: State<'_, CodexState>,
    selection: u32,
    ticket: specpilot_storage::operation::Ticket,
    assignment: specpilot_storage::collaboration::Assignment,
    on_started: Channel<u32>,
    on_text: Channel<String>,
) -> Result<Answer, String> {
    use tauri::Manager;
    let run = state.0.begin()?;
    let app = window.app_handle().clone();
    let provider = assignment.provider;
    let cli = Installation::find(provider)?;
    let key = provider.key();
    crate::project::with_project(app, selection, move |_, store| {
        // 解析、确认、派发共用项目锁，避免用户审阅期间有另一个窗口停用所选条目。
        let mut assignment = assignment;
        store.resolve_knowledge(&mut assignment)?;
        let prompt = assignment.prompt()?;
        let label = assignment.label();
        let notice = format!(
            "{}\n\n{label}\n将以 {key} 连接所选模型服务，可能产生费用。\
             只提交下方文本和 CLI 必需上下文，不附加其他项目文件。\
             禁止调用工具，临时目录不提供系统级隔离。\n\n{prompt}",
            cli.description()
        );
        let allowed = window
            .dialog()
            .message(notice)
            .parent(&window)
            .title("允许本次模型请求？")
            .buttons(MessageDialogButtons::OkCancel)
            .blocking_show();
        if !allowed {
            return Err("已放弃发送。".into());
        }
        let mut report = None;
        store.agent_operation(ticket, &label, &assignment, |flow| {
            assignment.validate(flow)?;
            let mut body = String::new();
            on_started.send(run.id).map_err(|_| "窗口已关闭。")?;
            let result = cli
                .stream(u64::from(run.id) + 1, prompt, &run.cancelled, |text| {
                    body.push_str(text);
                    on_text.send(text.to_owned()).is_ok()
                })
                .map_err(String::from)?;
            let summary = format!(
                "{} {} · {:?}",
                provider.name(),
                result.version,
                result.status
            );
            if result.completed() {
                assignment.settle(flow, &body)?;
            }
            report = Some(Answer {
                body: result.completed().then_some(body),
                report: result,
            });
            Ok(summary)
        })?;
        report.ok_or("缺少终态。".into())
    })
    .await
}

/// 将整组任务绑定到同一项目、窗口与取消编号。每轮在后台线程独立确认后才能启动 CLI。
///
/// # Errors
/// 项目锁、版本或程序不可用时拒绝。中途退出由调度结果携带最后有效候选。
#[tauri::command]
pub(crate) async fn agent_schedule(
    window: WebviewWindow,
    state: State<'_, CodexState>,
    selection: u32,
    ticket: specpilot_storage::operation::Ticket,
    assignment: specpilot_storage::collaboration::Assignment,
    on_started: Channel<u32>,
    on_text: Channel<String>,
) -> Result<specpilot_storage::schedule::Schedule, String> {
    use tauri::Manager;
    let run = state.0.begin()?;
    let provider = assignment.provider;
    let cli = Installation::find(provider)?;
    let key = provider.key();
    let app = window.app_handle().clone();
    crate::project::with_project(app, selection, move |_, store| {
        on_started.send(run.id).map_err(|_| "窗口已关闭。")?;
        // 原生确认覆盖本轮已合成的材料。下一轮的文本只能在前一轮成功后构造。
        let authorize = |label: &str, prompt: &str| {
            on_text
                .send(format!("\n—— {label} ——\n"))
                .map_err(|_| "输出通道已关闭。")?;
            let notice = format!(
                "{}\n{label}\n本轮将使用 {key} 连接所选模型服务，可能产生费用。\
                 只发送以下材料和 CLI 必要上下文。禁止工具，临时目录不保证系统级隔离。\
                 取消将停止后续任务。\n\n{prompt}",
                cli.description()
            );
            if window
                .dialog()
                .message(notice)
                .parent(&window)
                .title("允许本轮模型请求？")
                .buttons(MessageDialogButtons::OkCancel)
                .blocking_show()
            {
                Ok(())
            } else {
                Err("已放弃本轮授权。".into())
            }
        };
        // 每次 stream 启动独立进程。只把正常完成的正文交给下一个角色。
        let dispatch = |step: usize, prompt: String| {
            let mut body = String::new();
            let id = u64::from(run.id) * 3 + step as u64;
            let report = cli
                .stream(id, prompt, &run.cancelled, |text| {
                    body.push_str(text);
                    on_text.send(text.to_owned()).is_ok()
                })
                .map_err(String::from)?;
            if report.completed() {
                Ok(body)
            } else {
                Err(format!("会话未完成 · {:?}", report.status))
            }
        };
        store.schedule(ticket, assignment, &run.cancelled, authorize, dispatch)
    })
    .await
}
