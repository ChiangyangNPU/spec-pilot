//! 流程图节点专属的原生授权边界。界面只接收节点文本，不能指定程序或提交终态。
use specpilot_executor::providers::Installation;
use specpilot_storage::nodes::{Invocation, NodeHost, NodeState};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tauri::{ipc::Channel, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

/// 同一尝试内用类型区分命令行和节点增量，杜绝将模型文本解释为命令结果。
#[derive(serde::Serialize)]
pub(crate) enum Output {
    /// 运行器诊断。
    Command(String),
    /// 节点标识及其文本片段。
    Agent(String, String),
    /// 标识与独立的调度状态，不解析模型文字。
    State(String, NodeState),
    /// 节点、毫秒数与可展示的诊断，空字段不清除已收到的另一部分。
    Detail(String, Option<u64>, String),
}

/// 一次本机执行借用的窗口和输出通道。
pub(crate) struct DesktopNodes {
    /// 与本轮运行绑定的父窗口。
    pub(crate) window: WebviewWindow,
    /// 增量按节点标识分流，不能用于生成证明。
    pub(crate) output: Channel<Output>,
}

/// 分配当前进程内递增的独立工作区编号。
static NEXT: AtomicU64 = AtomicU64::new(1);

impl NodeHost for DesktopNodes {
    type Permit = Installation;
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
    /// 在任何模型调用前固定程序，展示材料全文和所用凭据名。
    ///
    /// # Errors
    /// 找不到程序或拒绝授权时不创建临时会话。
    fn authorize(&self, call: &Invocation) -> Result<Installation, String> {
        let cli = Installation::find(call.provider)?;
        let notice=format!("{} · {}\n{}\n使用 {} 发送下方完整提示及 CLI 必需上下文，可能产生费用。禁止工具，临时目录无法保证系统级隔离。回复仅供审阅。\n\n{}",call.id,call.label,cli.description(),call.provider.key(),call.prompt);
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

    /// 向已核对的 CLI 提交同一份提示，丢弃协议失败或超限的输出。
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
            if body.len() + part.len() > 8192 {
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
            return Err("Agent 输出超过 8192 字节。".into());
        }
        let report = report.map_err(String::from)?;
        if !report.completed() {
            return Err(format!("Agent 未完成 · {:?}", report.status));
        }
        Ok(body)
    }
}
