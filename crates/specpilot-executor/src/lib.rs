//! 受控进程的启动、取消与观测。宿主自检与 Codex 协议使用独立入口。
//! 运行结果记录系统实际返回的状态，不包含测试判定、审批或工作区授权。

#![deny(missing_docs)]

pub mod codex;
pub mod git;
pub mod providers;
pub use specpilot_agent::stream::Provider;
pub mod rust_runner;
mod tree;
pub mod workspace;
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::File,
    io::{self, Read, Seek},
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use tree::Tree;
use workspace::{Permission, Plan};

/// 仅当它是唯一用户参数时进入子进程，避免普通启动误执行。
const PROBE_ARG: &str = "--specpilot-probe-v1";
/// 标准错误的最大展示字节数。子程序只产生一行固定文本。
const STDERR_LIMIT: u64 = 4096;

/// 构建时注册的样例。未知执行器与额外字段一律拒绝。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    /// 节点协议，独立于桌面软件版本。
    schema_version: u8,
    /// 仅允许编译进宿主的本地校验器。
    executor: Validator,
    /// 用于演示多行校验的固定文本。
    input: String,
    /// 子进程允许的执行时间，单位为毫秒。
    timeout_ms: u64,
}

/// 不解析 Shell、路径或用户项目中的命令。
#[derive(Deserialize)]
enum Validator {
    /// 拒绝含换行符的待办文本。
    #[serde(rename = "single-line")]
    SingleLine,
}

/// 进程最终状态。只有自然退出才有普通退出码。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Outcome {
    /// 进程自行退出，零值也不能直接通过测试门禁。
    Exited {
        /// 操作系统报告的实际退出码。
        code: i32,
    },
    /// 进程因外部信号结束，保留平台编号。
    Signaled {
        /// Unix 终止信号。
        signal: i32,
    },
    /// 启动前撤销，或取消后确认停止。
    Cancelled,
    /// 达到执行时限并已确认停止。
    TimedOut,
    /// 无法准备或启动进程。
    StartFailed,
    /// 无法可靠取得最终状态或确认已停止。
    WaitFailed,
}

/// 仅供展示和留痕的进程观测值，不持有目录、凭证或项目输入。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Execution {
    /// 观测到的终止原因。
    pub outcome: Outcome,
    /// 包含资源准备与回收的单调时钟耗时，单位为毫秒。
    pub elapsed_ms: u64,
    /// 有限长度的标准错误，不可读取时为空值。
    pub stderr: Option<String>,
}

/// 验证内置协议与时限，避免不兼容模板启动无界任务。
fn parse_probe(source: &str) -> Option<Probe> {
    let probe: Probe = serde_json::from_str(source).ok()?;
    (probe.schema_version == 1 && (1..=30_000).contains(&probe.timeout_ms)).then_some(probe)
}

/// 在桌面事件循环启动前检查专用入口。普通启动返回空值，子进程返回应传给系统的退出码。
/// 样例保留两秒取消窗口，父进程消失时也会自行结束。
pub fn probe_entry() -> Option<i32> {
    if !env::args_os().skip(1).eq([PROBE_ARG]) {
        return None;
    }
    let Some(probe) = parse_probe(include_str!("probe.json")) else {
        return Some(1);
    };
    thread::sleep(Duration::from_secs(2));
    match probe.executor {
        Validator::SingleLine if probe.input.contains(['\n', '\r']) => {
            eprintln!("待办内容不能包含换行符。");
            Some(2)
        }
        Validator::SingleLine => Some(0),
    }
}

/// 直接转换系统退出状态，信号不按 Shell 的约定转换为虚拟退出码。
fn classify(status: ExitStatus) -> Outcome {
    if let Some(code) = status.code() {
        return Outcome::Exited { code };
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return Outcome::Signaled { signal };
        }
    }
    Outcome::WaitFailed
}

/// 无法确认停止时保留异常状态，防止将结果当作已取消。
fn stop(tree: &mut Tree, reason: Outcome) -> Outcome {
    if tree.stop().is_ok() {
        reason
    } else {
        Outcome::WaitFailed
    }
}

/// 等待已启动的子进程。自然结束优先于迟到的取消，异常时仍尝试回收。
fn observe(child: &mut Tree, cancel: &AtomicBool, timeout: Duration) -> Outcome {
    let started = Instant::now();
    loop {
        match child.child.try_wait() {
            Ok(Some(status)) => return stop(child, classify(status)),
            Err(_) => return stop(child, Outcome::WaitFailed),
            Ok(None) => {}
        }
        if cancel.load(Ordering::Acquire) {
            return stop(child, Outcome::Cancelled);
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return stop(child, Outcome::TimedOut);
        }
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

/// 子进程结束后从头读取有限的诊断文本，非法 UTF-8 以替代字符显示。
fn diagnostic(mut file: File) -> Option<String> {
    file.rewind().ok()?;
    let mut bytes = Vec::new();
    file.take(STDERR_LIMIT).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).trim_end().to_owned())
}

/// 隔离执行目录和标准流。仅模块内部传入已清空环境的本机程序与固定参数。
///
/// # Errors
///
/// 临时目录、文件句柄或操作系统启动失败时返回原始错误，外层不向界面泄露路径。
fn launch(
    command: &mut Command,
    cancel: &AtomicBool,
    timeout: Duration,
) -> io::Result<(Outcome, Option<String>)> {
    let work = Plan {
        id: 1,
        required: Permission::Local,
        isolated: false,
        inputs: vec![],
    }
    .authorize(Permission::Local)?
    .prepare()?;
    // 测试用例通过环境选择退出值，生产程序只传入编译时固定参数。
    #[cfg(test)]
    let fixture = command
        .get_envs()
        .find(|(k, _)| *k == "SPECPILOT_TEST_CHILD")
        .and_then(|(_, v)| v.map(|s| s.to_owned()));
    work.configure(command);
    #[cfg(test)]
    if let Some(value) = fixture {
        command.env("SPECPILOT_TEST_CHILD", value);
    }
    let stderr = tempfile::tempfile()?;
    if cancel.load(Ordering::Acquire) {
        return Ok((Outcome::Cancelled, None));
    }
    let mut child = Tree::spawn(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr.try_clone()?),
    )?;
    let outcome = observe(&mut child, cancel, timeout);
    Ok((outcome, diagnostic(stderr)))
}

/// 启动当前应用内置的固定节点，阻塞至观测结束。宿主须先接入 [probe_entry]，
/// 并在后台线程调用此入口。每次运行传入独立的取消标志，禁止从页面接收命令。
pub fn execute_probe(cancel: &AtomicBool) -> Execution {
    let start = Instant::now();
    let result = if cancel.load(Ordering::Acquire) {
        (Outcome::Cancelled, None)
    } else if let (Some(probe), Ok(path)) =
        (parse_probe(include_str!("probe.json")), env::current_exe())
    {
        launch(
            Command::new(path).env_clear().arg(PROBE_ARG),
            cancel,
            Duration::from_millis(probe.timeout_ms),
        )
        .unwrap_or((Outcome::StartFailed, None))
    } else {
        (Outcome::StartFailed, None)
    };
    Execution {
        outcome: result.0,
        elapsed_ms: start.elapsed().as_millis() as u64,
        stderr: result.1,
    }
}

#[cfg(test)]
mod tests;
