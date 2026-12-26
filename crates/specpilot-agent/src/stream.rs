//! 一次性 stream-json 文本协议。只提取助手增量，不把回显、推理、日志或工具结果拼进候选。
use super::{checked, Status};
use serde_json::Value;
use specpilot_core::limits::REPLY_LIMIT;

pub use specpilot_core::node::Provider;

/// 一个进程只允许一条会话，收到结果后仍需等到真实 EOF。
pub struct JsonStream {
    /// 固定的帧格式。
    provider: Provider,
    /// 首帧确认的会话号。
    session: Option<String>,
    /// 明确的成功终态，不能从退出码推断。
    end: Option<Status>,
    /// 已交出的正文：Claude 用累计的增量校验最终回包，其余执行器在 finish 时作为完整回复返回。
    /// 总字节数同时受 [`REPLY_LIMIT`] 约束。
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
        if self.provider == Provider::DeepSeek {
            return self.harness(f);
        }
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
        if text.contains('\0') || self.body.len() + text.len() > REPLY_LIMIT {
            return Err(Status::Protocol);
        }
        self.body.push_str(text);
        Ok(Some(text))
    }
    /// DeepSeek Harness 无人值守模式的事件流：`session` 开头、`final` 收尾。
    ///
    /// 中间的 `text` 事件是显示投影，单个字符串超过 8 KiB 就会被截断，不能作为正文；
    /// 无损答案只在终态事件里到达，因此只在 `final` 到达时把完整答案作为唯一片段交出。
    /// 任何工具调用、出错终态与跨会话消息都拒绝。
    fn harness<'a>(&mut self, f: &'a Value) -> Result<Option<&'a str>, Status> {
        if self.end.is_some() {
            return Err(Status::Protocol);
        }
        let kind = f["type"].as_str().ok_or(Status::Protocol)?;
        if self.session.is_none() {
            if kind != "session" {
                return Err(Status::Protocol);
            }
            self.session = Some(
                f["sessionId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(Status::Protocol)?
                    .to_owned(),
            );
            return Ok(None);
        }
        match kind {
            "status" | "thinking" | "text" => Ok(None),
            "tool_call" | "tool_result" => Err(Status::Denied),
            "error" => Err(Status::Failed),
            "final" => {
                let text = f["text"].as_str().ok_or(Status::Protocol)?;
                if f["sessionId"].as_str() != self.session.as_deref() {
                    return Err(Status::Protocol);
                }
                if f["reason"]["kind"] != "completed" || text.trim().is_empty() {
                    return Err(Status::Failed);
                }
                if text.contains('\0') || text.len() > REPLY_LIMIT {
                    return Err(Status::Protocol);
                }
                self.body.push_str(text);
                self.end = Some(Status::Completed);
                Ok(Some(text))
            }
            _ => Err(Status::Protocol),
        }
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
    /// DeepSeek Harness 只认终态正文：中间文本只是显示投影，工具调用、出错终态与串号一律拒绝。
    #[test]
    fn harness_final_text() {
        let open = json!({"type":"session","sessionId":"session-a","cwd":"C:\\work"});
        let mut s = JsonStream::new(Provider::DeepSeek);
        assert!(s.receive(&json!({"type":"text","text":"越界"})).is_err());
        s.receive(&open).unwrap();
        assert_eq!(
            s.receive(&json!({"type":"status","phase":"turn_start","turn":1})),
            Ok(None)
        );
        assert_eq!(
            s.receive(&json!({"type":"text","text":"前半","truncated":true})),
            Ok(None)
        );
        assert_eq!(
            s.receive(&json!({"type":"thinking","text":"推理"})),
            Ok(None)
        );
        let done = json!({"type":"final","sessionId":"session-a","reason":{"kind":"completed"},"text":"完整答案"});
        assert_eq!(s.receive(&done), Ok(Some("完整答案")));
        assert!(s.receive(&done).is_err());
        assert_eq!(s.finish(true), Ok("完整答案".to_owned()));

        let mut foreign = JsonStream::new(Provider::DeepSeek);
        foreign.receive(&open).unwrap();
        assert!(foreign
            .receive(&json!({"type":"final","sessionId":"session-b","reason":{"kind":"completed"},"text":"答案"}))
            .is_err());

        let mut tool = JsonStream::new(Provider::DeepSeek);
        tool.receive(&open).unwrap();
        assert_eq!(
            tool.receive(&json!({"type":"tool_call","callId":"c","tool":"bash","input":{}})),
            Err(Status::Denied)
        );

        for failed in [
            json!({"type":"final","sessionId":"session-a","reason":{"kind":"error"},"text":""}),
            json!({"type":"final","sessionId":"session-a","reason":{"kind":"completed"},"text":"  "}),
            json!({"type":"error","message":"usage"}),
        ] {
            let mut s = JsonStream::new(Provider::DeepSeek);
            s.receive(&open).unwrap();
            assert_eq!(s.receive(&failed), Err(Status::Failed));
            assert!(s.finish(true).is_err());
        }

        let mut huge = JsonStream::new(Provider::DeepSeek);
        huge.receive(&open).unwrap();
        let long = "x".repeat(REPLY_LIMIT + 1);
        assert_eq!(
            huge.receive(&json!({"type":"final","sessionId":"session-a","reason":{"kind":"completed"},"text":long})),
            Err(Status::Protocol)
        );
    }
}
