//! 从本机操作系统启动真实桌面二进制，检查专用子进程入口的退出契约。

use std::{
    process::Command,
    thread,
    time::{Duration, Instant},
};

/// 固定入口必须在桌面插件初始化前结束，保留实际退出码和诊断文本。
/// 若误开了窗口，达到测试时限后只清理本测试创建的进程。
#[test]
fn desktop_probe_returns_real_status() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("stderr.txt");
    let mut child = Command::new(env!("CARGO_BIN_EXE_specpilot-desktop"))
        .env_clear()
        .current_dir(temp.path())
        .arg("--specpilot-probe-v1")
        .stderr(std::fs::File::create(&file).unwrap())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("样例子进程没有按时退出");
        }
        thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(2));
    assert_eq!(
        std::fs::read_to_string(file).unwrap().trim(),
        "待办内容不能包含换行符。"
    );
}
