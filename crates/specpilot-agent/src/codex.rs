//! Codex App Server 的单轮 stdio 协议。一次连接对应一个适配器，不解析终端日志。
use super::{checked, Adapter, Event, Status, Step};
use serde_json::{json, Value};

/// 只有服务端返回的会话和轮次引用才能用于后续请求。
#[derive(Default, PartialEq)]
enum Phase {
    /// 尚未发起握手。
    #[default]
    New,
    /// 等待 initialize 响应。
    Initialize,
    /// 等待 thread/start 响应。
    Thread,
    /// 等待 turn/start 响应。
    Turn,
    /// 只接受当前轮次的通知。
    Streaming,
}

/// 一个临时只读会话，不继承其他角色的上下文。
#[derive(Default)]
pub struct Codex {
    /// 为空时仅做连接验证。
    prompt: Option<String>,
    /// 当前期望收到的响应。
    phase: Phase,
    /// 供调用方显示的 CLI 版本。
    pub version: String,
    /// 已验证的会话编号。
    thread: String,
    /// 已验证的轮次编号。
    turn: String,
    /// 首个结束原因，后续帧不能修改。
    end: Option<Status>,
}

/// 读取必需的非空服务端标识。
///
/// # Errors
/// 缺失或空白字符串导致当前会话作废。
fn identifier(value: &Value) -> Result<String, Status> {
    value
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .map(String::from)
        .ok_or(Status::Protocol)
}
impl Codex {
    /// 创建一次可选模型调用。上层应先检查发送范围和用户授权。
    pub fn new(prompt: Option<String>) -> Self {
        Self {
            prompt,
            ..Self::default()
        }
    }

    /// 对应固定请求编号处理初始化、会话与轮次响应。
    ///
    /// # Errors
    /// 关联失败、服务拒绝或权限不符时禁止发送任务。
    fn response(&mut self, f: &Value, step: &mut Step) -> Result<(), Status> {
        if f.get("error").is_some() {
            return Err(Status::Failed);
        }
        let r = &f["result"];
        match (&self.phase, f["id"].as_u64()) {
            (Phase::Initialize, Some(1)) => {
                let user = identifier(&r["userAgent"])?;
                self.version = user
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.strip_prefix("specpilot/"))
                    .filter(|v| {
                        !v.is_empty()
                            && v.len() < 64
                            && v.chars()
                                .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
                    })
                    .ok_or(Status::Protocol)?
                    .into();
                self.phase = Phase::Thread;
                step.send.push(json!({"method":"initialized","params":{}}));
                step.send.push(json!({"id":2,"method":"thread/start","params":{"ephemeral":true,"approvalPolicy":"never","sandbox":"read-only"}}));
            }
            (Phase::Thread, Some(2)) => {
                if r["sandbox"]["type"] != "readOnly"
                    || r["sandbox"]["networkAccess"] != false
                    || r["approvalPolicy"] != "never"
                {
                    return Err(Status::Denied);
                }
                self.thread = identifier(&r["thread"]["id"])?;
                step.events.push(Event::Session(self.thread.clone()));
                if let Some(text) = self.prompt.take() {
                    self.phase = Phase::Turn;
                    step.send.push(json!({"id":3,"method":"turn/start","params":{"threadId":self.thread,"input":[{"type":"text","text":text}]}}));
                } else {
                    self.end = Some(Status::Completed)
                }
            }
            (Phase::Turn, Some(3)) => {
                self.turn = identifier(&r["turn"]["id"])?;
                self.phase = Phase::Streaming;
            }
            _ => return Err(Status::Protocol),
        }
        Ok(())
    }

    /// 仅解释业务相关通知。服务可在握手期间发送无关的能力变化。
    ///
    /// # Errors
    /// 终态或正文串号、未知完成原因均不作为成功处理。
    fn notify(&mut self, method: &str, p: &Value, step: &mut Step) -> Result<(), Status> {
        if method == "error" && p["willRetry"] != true {
            return Err(Status::Failed);
        }
        if !matches!(
            method,
            "turn/completed" | "item/agentMessage/delta" | "item/started" | "item/completed"
        ) {
            return Ok(());
        }
        let turn = if method == "turn/completed" {
            &p["turn"]["id"]
        } else {
            &p["turnId"]
        };
        if self.phase != Phase::Streaming || p["threadId"] != self.thread || turn != &self.turn {
            return Err(Status::Protocol);
        }
        match method {
            "turn/completed" => {
                self.end = Some(match p["turn"]["status"].as_str() {
                    Some("completed") if p["turn"]["error"].is_null() => Status::Completed,
                    Some("interrupted") => Status::Cancelled,
                    Some("failed") => Status::Failed,
                    _ => return Err(Status::Protocol),
                })
            }
            "item/agentMessage/delta" => step.events.push(Event::Text(
                p["delta"].as_str().ok_or(Status::Protocol)?.into(),
            )),
            _ if matches!(
                p["item"]["type"].as_str(),
                Some("commandExecution" | "fileChange" | "mcpToolCall" | "webSearch")
            ) =>
            {
                step.events.push(Event::Tool)
            }
            _ => {}
        }
        Ok(())
    }
}
impl Adapter for Codex {
    /// 声明稳定协议客户端，不申请实验能力。
    ///
    /// # Errors
    /// 拒绝重复启动、空任务或已取消会话。
    fn start(&mut self) -> Result<Step, Status> {
        if self.phase != Phase::New
            || self.end.is_some()
            || self.prompt.as_ref().is_some_and(|s| s.trim().is_empty())
        {
            return Err(Status::Protocol);
        }
        self.phase = Phase::Initialize;
        Ok(Step {
            send: vec![
                json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"specpilot","version":env!("CARGO_PKG_VERSION")}}}),
            ],
            ..Step::default()
        })
    }

    /// 分流请求、响应和通知。任何服务端请求都不能隐式扩大权限。
    ///
    /// # Errors
    /// 乱序、过期或上游失败时立即停用本实例。
    fn receive(&mut self, f: Value) -> Result<Step, Status> {
        if self.phase == Phase::New || self.end.is_some() {
            return Err(Status::Protocol);
        }
        let mut step = Step::default();
        match (f["method"].as_str(), f.get("id")) {
            (Some(method), Some(id)) => {
                let reply = match method {
                    "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                        json!({"id":id,"result":{"decision":"decline"}})
                    }
                    _ => json!({"id":id,"error":{"code":-32601,"message":"Unsupported request"}}),
                };
                step.send.push(reply);
                step.events.push(Event::Refused);
                self.end = Some(Status::Denied);
            }
            (Some(m), None) => self.notify(m, &f["params"], &mut step)?,
            (None, Some(_)) => self.response(&f, &mut step)?,
            _ => return Err(Status::Protocol),
        }
        step.end = self.end;
        Ok(step)
    }
    /// 有轮次引用时尝试协议中断，尚在初始化时交由执行器收尾。
    fn cancel(&mut self) -> Step {
        let mut step = Step::default();
        if self.end.is_none() {
            if self.phase == Phase::Streaming {
                step.send.push(json!({"id":4,"method":"turn/interrupt","params":{"threadId":self.thread,"turnId":self.turn}}))
            }
            self.end = Some(Status::Cancelled);
        }
        step.end = self.end;
        step
    }
    /// 结合真实退出状态判定本次会话是否正常结束。
    ///
    /// # Errors
    /// 缺少终态或进程失败时不返回成功。
    fn finish(&self, success: bool) -> Result<Status, Status> {
        checked(self.end, success)
    }
}
