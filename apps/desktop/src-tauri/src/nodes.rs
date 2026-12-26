//! 流程图节点专属的原生授权边界。界面只接收节点文本，不能指定程序或提交终态。
use crate::codex::excerpt;
use specpilot_core::limits::REPLY_LIMIT;
use specpilot_executor::providers::Installation;
use specpilot_storage::nodes::{Invocation, NodeHost, NodeState};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tauri::{ipc::Channel, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

/// 同一尝试内用类型区分命令行和节点增量，杜绝将模型文本解释为命令结果。
#[derive(serde::Serialize)]
pub(crate) enum Output {
    /// 当前节点的输入与可选暂停号，限本次调试。
    Inspect(String, String, Option<u32>),
    /// 当前节点完成后返回的有界正文。
    Result(String, String),
    /// 运行器诊断。
    Command(String),
    /// 临时副本中某个独占命令的可见输出。
    Diagnostic(String, String),
    /// 节点标识及其文本片段。
    Agent(String, String),
    /// 标识与独立的调度状态，不解析模型文字。
    State(String, NodeState),
    /// 节点、毫秒数与可展示的诊断，空字段不清除已收到的另一部分。
    Detail(String, Option<u64>, String),
}

/// 一次本机执行借用的窗口和输出通道。
pub(crate) struct DesktopNodes {
    /// 本次授权的调试器，普通运行无控制入口。
    pub(crate) debugger: Option<std::sync::Arc<crate::debug::Controller>>,
    /// 与本轮运行绑定的父窗口。
    pub(crate) window: WebviewWindow,
    /// 增量按节点标识分流，不能用于生成证明。
    pub(crate) output: Channel<Output>,
}

/// 分配当前进程内递增的独立工作区编号。
static NEXT: AtomicU64 = AtomicU64::new(1);

impl NodeHost for DesktopNodes {
    type Permit = Installation;
    /// 仅启用调试时关闭批内并发。
    fn debugging(&self) -> bool {
        self.debugger.is_some()
    }

    /// 发送到当前窗口，停在授权之前，等待该暂停号对应的一次性操作。
    ///
    /// # Errors
    /// 用户取消、超时或窗口丢失时拒绝当前节点。
    fn inspect(&self, id: &str, input: &str, cancel: &AtomicBool) -> Result<(), String> {
        let Some(controller) = &self.debugger else {
            return Ok(());
        };
        controller.before(id, cancel, |pause| {
            self.output
                .send(Output::Inspect(
                    id.into(),
                    crate::debug::preview(input),
                    pause,
                ))
                .is_ok()
        })
    }

    /// 返回完整回复的有界预览，普通执行不复制正文。
    fn result(&self, id: &str, text: &str) -> bool {
        self.debugger.is_none()
            || self
                .output
                .send(Output::Result(id.into(), crate::debug::preview(text)))
                .is_ok()
    }

    /// 按冻结路径发送进度，窗口失去监督时请协调线程撤销所有会话。
    fn state(&self, id: &str, state: NodeState) -> bool {
        self.output
            .send(Output::State(id.to_owned(), state))
            .is_ok()
    }
    /// 使用宿主单调时钟测量的执行时间，序列化为窗口可读取的整数毫秒。
    fn detail(&self, id: &str, elapsed: Option<std::time::Duration>, summary: &str) -> bool {
        let ms = elapsed.map(|value| value.as_millis() as u64);
        self.output
            .send(Output::Detail(id.into(), ms, summary.into()))
            .is_ok()
    }
    /// 使用独立类型传递命令文本，防止将其作为角色回复或根验证结果。
    fn diagnostic(&self, id: &str, line: &str) -> bool {
        self.output
            .send(Output::Diagnostic(id.into(), format!("{line}\n")))
            .is_ok()
    }

    /// 向本机用户逐项列出操作，模板中的问题与宿主说明分隔展示。
    ///
    /// # Errors
    /// 用户关闭或拒绝原生窗口时不启动命令，不解锁后继。
    fn decide(&self, id: &str, action: &specpilot_core::node::Action) -> Result<(), String> {
        use specpilot_core::node::Action;
        let description = match action {
            Action::Check => {
                "代码检查 · rustc 元数据检查或 cargo check --offline --workspace --all-targets"
            }
            Action::Build => "构建 · rustc 编译或 cargo build --offline --workspace",
            Action::Test => "单测 · 编译并运行全部单元测试",
            Action::Approval(_) => "人工审批",
        };
        // 问题可长达一份单份文本，原生消息框不能滚动，与模型授权框一样只展示首尾。
        let notice = if let Action::Approval(question) = action {
            format!(
                "{id} · 仅同意本次节点继续，不代签阶段审批。\n\n模板中的审阅问题\n{}",
                excerpt(question)
            )
        } else {
            format!(
                "{id} · {description}\n临时副本中的代码具有本机用户权限。仅允许已审阅的可信内容。"
            )
        };
        if self
            .window
            .dialog()
            .message(notice)
            .parent(&self.window)
            .title("同意本次节点继续？")
            .buttons(MessageDialogButtons::OkCancel)
            .blocking_show()
        {
            Ok(())
        } else {
            Err("用户未同意本次节点。".into())
        }
    }
    /// 在任何模型调用前固定程序，展示材料节选和所用凭据名。
    ///
    /// 提示可能带着整份需求或设计文档，原生消息框放不下，因此只展示首尾并注明总字数。
    ///
    /// # Errors
    /// 找不到程序或拒绝授权时不创建临时会话。
    fn authorize(&self, call: &Invocation) -> Result<Installation, String> {
        let cli = Installation::find(call.provider)?;
        let notice=format!("{} · {}\n{}\n使用 {} 发送下方完整提示及 CLI 必需上下文，可能产生费用。禁止工具，临时目录无法保证系统级隔离。回复仅供审阅。\n\n{}",call.id,call.label,cli.description(),call.provider.key(),excerpt(&call.prompt));
        if !self
            .window
            .dialog()
            .message(notice)
            .parent(&self.window)
            .title("允许本节点调用模型？")
            .buttons(MessageDialogButtons::OkCancel)
            .blocking_show()
        {
            return Err("未授权 Agent 节点。".into());
        }
        Ok(cli)
    }

    /// 向已核对的 CLI 提交同一份提示，丢弃协议失败或超过回复上限的输出。
    ///
    /// # Errors
    /// 取消、通道关闭、授权越界或未获完整终态时不交接。
    fn run(
        &self,
        cli: Installation,
        call: Invocation,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        let mut body = String::new();
        let mut overflow = false;
        // 按 UTF-8 字节累计。停止接收即触发执行器的进程树清理。
        let emit = |part: &str| {
            if body.len() + part.len() > REPLY_LIMIT {
                overflow = true;
                return false;
            }
            body.push_str(part);
            if self
                .output
                .send(Output::Agent(call.id.clone(), part.to_owned()))
                .is_err()
            {
                cancel.store(true, Ordering::Release);
                return false;
            }
            true
        };
        let report = cli.stream(
            NEXT.fetch_add(1, Ordering::Relaxed),
            call.prompt,
            cancel,
            emit,
        );
        if overflow {
            return Err(format!("Agent 输出超过 {} KiB。", REPLY_LIMIT / 1024));
        }
        let report = report.map_err(String::from)?;
        if !report.completed() {
            return Err(format!("Agent 未完成 · {:?}", report.status));
        }
        Ok(body)
    }
}
