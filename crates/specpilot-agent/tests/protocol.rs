//! 用真实管道验证可替换协议，异常帧单独注入以定位失败阶段。
use serde_json::json;
use specpilot_agent::{Adapter, Event, Mock, Status, Task};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

/// 为每次测试提供包含换行和多字节字符的独立任务。
fn fixture() -> Mock {
    Mock::new(Task {
        id: 7,
        prompt: "中文\n第二行".into(),
    })
}

/// 模拟器的拒绝帧必须确实写到子进程，且正常任务内容不被拆成两帧。
#[test]
fn exchange() {
    for (arg, want, event) in [
        (
            "--echo",
            Status::Completed,
            Event::Text("中文\n第二行".into()),
        ),
        ("--approval", Status::Denied, Event::Refused),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_specpilot-mock"))
            .arg(arg)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut adapter: Box<dyn Adapter> = Box::new(fixture());
        writeln!(input, "{}", adapter.start().unwrap().send[0]).unwrap();
        let mut events = vec![];
        for line in BufReader::new(child.stdout.take().unwrap()).lines() {
            let step = adapter
                .receive(serde_json::from_str(&line.unwrap()).unwrap())
                .unwrap();
            events.extend(step.events);
            for frame in step.send {
                writeln!(input, "{frame}").unwrap()
            }
        }
        assert_eq!(events, [Event::Session("mock-7".into()), event]);
        assert_eq!(adapter.finish(child.wait().unwrap().success()), Ok(want));
    }
}

/// 零退出、乱序、不同任务或异常退出都无法替代完整的终态。
#[test]
fn require_correlated_completion() {
    let mut a = fixture();
    a.start().unwrap();
    let end = json!({"id":7,"type":"completed"});
    assert!(a.receive(end.clone()).is_err());
    assert!(a.receive(json!({"id":8,"type":"session"})).is_err());
    a.receive(json!({"id":7,"type":"session"})).unwrap();
    assert_eq!(a.finish(true), Err(Status::Protocol));
    a.receive(end.clone()).unwrap();
    assert_eq!(a.finish(false), Err(Status::Process));
    assert!(a.receive(end).is_err());
}

/// 取消只给一次中断信号，后续结果不能覆盖它。
#[test]
fn cancel_once() {
    let mut a = fixture();
    a.start().unwrap();
    assert_eq!(a.cancel().send.len(), 1);
    assert!(a.cancel().send.is_empty());
    assert!(a.receive(json!({"id":7,"type":"session"})).is_err());
    assert_eq!(a.finish(false), Ok(Status::Cancelled));
}
