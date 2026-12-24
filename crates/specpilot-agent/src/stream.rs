//! 一次性 stream-json 文本协议。只提取助手增量，不把回显、推理、日志或工具结果拼进候选。
use super::{checked, Status};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 窗口只能选择已知协议，历史任务按 Codex 解释。
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provider {
    /// 双向 App Server。
    #[default]
    Codex,
    /// Claude Code 无工具打印模式。
    Claude,
    /// Gemini CLI 非交互模式。
    Gemini,
}

impl Provider {
    /// 原生授权和审计共用的程序名。
    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Gemini => "Gemini CLI",
        }
    }
    /// 唯一允许注入该模型进程的凭据名。
    pub fn key(self) -> &'static str {
        match self {
            Self::Codex => "OPENAI_API_KEY",
            Self::Claude => "ANTHROPIC_API_KEY",
            Self::Gemini => "GEMINI_API_KEY",
        }
    }
}

/// 一个进程只允许一条会话，收到结果后仍需等到真实 EOF。
pub struct JsonStream {
    /// 固定的帧格式。
    provider: Provider,
    /// 首帧确认的会话号。
    session: Option<String>,
    /// 明确的成功终态，不能从退出码推断。
    end: Option<Status>,
    /// 可见正文，用于校验 Claude 最终回包并限制总字节数。
    body: String,
}

impl JsonStream {
    /// 为单次模型调用建立空状态。
    pub fn new(provider: Provider) -> Self {
        Self {
            provider,
            session: None,
            end: None,
            body: String::new(),
        }
    }
    /// 关联初始化与结果，返回可直接显示的纯文本片段。
    ///
    /// # Errors
    /// 拒绝跨会话消息、工具、乱序、超限与错误结果。出错后调用方必须结束进程。
    pub fn receive<'a>(&mut self, f: &'a Value) -> Result<Option<&'a str>, Status> {
        let kind = f["type"].as_str().ok_or(Status::Protocol)?;
        let claude = self.provider == Provider::Claude;
        if self.provider == Provider::Codex || self.end.is_some() {
            return Err(Status::Protocol);
        }
        if claude && kind == "system" && f["subtype"] != "init" {
            return Ok(None);
        }
        if self.session.is_none() {
            if claude {
                if kind != "system"
                    || f["subtype"] != "init"
                    || !f["tools"].as_array().is_some_and(Vec::is_empty)
                {
                    return Err(Status::Denied);
                }
            } else if kind != "init" {
                return Err(Status::Protocol);
            }
            self.session = Some(
                f["session_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(Status::Protocol)?
                    .to_owned(),
            );
            return Ok(None);
        }
        if (claude || f.get("session_id").is_some())
            && f["session_id"].as_str() != self.session.as_deref()
        {
            return Err(Status::Protocol);
        }
        let chunk = match (claude, kind) {
            (true, "stream_event") => {
                let event = &f["event"];
                if event["content_block"]["type"]
                    .as_str()
                    .is_some_and(|s| s.contains("tool"))
                {
                    return Err(Status::Denied);
                }
                if event["delta"]["type"] != "text_delta" {
                    return Ok(None);
                }
                &event["delta"]["text"]
            }
            (true, "assistant") => {
                if f["message"]["content"].as_array().is_none_or(|a| {
                    a.iter()
                        .any(|v| v["type"].as_str().is_none_or(|s| s.contains("tool")))
                }) {
                    return Err(Status::Denied);
                }
                return Ok(None);
            }
            (false, "message") if f["role"] == "user" => return Ok(None),
            (false, "message") if f["role"] == "assistant" && f["delta"] == true => &f["content"],
            (_, "result") => {
                let success = if claude {
                    f["subtype"] == "success"
                        && f["is_error"] == false
                        && f["result"] == self.body
                        && f["stop_reason"] == "end_turn"
                } else {
                    f["status"] == "success" && f["stats"]["tool_calls"] == 0
                };
                if !success || self.body.trim().is_empty() {
                    return Err(Status::Failed);
                }
                self.end = Some(Status::Completed);
                return Ok(None);
            }
            (_, "tool_use" | "tool_result") => return Err(Status::Denied),
            _ => return Err(Status::Protocol),
        };
        let text = chunk.as_str().ok_or(Status::Protocol)?;
        if text.contains('\0') || self.body.len() + text.len() > 65536 {
            return Err(Status::Protocol);
        }
        self.body.push_str(text);
        Ok(Some(text))
    }
    /// 只在协议与进程均成功时签收正文。
    ///
    /// # Errors
    /// 缺少结果或退出码非零时丢弃本轮。
    pub fn finish(self, success: bool) -> Result<String, Status> {
        checked(self.end, success)?;
        Ok(self.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    /// 回显不计入正文，工具、异常进程、缺失或重复终态都不能签收。
    #[test]
    fn gemini_completion() {
        for mode in 0..4 {
            let mut s = JsonStream::new(Provider::Gemini);
            s.receive(&json!({"type":"init","session_id":"s"})).unwrap();
            assert_eq!(
                s.receive(&json!({"type":"message","role":"user","content":"private"})),
                Ok(None)
            );
            if mode == 0 {
                assert_eq!(s.receive(&json!({"type":"tool_use"})), Err(Status::Denied));
                continue;
            }
            s.receive(&json!({"type":"message","role":"assistant","delta":true,"content":"好"}))
                .unwrap();
            if mode > 1 {
                s.receive(&json!({"type":"result","status":"success","stats":{"tool_calls":0}}))
                    .unwrap();
            }
            assert_eq!(s.finish(mode != 2).is_ok(), mode == 3);
        }
    }
    /// Claude 的完整消息不可重复显示，串号与启用工具的会话立即拒绝。
    #[test]
    fn claude_delta() {
        let mut s = JsonStream::new(Provider::Claude);
        let init = json!({"type":"system","subtype":"init","session_id":"a","tools":[]});
        let mut bad = init.clone();
        bad["tools"] = json!(["Read"]);
        assert!(JsonStream::new(Provider::Claude).receive(&bad).is_err());
        s.receive(&init).unwrap();
        let delta = json!({"type":"stream_event","session_id":"a","event":{"delta":{"type":"text_delta","text":"abc"}}});
        assert_eq!(s.receive(&delta), Ok(Some("abc")));
        assert!(s.receive(&json!({"type":"assistant","session_id":"a","message":{"content":[{"type":"text"}]}})).unwrap().is_none());
        let done = json!({"type":"result","session_id":"a","subtype":"success","stop_reason":"end_turn","is_error":false,"result":"abc"});
        s.receive(&done).unwrap();
        assert!(s.receive(&done).is_err());
        let mut other = JsonStream::new(Provider::Claude);
        other.receive(&init).unwrap();
        assert!(other
            .receive(&json!({"type":"stream_event","session_id":"b"}))
            .is_err());
    }
}
