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

/// 构造授权框中的凭证来源说明，确保界面声明与 Rust 实际解析顺序一致。
///
/// Codex 在缺少 `OPENAI_API_KEY` 时会只读复用本机 Codex/CC Switch 当前供应商配置与令牌；
/// Claude/Gemini 仍只接受各自固定的环境变量，不读取对应 CLI 的登录文件。
fn credential_hint(provider: Provider) -> String {
    match provider {
        Provider::Codex => format!(
            "将优先使用环境变量 {key}，缺失时只读复用本机 Codex/CC Switch 当前供应商配置与访问令牌连接模型服务，可能产生费用",
            key = provider.key()
        ),
        _ => format!(
            "将使用环境变量 {key} 中的密钥连接 {name} 模型服务，可能产生费用",
            key = provider.key(),
            name = provider.name()
        ),
    }
}

/// 原生消息框能够完整展示的字符数。消息框不能滚动，更长的内容读不到后半部分。
const EXCERPT_LIMIT: usize = 800;
/// 节选保留的结尾字符数，用来确认材料在哪里结束。
const EXCERPT_TAIL: usize = 200;

/// 授权框中展示的发送内容。不超过 [`EXCERPT_LIMIT`] 个字符时原样返回；更长时保留开头和结尾，
/// 注明总字数与省略数量。完整正文始终留在窗口里：任务在输入区，候选和评审意见在交接区。
pub(crate) fn excerpt(text: &str) -> String {
    let count = text.chars().count();
    if count <= EXCERPT_LIMIT {
        return text.to_owned();
    }
    let head: String = text.chars().take(EXCERPT_LIMIT - EXCERPT_TAIL).collect();
    let tail: String = text.chars().skip(count - EXCERPT_TAIL).collect();
    format!(
        "{head}\n……（中间省略 {} 个字符）……\n{tail}\n\n全文共 {count} 个字符，此处只截取首尾；完整内容请在窗口中核对。",
        count - EXCERPT_LIMIT
    )
}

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
    crate::log_info!(
        "agent check requested: run={}, provider={}, model_probe={}",
        run.id,
        provider.name(),
        model
    );
    tauri::async_runtime::spawn_blocking(move || {
        let cli = Installation::find(provider).map_err(|error| {
            crate::log_warn!("agent check CLI unavailable: run={}, error={error}", run.id);
            error
        })?;
        let scope = if model {
            format!(
                "{}。只发送固定测试消息及 CLI 必需上下文。\n消息内容为「{PROMPT}」",
                credential_hint(provider)
            )
        } else {
            "只检查本机版本或建立临时会话，不传凭证，不发模型请求。".to_string()
        };
        let notice = format!(
            "{}\n\n{scope}\n不会提供项目目录。临时工作区无法保证系统级隔离，请仅运行可信程序。",
            cli.description()
        );
        if !window
            .dialog()
            .message(notice)
            .parent(&window)
            .title("允许本次 Agent 检查？")
            .buttons(MessageDialogButtons::OkCancel)
            .blocking_show()
        {
            crate::log_info!("agent check cancelled by user: run={}", run.id);
            return Err("已放弃本次检查。".into());
        }
        crate::log_info!(
            "agent check authorized by user: run={}, launching CLI",
            run.id
        );
        on_started.send(run.id).map_err(|_| "窗口已关闭。")?;
        let result = cli
            .check(u64::from(run.id) + 1, model, &run.cancelled)
            .map_err(String::from);
        match &result {
            Ok(report) => crate::log_info!(
                "agent check finished: run={}, cli_version={}, status={:?}",
                run.id,
                report.version,
                report.status
            ),
            Err(error) => crate::log_warn!("agent check failed: run={}, error={error}", run.id),
        }
        result
    })
    .await
    .map_err(|error| {
        crate::log_error!("agent check background task aborted: {error}");
        "Agent 检查意外中断。".to_string()
    })?
}

/// 仅允许取消当前编号，不接受 PID。
///
/// # Errors
/// 状态锁损坏时不能确认已取消。
#[tauri::command]
pub(crate) fn cancel_codex(state: State<'_, CodexState>, id: u32) -> Result<bool, String> {
    let result = state.0.cancel(id);
    match &result {
        Ok(matched) => {
            crate::log_info!("agent cancel requested: id={id}, active_run_matched={matched}")
        }
        Err(error) => crate::log_warn!("agent cancel failed: id={id}, error={error}"),
    }
    result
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
    let run_id = run.id;
    let app = window.app_handle().clone();
    let provider = assignment.provider;
    crate::log_info!(
        "agent turn requested: run={run_id}, selection={selection}, provider={}",
        provider.name()
    );
    let cli = Installation::find(provider).map_err(|error| {
        crate::log_warn!("agent turn CLI unavailable: run={run_id}, error={error}");
        error
    })?;
    let outcome = crate::project::with_project(app, selection, move |_, store| {
        // 解析、确认、派发共用项目锁，避免用户审阅期间有另一个窗口停用所选条目。
        let mut assignment = assignment;
        store.resolve_knowledge(&mut assignment)?;
        let prompt = assignment.prompt()?;
        let label = assignment.label();
        let notice = format!(
            "{}\n\n{label}\n{}。\
             只提交下方文本和 CLI 必需上下文，不附加其他项目文件。\
             禁止调用工具，临时目录不提供系统级隔离；文本过长时此处只显示首尾。\n\n{}",
            cli.description(),
            credential_hint(provider),
            excerpt(&prompt)
        );
        let allowed = window
            .dialog()
            .message(notice)
            .parent(&window)
            .title("允许本次模型请求？")
            .buttons(MessageDialogButtons::OkCancel)
            .blocking_show();
        if !allowed {
            crate::log_info!("agent turn authorization declined by user: run={run_id}, label={label}");
            return Err("已放弃发送。".into());
        }
        crate::log_info!("agent turn authorized: run={run_id}, label={label}, prompt_chars={}", prompt.chars().count());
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
                .map_err(|error| {
                    crate::log_warn!("agent turn stream failed: run={run_id}, label={label}, error={error}");
                    String::from(error)
                })?;
            let summary = format!(
                "{} {} · {:?}",
                provider.name(),
                result.version,
                result.status
            );
            crate::log_info!(
                "agent turn stream finished: run={run_id}, label={label}, status={:?}, body_chars={}",
                result.status,
                body.chars().count()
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
    .await;
    match &outcome {
        Ok(_) => crate::log_info!("agent turn completed: run={run_id}, selection={selection}"),
        Err(error) => crate::log_warn!(
            "agent turn failed: run={run_id}, selection={selection}, error={error}"
        ),
    }
    outcome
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
    let run_id = run.id;
    let app = window.app_handle().clone();
    crate::log_info!(
        "agent schedule requested: run={run_id}, selection={selection}, provider={}",
        assignment.provider.name()
    );
    let session = Dialogue::new(window, run, assignment.provider, on_text)?;
    let outcome = crate::project::with_project(app, selection, move |_, store| {
        on_started
            .send(session.run.id)
            .map_err(|_| "窗口已关闭。")?;
        store.schedule(
            ticket,
            assignment,
            &session.run.cancelled,
            |label, prompt| session.authorize(label, prompt),
            |step, prompt| session.dispatch(step, prompt),
        )
    })
    .await;
    match &outcome {
        Ok(_) => crate::log_info!("agent schedule completed: run={run_id}, selection={selection}"),
        Err(error) => crate::log_warn!(
            "agent schedule failed: run={run_id}, selection={selection}, error={error}"
        ),
    }
    outcome
}

/// 阶段草拟与作者三轮调度共用一套进程和原生授权。只在命令存活期间持有取消资格。
struct Dialogue {
    /// 限定弹窗父窗口。
    window: WebviewWindow,
    /// 当前命令的互斥和取消句柄。
    run: std::sync::Arc<crate::probe::Run>,
    /// 只解析用户实际选择的提供商。
    cli: Installation,
    /// 当前调度使用的执行器，用于生成与真实凭证来源一致的授权说明，不保存密钥内容。
    provider: Provider,
    /// 只向发起窗口报告增量。
    output: Channel<String>,
}

impl Dialogue {
    /// 固定本次调度的程序和输出通道。
    ///
    /// # Errors
    /// 所选执行器缺失时拒绝启动，不切换提供商。
    fn new(
        window: WebviewWindow,
        run: std::sync::Arc<crate::probe::Run>,
        provider: Provider,
        output: Channel<String>,
    ) -> Result<Self, String> {
        let cli = Installation::find(provider).map_err(|error| {
            crate::log_warn!(
                "agent dialogue CLI unavailable: run={}, provider={}, error={error}",
                run.id,
                provider.name()
            );
            error
        })?;
        Ok(Self {
            window,
            run,
            cli,
            provider,
            output,
        })
    }

    /// 原生确认覆盖本轮已合成的全部材料。每次调用重新询问，不继承上一轮许可。
    /// 材料过长时消息框只显示首尾和总字数，全文留在窗口中。
    ///
    /// # Errors
    /// 拒绝、通道断开或窗口关闭均终止调度。
    fn authorize(&self, label: &str, prompt: &str) -> Result<(), String> {
        self.output
            .send(format!("\n—— {label} ——\n"))
            .map_err(|_| "输出通道已关闭。")?;
        let notice = format!(
            "{}\n{label}\n{}。\
             只发送以下材料和 CLI 必要上下文。禁止工具，临时目录不保证系统级隔离。\
             取消将停止后续任务；材料过长时此处只显示首尾。\n\n{}",
            self.cli.description(),
            credential_hint(self.provider),
            excerpt(prompt)
        );
        if self
            .window
            .dialog()
            .message(notice)
            .parent(&self.window)
            .title("允许本轮模型请求？")
            .buttons(MessageDialogButtons::OkCancel)
            .blocking_show()
        {
            crate::log_info!("agent round authorized: run={}, label={label}", self.run.id);
            Ok(())
        } else {
            crate::log_info!(
                "agent round authorization declined by user: run={}, label={label}",
                self.run.id
            );
            Err("已放弃本轮授权。".into())
        }
    }

    /// 使用独立进程执行已经同意的完整提示。编号低位容纳最多四个顺序任务。
    ///
    /// # Errors
    /// 进程失败、协议不完整或取消时不把流式片段作为候选。
    fn dispatch(&self, step: usize, prompt: String) -> Result<String, String> {
        let mut body = String::new();
        let id = u64::from(self.run.id) * 4 + step as u64;
        crate::log_info!(
            "agent dispatch starting: run={}, step={step}, process_id={id}, provider={}, prompt_chars={}",
            self.run.id,
            self.provider.name(),
            prompt.chars().count()
        );
        // 只有本窗口仍能接收输出时才允许继续运行。
        let append = |text: &str| {
            body.push_str(text);
            self.output.send(text.to_owned()).is_ok()
        };
        let report = self
            .cli
            .stream(id, prompt, &self.run.cancelled, append)
            .map_err(|error| {
                crate::log_warn!(
                    "agent dispatch stream failed: run={}, step={step}, process_id={id}, error={error}",
                    self.run.id
                );
                String::from(error)
            })?;
        if report.completed() {
            crate::log_info!(
                "agent dispatch completed: run={}, step={step}, process_id={id}, status={:?}, body_chars={}",
                self.run.id,
                report.status,
                body.chars().count()
            );
            Ok(body)
        } else {
            crate::log_warn!(
                "agent dispatch incomplete: run={}, step={step}, process_id={id}, status={:?}",
                self.run.id,
                report.status
            );
            Err(format!("会话未完成 · {:?}", report.status))
        }
    }
}

/// 在原生选择的项目中顺序起草当前阶段文件。命令只返回候选，不拥有发布权限。
///
/// # Errors
/// 选区过期、拒绝某一轮、外部修改、执行异常及取消均不会返回可发布的半组结果。
#[tauri::command]
pub(crate) async fn draft_stage(
    window: WebviewWindow,
    state: State<'_, CodexState>,
    selection: u32,
    ticket: specpilot_storage::operation::Ticket,
    request: specpilot_storage::drafts::DraftRequest,
    on_started: Channel<u32>,
    on_text: Channel<String>,
) -> Result<specpilot_storage::drafts::DraftBatch, String> {
    use tauri::Manager;
    let run = state.0.begin()?;
    let run_id = run.id;
    let app = window.app_handle().clone();
    crate::log_info!(
        "draft stage requested: run={run_id}, selection={selection}, provider={}",
        request.provider.name()
    );
    let session = Dialogue::new(window, run, request.provider, on_text)?;
    let outcome = crate::project::with_project(app, selection, move |root, store| {
        on_started
            .send(session.run.id)
            .map_err(|_| "窗口已关闭。")?;
        store.draft_stage(
            root,
            ticket,
            request,
            &session.run.cancelled,
            |label, prompt| session.authorize(label, prompt),
            |step, prompt| session.dispatch(step, prompt),
        )
    })
    .await;
    match &outcome {
        Ok(_) => crate::log_info!("draft stage completed: run={run_id}, selection={selection}"),
        Err(error) => crate::log_warn!(
            "draft stage failed: run={run_id}, selection={selection}, error={error}"
        ),
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::excerpt;
    /// 短文本原样展示；长文本保留首尾、注明总字数与省略数量，长度有界，不随输入增长。
    #[test]
    fn excerpt_keeps_head_and_tail_within_bounds() {
        assert_eq!(excerpt("仅回复 SpecPilot OK"), "仅回复 SpecPilot OK");
        let text = format!(
            "{}{}{}",
            "头".repeat(1000),
            "中".repeat(5000),
            "尾".repeat(1000)
        );
        let shown = excerpt(&text);
        assert!(shown.starts_with(&"头".repeat(600)), "保留开头");
        assert!(shown.ends_with("完整内容请在窗口中核对。"));
        assert!(shown.contains(&"尾".repeat(200)), "保留结尾");
        assert!(!shown.contains("中中"), "中段不进入消息框");
        assert!(shown.contains("中间省略 6200 个字符") && shown.contains("全文共 7000 个字符"));
        assert!(shown.chars().count() < 1000, "消息框长度有界");
    }
}
