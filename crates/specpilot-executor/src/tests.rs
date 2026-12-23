//! 仅启动本测试二进制中的固定用例，覆盖真实系统状态，避免依赖 Shell 与外部命令。

use super::*;
use std::io::Write;

/// 使用与生产入口相同的空环境基线，额外设置唯一的测试分支选择标志。
fn fixture(mode: &str) -> Command {
    let mut command = Command::new(env::current_exe().unwrap());
    command.env_clear().env("SPECPILOT_TEST_CHILD", mode).args([
        "--exact",
        "tests::captures_real_exit_codes",
        "--nocapture",
    ]);
    command
}

/// 父进程检查真实退出状态和中文错误。指定环境的测试子进程只执行固定样例。
#[test]
fn captures_real_exit_codes() {
    match env::var("SPECPILOT_TEST_CHILD").as_deref() {
        Ok("zero") => return,
        Ok("two") => {
            eprintln!("换行");
            std::process::exit(2);
        }
        Ok("slow") => {
            thread::sleep(Duration::from_secs(5));
            return;
        }
        _ => {}
    }
    let timeout = Duration::from_secs(10);
    let cancel = AtomicBool::new(false);
    let (zero, _) = launch(&mut fixture("zero"), &cancel, timeout).unwrap();
    assert_eq!(zero, Outcome::Exited { code: 0 });
    let (two, output) = launch(&mut fixture("two"), &cancel, timeout).unwrap();
    assert_eq!(two, Outcome::Exited { code: 2 });
    assert!(output.unwrap().contains("换行"));
}

/// 启动失败没有进程退出码，预先取消也不尝试启动。
#[test]
fn handles_missing_executable_and_pre_cancel() {
    let temp = tempfile::tempdir().unwrap();
    let mut command = Command::new(temp.path().join("missing"));
    assert!(launch(
        &mut command,
        &AtomicBool::new(false),
        Duration::from_secs(1)
    )
    .is_err());
    let result = execute_probe(&AtomicBool::new(true));
    assert_eq!(result.outcome, Outcome::Cancelled);
    assert_eq!(result.stderr, None);
}

/// 启动长任务后分别要求超时与取消，确认返回前已回收。
#[test]
fn stops_and_reaps_child() {
    for (cancel, expected) in [(false, Outcome::TimedOut), (true, Outcome::Cancelled)] {
        let mut child = Tree::spawn(fixture("slow").stdout(Stdio::null())).unwrap();
        assert_eq!(
            observe(
                &mut child,
                &AtomicBool::new(cancel),
                Duration::from_millis(50)
            ),
            expected
        );
        assert!(child.child.try_wait().unwrap().is_some());
    }
}

/// 模拟外部终止，记录系统报告的信号，不能变成普通非零退出或主动取消。
#[cfg(unix)]
#[test]
fn detects_external_signal() {
    let mut child = fixture("slow").stdout(Stdio::null()).spawn().unwrap();
    child.kill().unwrap();
    assert_eq!(
        classify(child.wait().unwrap()),
        Outcome::Signaled { signal: 9 }
    );
}

/// 拒绝未知协议、额外命令、未注册执行器和无效超时。
#[test]
fn refuses_invalid_templates() {
    let source = include_str!("probe.json");
    assert!(parse_probe(source).is_some());
    for invalid in [
        source.replace(": 1,", ": 2,"),
        source.replace("8000", "0"),
        source.replace("single-line", "custom"),
        source.replace("8000", "8000, \"cmd\": \"other\""),
    ] {
        assert!(parse_probe(&invalid).is_none());
    }
}

/// 大于读取预算的输出会截断，展示端不会读入整个错误文件。
#[test]
fn bounds_diagnostic() {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&[b'x'; 8192]).unwrap();
    assert_eq!(diagnostic(file).unwrap().len(), STDERR_LIMIT as usize);
}
/// 父进程创建迟延写文件的孙进程，收到就绪标记后终止全组，验证后续写入没有发生。
#[test]
fn descendants_stop_together() {
    let exe = env::current_exe().unwrap();
    let args = ["--exact", "tests::descendants_stop_together", "--nocapture"];
    match env::var("TREE_ROLE").as_deref() {
        Ok("writer") => {
            std::fs::write("ready", "1").unwrap();
            thread::sleep(Duration::from_millis(450));
            std::fs::write("late", "1").unwrap();
            return;
        }
        Ok("parent") => {
            Command::new(exe)
                .args(args)
                .env("TREE_ROLE", "writer")
                .status()
                .unwrap();
            return;
        }
        _ => {}
    }
    let dir = tempfile::tempdir().unwrap();
    let mut tree = Tree::spawn(
        Command::new(exe)
            .args(args)
            .current_dir(dir.path())
            .env("TREE_ROLE", "parent")
            .stdout(Stdio::null()),
    )
    .unwrap();
    let start = Instant::now();
    while !dir.path().join("ready").exists() {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        observe(&mut tree, &AtomicBool::new(true), Duration::from_secs(5)),
        Outcome::Cancelled
    );
    thread::sleep(Duration::from_millis(550));
    assert!(!dir.path().join("late").exists());
}
