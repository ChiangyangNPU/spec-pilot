//! 无 I/O 的单次会话协议。调用方负责行长、进程超时和退出状态，适配器只解释帧。
#![deny(missing_docs)]
pub mod codex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// 已由调用方固定的本次输入，编号不得跨执行复用。
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// 本地执行编号，与提供商会话分开。
    pub id: u64,
    /// 只通过标准输入传输的任务正文。
    pub prompt: String,
}

/// 供运行层消费的可见事实，不驱动门禁。
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// 提供商建立的会话引用。
    Session(String),
    /// 可见的输出增量，保存前须另行脱敏。
    Text(String),
    /// 工具的生命周期通知，不含命令参数。
    Tool,
    /// 拒绝了需要额外权限或用户回答的请求。
    Refused,
}

/// 协议结果和执行故障，均与测试结论分开。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    /// 服务已明确报告成功。
    Completed,
    /// 主动取消，不接受迟到结果。
    Cancelled,
    /// 请求超出授权。
    Denied,
    /// 提供商明确报告失败。
    Failed,
    /// 消息非法、关联错误或缺少完成信号。
    Protocol,
    /// 进程异常退出或通信失败。
    Process,
}

/// 一次输入触发的有序响应。调用方即使遇到终态也应先发送拒绝或取消帧。
#[derive(Debug, Default)]
pub struct Step {
    /// 按顺序写入 stdin 的 JSON 对象。
    pub send: Vec<Value>,
    /// 已关联的事件。
    pub events: Vec<Event>,
    /// 结束后不再接收服务消息。
    pub end: Option<Status>,
}

/// 一次执行独占一个实例，任何错误都必须中止本次会话。
pub trait Adapter {
    /// 产生初始帧，仅允许一次。
    ///
    /// # Errors
    /// 任务为空、编号无效或重复启动时拒绝。
    fn start(&mut self) -> Result<Step, Status>;
    /// 消费一个完整 JSON 帧，返回需要发送的响应和可见事件。
    ///
    /// # Errors
    /// 错误的阶段、关联或字段导致协议失败。
    fn receive(&mut self, frame: Value) -> Result<Step, Status>;
    /// 主动终止本次执行，重复取消不再发帧。
    fn cancel(&mut self) -> Step;
    /// 流结束后合并协议和进程结果。
    ///
    /// # Errors
    /// 缺少终态或完成后进程异常退出时返回故障。
    fn finish(&self, success: bool) -> Result<Status, Status>;
}

/// 将 EOF 和协议结果一起核对，保留明确的拒绝、失败或取消原因。
///
/// # Errors
/// 未正常退出时不承认成功，正常退出也需要协议终态。
fn checked(end: Option<Status>, success: bool) -> Result<Status, Status> {
    match end {
        None | Some(Status::Completed) if !success => Err(Status::Process),
        _ => end.ok_or(Status::Protocol),
    }
}

/// 本地逐行模拟协议，要求先建立会话、再输出或结束。
pub struct Mock {
    /// 任务只在首次启动时取出。
    task: Option<Task>,
    /// 来自调用方的关联编号。
    id: u64,
    /// 是否已收到唯一的会话帧。
    ready: bool,
    /// 已锁定的终态。
    end: Option<Status>,
}

impl Mock {
    /// 为任务创建全新协议状态，不继承上一角色消息。
    pub fn new(task: Task) -> Self {
        Self {
            id: task.id,
            task: Some(task),
            ready: false,
            end: None,
        }
    }
}

impl Adapter for Mock {
    /// 下发模拟任务，拒绝空白输入。
    ///
    /// # Errors
    /// 编号无效、已取消或已启动时返回协议错误。
    fn start(&mut self) -> Result<Step, Status> {
        let task = self.task.take().ok_or(Status::Protocol)?;
        if self.end.is_some() || task.id == 0 || task.prompt.trim().is_empty() {
            return Err(Status::Protocol);
        }
        Ok(Step {
            send: vec![json!(task)],
            ..Step::default()
        })
    }

    /// 按执行编号和会话顺序验证回包，超范围请求立即拒绝。
    ///
    /// # Errors
    /// 串号、乱序、缺字段和迟到帧均视为协议错误。
    fn receive(&mut self, frame: Value) -> Result<Step, Status> {
        if self.end.is_some() || self.task.is_some() || frame["id"] != self.id {
            return Err(Status::Protocol);
        }
        let mut step = Step::default();
        match (self.ready, frame["type"].as_str()) {
            (false, Some("session")) => {
                self.ready = true;
                step.events
                    .push(Event::Session(format!("mock-{}", self.id)))
            }
            (true, Some("text")) => step.events.push(Event::Text(
                frame["text"].as_str().ok_or(Status::Protocol)?.into(),
            )),
            (true, Some("approval")) => {
                step.send.push(json!({"id":self.id,"allow":false}));
                step.events.push(Event::Refused);
                self.end = Some(Status::Denied)
            }
            (true, Some("completed")) => self.end = Some(Status::Completed),
            (true, Some("failed")) => self.end = Some(Status::Failed),
            _ => return Err(Status::Protocol),
        }
        step.end = self.end;
        Ok(step)
    }

    /// 取消时锁住终态，避免重发中断请求。
    fn cancel(&mut self) -> Step {
        let mut step = Step::default();
        if self.end.is_none() {
            self.end = Some(Status::Cancelled);
            if self.task.is_none() {
                step.send.push(json!({"id":self.id,"cancel":true}))
            }
        }
        step.end = self.end;
        step
    }
    /// 检查模拟 CLI 的真实退出状态。
    ///
    /// # Errors
    /// 进程或流未正常结束时拒绝成功。
    fn finish(&self, success: bool) -> Result<Status, Status> {
        checked(self.end, success)
    }
}
pub mod stream;
