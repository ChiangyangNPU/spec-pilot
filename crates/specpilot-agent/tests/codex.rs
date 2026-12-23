//! 固定 Codex 通知样本，检查协议关联、授权和中断，不需要账号。
use serde_json::json;
use specpilot_agent::{codex::Codex, Adapter, Status};

/// 模拟服务端初始化与只读会话。
fn ready() -> Codex {
    let mut a = Codex::new(Some("固定任务".into()));
    a.start().unwrap();
    let init = a
        .receive(json!({"id":1,"result":{"userAgent":"specpilot/0.180.0"}}))
        .unwrap();
    assert_eq!(init.send[1]["params"]["sandbox"], "read-only");
    a
}
/// 模拟轮次启动，后续通知必须同时关联 t 和 r。
fn streaming() -> Codex {
    let mut a = ready();
    let s=a.receive(json!({"id":2,"result":{"thread":{"id":"t"},"sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"never"}})).unwrap();
    assert_eq!(s.send[0]["method"], "turn/start");
    a.receive(json!({"id":3,"result":{"turn":{"id":"r"}}}))
        .unwrap();
    a
}
/// 未兑现只读权限时不下发提示，服务端权限请求明确拒绝。
#[test]
fn reject_escalation() {
    assert_eq!(
        ready()
            .receive(json!({"id":2,"result":{"sandbox":{"type":"dangerFullAccess"}}}))
            .unwrap_err(),
        Status::Denied
    );
    let s = streaming()
        .receive(json!({"method":"item/commandExecution/requestApproval","id":"req"}))
        .unwrap();
    assert_eq!(s.send[0]["result"]["decision"], "decline");
    assert_eq!(s.end, Some(Status::Denied));
}
/// 只接受当前执行的增量和完整轮次，不接收取消后的结果。
#[test]
fn correlate_and_interrupt() {
    let mut a = streaming();
    let delta = json!({"method":"item/agentMessage/delta","params":{"threadId":"t","turnId":"r","delta":"ok"}});
    assert_eq!(a.receive(delta).unwrap().events.len(), 1);
    let mut end = json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"r","status":"completed"}}});
    assert_eq!(a.receive(end.clone()).unwrap().end, Some(Status::Completed));
    assert_eq!(a.finish(true), Ok(Status::Completed));
    let mut b = streaming();
    assert_eq!(b.cancel().send[0]["params"]["turnId"], "r");
    assert!(b.receive(end.clone()).is_err());
    end["params"]["threadId"] = json!("wrong");
    assert!(streaming().receive(end).is_err());
}
