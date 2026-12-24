//! Codex 连接、固定验证及用户单轮文本任务。没有任意命令入口，标准错误与宿主私有配置均不转发。
use crate::{
    tree::Tree,
    workspace::{Permission, Plan, Workspace},
};
use serde::Serialize;
use specpilot_agent::{codex::Codex, Adapter, Event, Status};
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// 最大单行字节数，整次连接还限制总流量。
const LINE_LIMIT: usize = 256 * 1024;
/// 固定的模型探测消息，须与原生授权框一致。
pub const PROMPT: &str = "仅回复 SpecPilot OK，不调用工具。";

/// 不记录原始响应，输出只用于当次窗口展示。
#[derive(Serialize, Debug)]
pub struct CodexReport {
    /// CLI 报告的版本。
    pub version: String,
    /// 合并进程退出后的协议结果。
    pub status: Status,
    /// 仅显示已验证的固定回复，防止转发任意服务内容。
    pub output: bool,
}

impl CodexReport {
    /// 仅接受经过协议和进程终态校验的完整结果，取消或拒绝均不可交接。
    pub fn completed(&self) -> bool {
        self.status == Status::Completed
    }
}

/// 已解析的本机原生入口。页面不能构造该类型。
pub struct Installation(PathBuf);
impl Installation {
    /// 解析绝对 PATH 目录和官方 npm 包对应的原生二进制，不执行脚本包装层。
    pub fn locate() -> Option<Self> {
        let dirs = env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect::<Vec<_>>();
        #[cfg(target_os = "macos")]
        let dirs = dirs
            .into_iter()
            .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from))
            .collect::<Vec<_>>();
        for dir in dirs.iter().filter(|d| d.is_absolute()) {
            let name = if cfg!(windows) { "codex.exe" } else { "codex" };
            let path = dir.join(name);
            if let Ok(path) = path.canonicalize() {
                if path.is_file() && path.file_name().is_some_and(|s| s == name) {
                    return Some(Self(path));
                }
            }
            let platform = if cfg!(target_os = "macos") {
                "darwin"
            } else if cfg!(windows) {
                "win32"
            } else {
                "linux"
            };
            let arch = if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "x64"
            };
            let suffix = if cfg!(target_os = "macos") {
                "apple-darwin"
            } else if cfg!(windows) {
                "pc-windows-msvc"
            } else {
                "unknown-linux-musl"
            };
            let package = if cfg!(windows) {
                dir.join("node_modules/@openai/codex")
            } else {
                dir.join("../lib/node_modules/@openai/codex")
            };
            let vendor = package.join(format!(
                "node_modules/@openai/codex-{platform}-{arch}/vendor/{}-{suffix}",
                env::consts::ARCH
            ));
            for folder in ["bin", "codex"] {
                if let Ok(path) = vendor.join(folder).join(name).canonicalize() {
                    if path.is_file() {
                        return Some(Self(path));
                    }
                }
            }
        }
        None
    }
    /// 只用于原生授权框显示将要运行的真实位置。
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// 每次启动全新工作区，模型验证须有受限环境凭证且经过原生确认。
    ///
    /// # Errors
    /// 缺少凭证、未确认停止或协议失败时返回脱敏原因。
    pub fn check(
        &self,
        id: u64,
        model: bool,
        cancel: &AtomicBool,
    ) -> Result<CodexReport, &'static str> {
        self.execute(id, model.then(|| PROMPT.to_string()), cancel, |_| true)
    }

    /// 发送一次用户已授权的任务，按协议次序交付文本。回调返回假立即清理进程。
    ///
    /// # Errors
    /// 空输入、超长、断开、服务调用失败或工具请求均中止。
    pub fn stream(
        &self,
        id: u64,
        prompt: String,
        cancel: &AtomicBool,
        emit: impl FnMut(&str) -> bool,
    ) -> Result<CodexReport, &'static str> {
        if prompt.trim().is_empty() || prompt.len() > 8192 {
            return Err("任务内容为空或超限。");
        }
        self.execute(id, Some(prompt), cancel, emit)
    }

    /// 为本轮创建独立的只读会话，固定调用参数和提供商。
    ///
    /// # Errors
    /// 若缺少模型权限、凭据或无法建立会话则中止。
    fn execute(
        &self,
        id: u64,
        prompt: Option<String>,
        cancel: &AtomicBool,
        emit: impl FnMut(&str) -> bool,
    ) -> Result<CodexReport, &'static str> {
        let model = prompt.is_some();
        let required = if model {
            Permission::Model
        } else {
            Permission::Local
        };
        let work = Plan {
            id,
            required,
            isolated: false,
            inputs: vec![],
        }
        .authorize(required)
        .and_then(|g| g.prepare())
        .map_err(|_| "无法准备临时工作区。")?;
        let mut cmd = Command::new(&self.0);
        work.configure(&mut cmd);
        cmd.args([
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            "analytics.enabled=false",
            "-c",
            "web_search=\"disabled\"",
            "-c",
            "features.shell_tool=false",
            "-c",
            "shell_environment_policy.inherit=\"none\"",
        ])
        .env("CODEX_HOME", work.root.path());
        if model {
            let key = env::var_os("OPENAI_API_KEY")
                .filter(|v| !v.is_empty())
                .ok_or("应用没有 OPENAI_API_KEY，未启动模型验证。")?;
            cmd.env("OPENAI_API_KEY",key).args(["-c","model_provider=\"specpilot\"","-c","model_providers.specpilot={name=\"OpenAI\",base_url=\"https://api.openai.com/v1\",env_key=\"OPENAI_API_KEY\",wire_api=\"responses\"}"]);
        }
        run(&work, cmd, prompt, cancel, emit)
    }
}

/// 分行读取，单帧 256 KiB，总量 2 MiB，队列只保留四帧，避免无界分配。
pub(crate) fn read_frames(reader: impl Read, tx: mpsc::SyncSender<io::Result<Vec<u8>>>) {
    let mut input = BufReader::new(reader.take(2 * 1024 * 1024));
    loop {
        let mut line = Vec::new();
        let n = (&mut input)
            .take(LINE_LIMIT as u64 + 1)
            .read_until(b'\n', &mut line);
        if matches!(n, Ok(0)) {
            break;
        }
        if n.is_err() || line.len() > LINE_LIMIT || !line.ends_with(b"\n") {
            let _ = tx.send(Err(io::ErrorKind::InvalidData.into()));
            break;
        }
        if tx.send(Ok(line)).is_err() {
            break;
        }
    }
}

/// 轮询取消和超时，不在主线程同步读取子进程。所有出错分支由 Tree 收尾。
///
/// # Errors
/// 通信故障、时限到达或清理失败返回可展示的提示，不回显原始日志。
fn run(
    _work: &Workspace,
    mut cmd: Command,
    prompt: Option<String>,
    cancel: &AtomicBool,
    mut emit: impl FnMut(&str) -> bool,
) -> Result<CodexReport, &'static str> {
    if cancel.load(Ordering::Acquire) {
        return Err("已取消。");
    }
    let mut tree = Tree::spawn(
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .map_err(|_| "无法启动 Codex。")?;
    let mut stdin = tree.child.stdin.take().ok_or("无法写入 Codex。")?;
    let stdout = tree.child.stdout.take().ok_or("无法读取 Codex。")?;
    let (tx, rx) = mpsc::sync_channel(4);
    thread::spawn(move || read_frames(stdout, tx));
    let model = prompt.is_some();
    let mut agent = Codex::new(prompt);
    let mut step = agent.start().map_err(|_| "初始化失败。")?;
    let mut reply = String::new();
    let deadline = Instant::now() + Duration::from_secs(if model { 60 } else { 15 });
    loop {
        if cancel.load(Ordering::Acquire) && step.end.is_none() {
            step = agent.cancel()
        }
        if Instant::now() >= deadline {
            return Err("Codex 响应超时。");
        }
        for frame in step.send.drain(..) {
            writeln!(stdin, "{frame}").map_err(|_| "Codex 连接中断。")?;
        }
        for event in step.events.drain(..) {
            match event {
                Event::Text(s) if reply.len() + s.len() <= 65536 => {
                    if !emit(&s) {
                        return Err("输出通道已关闭。");
                    }
                    reply.push_str(&s)
                }
                Event::Text(_) | Event::Tool => return Err("本次任务不允许工具或超长输出。"),
                _ => {}
            }
        }
        if step.end.is_some() {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(Ok(line)) => {
                step = agent
                    .receive(serde_json::from_slice(&line).map_err(|_| "Codex 返回非法 JSON。")?)
                    .map_err(|_| "Codex 响应不符合只读协议或服务调用失败。")?
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => return Err("Codex 消息缺失或超过限制。"),
        }
    }
    drop(stdin);
    drop(rx);
    let grace = Instant::now() + Duration::from_secs(2);
    let success = loop {
        if let Some(exit) = tree.child.try_wait().map_err(|_| "无法确认退出状态。")? {
            break exit.success();
        }
        if Instant::now() >= grace {
            break false;
        }
        thread::sleep(Duration::from_millis(10))
    };
    tree.stop().map_err(|_| "无法确认进程组已停止。")?;
    let status = agent.finish(success).map_err(|_| "Codex 未正常退出。")?;
    Ok(CodexReport {
        version: agent.version,
        status,
        output: reply.trim() == "SpecPilot OK",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 使用本机回环 Responses 服务验证真实 CLI 的文本增量，不读取用户令牌或访问模型。
    #[test]
    fn local_stream() {
        if env::var_os("SPECPILOT_CODEX_TEST").is_none() {
            return;
        }
        roundtrip(1, "本机回复")
    }

    /// 在两个真实临时目录分别连接本机测试服务。不同输出用于检测会话交叉和环境串用。
    #[test]
    fn concurrent_local_streams() {
        if env::var_os("SPECPILOT_CODEX_TEST").is_none() {
            return;
        }
        let first = thread::spawn(|| roundtrip(2, "独立回复甲"));
        let second = thread::spawn(|| roundtrip(3, "独立回复乙"));
        first.join().unwrap();
        second.join().unwrap();
    }

    /// 为给定编号分配独立的回环端口和临时目录，核对真实 CLI 只收到当前测试服务的正文。
    fn roundtrip(id: u64, reply: &'static str) {
        use serde_json::json;
        use std::net::TcpListener;
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let responder = thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut size = 0;
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(length) = line.to_lowercase().strip_prefix("content-length:") {
                    size = length.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; size];
            reader.read_exact(&mut body).unwrap();
            let item = json!({"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":reply,"annotations":[]}],"status":"completed"});
            let events = [
                json!({"type":"response.created","response":{"id":"resp1","status":"in_progress"}}),
                json!({"type":"response.output_item.added","output_index":0,"item":{"id":"msg_1","type":"message","role":"assistant","content":[],"status":"in_progress"}}),
                json!({"type":"response.output_text.delta","item_id":"msg_1","output_index":0,"content_index":0,"delta":reply}),
                json!({"type":"response.output_item.done","output_index":0,"item":item}),
                json!({"type":"response.completed","response":{"id":"resp1","status":"completed","output":[item]}}),
            ];
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            for event in events {
                write!(
                    socket,
                    "event: {}\ndata: {event}\n\n",
                    event["type"].as_str().unwrap()
                )
                .unwrap();
            }
        });
        let work = Plan {
            id,
            required: Permission::Model,
            isolated: false,
            inputs: vec![],
        }
        .authorize(Permission::Model)
        .unwrap()
        .prepare()
        .unwrap();
        let mut cmd = Command::new(Installation::locate().unwrap().path());
        work.configure(&mut cmd);
        cmd.env("CODEX_HOME",work.root.path()).env("OPENAI_API_KEY","local-test").args(["app-server","--listen","stdio://","-c","analytics.enabled=false","-c","features.shell_tool=false","-c","web_search=\"disabled\"","-c","model_provider=\"specpilot\"","-c",&format!("model_providers.specpilot={{name=\"OpenAI\",base_url=\"http://{address}/v1\",env_key=\"OPENAI_API_KEY\",wire_api=\"responses\"}}")]);
        let mut output = String::new();
        let report = run(
            &work,
            cmd,
            Some("仅回复测试文本".into()),
            &AtomicBool::new(false),
            |text| {
                output.push_str(text);
                true
            },
        )
        .unwrap();
        responder.join().unwrap();
        assert_eq!(output, reply);
        assert_eq!(report.status, Status::Completed);
    }
    /// 超长帧不截成合法消息，损坏的末尾不被签收。
    #[test]
    fn reject_oversize() {
        for data in [vec![b'x'; LINE_LIMIT + 1], b"{}".to_vec()] {
            let (tx, rx) = mpsc::sync_channel(1);
            read_frames(data.as_slice(), tx);
            assert!(rx.recv().unwrap().is_err());
        }
    }
    /// 开发机显式启用的本地握手，不传凭证或模型请求。
    #[test]
    fn installed_handshake() {
        if env::var_os("SPECPILOT_CODEX_TEST").is_none() {
            return;
        }
        let result = Installation::locate()
            .unwrap()
            .check(1, false, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(result.status, Status::Completed);
        assert!(!result.version.is_empty());
        assert!(!result.output);
    }
}
