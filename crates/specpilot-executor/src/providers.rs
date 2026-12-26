//! 原生 CLI 定位和单次执行。复用 Codex 的工作区、进程组、时限和有界读帧，禁止通过 Shell 启动包装脚本。
use crate::{
    codex::{self, read_frames, CodexReport, Expiry, FrameError, Watchdog, PROMPT},
    tree::Tree,
    workspace::{Permission, Plan},
    Provider,
};
use specpilot_agent::{stream::JsonStream, Status};
use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

/// 授权前固定程序与可选的 Node 入口。
pub struct Installation {
    /// 选中的协议。
    provider: Provider,
    /// 实际启动的完整路径。
    program: PathBuf,
    /// 仅 Gemini 的官方 npm 包使用。
    script: Option<PathBuf>,
    /// 既有双向协议使用专用握手。
    codex: Option<codex::Installation>,
}

/// 查找可信 PATH 下的程序或固定包入口，忽略相对目录。
fn locate(names: &[&str]) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs = env::split_paths(&path);
    #[cfg(target_os = "macos")]
    let dirs = dirs.chain(
        ["/opt/homebrew/bin", "/usr/local/bin", "~/.local/bin"]
            .into_iter()
            .filter_map(|p| {
                if p.starts_with('~') {
                    env::var_os("HOME").map(|v| PathBuf::from(v).join(".local/bin"))
                } else {
                    Some(p.into())
                }
            }),
    );
    for dir in dirs.filter(|d| d.is_absolute()) {
        for name in names {
            if let Ok(file) = dir.join(name).canonicalize() {
                if file.is_file()
                    && (file.ends_with("gemini-cli/bundle/gemini.js")
                        || file.ends_with("gemini-cli/dist/index.js")
                        || file.file_name().is_some_and(|p| {
                            p == *name || (*name == "claude" && p == "claude.exe")
                        })
                        || (*name == "claude"
                            && file
                                .parent()
                                .is_some_and(|p| p.ends_with("claude/versions"))))
                {
                    return Some(file);
                }
            }
        }
    }
    None
}

impl Installation {
    /// 仅解析所选程序。缺失任何必需入口时禁止静默降级。
    ///
    /// # Errors
    /// 返回可直接显示的安装提示。
    pub fn find(provider: Provider) -> Result<Self, String> {
        let mut script = None;
        let mut codex = None;
        let program = match provider {
            Provider::Codex => {
                let engine = codex::Installation::locate().ok_or("未发现 Codex 原生程序。")?;
                let file = engine.path().to_owned();
                codex = Some(engine);
                file
            }
            Provider::Claude => locate(if cfg!(windows) {
                &["claude.exe"]
            } else {
                &["claude"]
            })
            .ok_or("未发现 Claude Code 原生程序，请检查 PATH。")?,
            Provider::Gemini => {
                script = Some(
                    locate(&[
                        "gemini",
                        "node_modules/@google/gemini-cli/bundle/gemini.js",
                        "node_modules/@google/gemini-cli/dist/index.js",
                    ])
                    .filter(|p| {
                        p.ends_with("gemini-cli/bundle/gemini.js")
                            || p.ends_with("gemini-cli/dist/index.js")
                    })
                    .ok_or("未发现 Gemini CLI 官方 npm 入口，请检查 PATH。")?,
                );
                locate(if cfg!(windows) {
                    &["node.exe"]
                } else {
                    &["node"]
                })
                .ok_or("Gemini CLI 需要 Node.js。")?
            }
        };
        Ok(Self {
            provider,
            program,
            script,
            codex,
        })
    }
    /// 原生授权展示解释器及脚本的最终位置。
    pub fn description(&self) -> String {
        let mut label = format!("{} · {}", self.provider.name(), self.program.display());
        if let Some(path) = &self.script {
            label.push_str(&format!("\n{}", path.display()))
        }
        label
    }
    /// 发起本机检查或固定测试，二者的凭据范围互斥。
    ///
    /// # Errors
    /// 未安装、环境或进程异常均拒绝成功。
    pub fn check(
        &self,
        id: u64,
        model: bool,
        cancel: &AtomicBool,
    ) -> Result<CodexReport, &'static str> {
        if let Some(cli) = &self.codex {
            return cli.check(id, model, cancel);
        }
        self.execute(id, model.then_some(PROMPT), cancel, |_| true)
    }
    /// 分发已授权文本，回调拒收时终止。
    ///
    /// # Errors
    /// 无效输入、程序故障或协议失败不交接。
    pub fn stream(
        &self,
        id: u64,
        prompt: String,
        cancel: &AtomicBool,
        emit: impl FnMut(&str) -> bool,
    ) -> Result<CodexReport, &'static str> {
        if prompt.trim().is_empty() || prompt.len() > 8192 || prompt.contains('\0') {
            return Err("任务无效。");
        }
        if let Some(cli) = &self.codex {
            return cli.stream(id, prompt, cancel, emit);
        }
        self.execute(id, Some(&prompt), cancel, emit)
    }
    /// 先无凭据读取版本，再按确认范围新建模型进程。临时配置不进入项目。
    ///
    /// # Errors
    /// 缺失凭据、启动或协议异常时返回脱敏提示。
    fn execute(
        &self,
        id: u64,
        prompt: Option<&str>,
        cancel: &AtomicBool,
        emit: impl FnMut(&str) -> bool,
    ) -> Result<CodexReport, &'static str> {
        let required = if prompt.is_some() {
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
        .map_err(|_| "无法准备工作目录。")?;
        let root = work.root.path();
        // 只信任刚创建的空目录，未传入项目路径，禁用自动更新和工具。
        let command = || {
            let mut cmd = Command::new(&self.program);
            work.configure(&mut cmd);
            if let Some(script) = &self.script {
                cmd.arg(script)
                    .env("GEMINI_CLI_DISABLE_AUTO_UPDATE", "true");
            } else {
                cmd.env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
            }
            cmd
        };
        let version = collect(
            command().arg("--version"),
            self.provider,
            None,
            cancel,
            |_| true,
        )?;
        let mut output = false;
        if let Some(text) = prompt {
            let mut cmd = command();
            let key = self.provider.key();
            cmd.env(
                key,
                env::var_os(key)
                    .filter(|v| !v.is_empty())
                    .ok_or("应用缺少所选执行器的 API Key。")?,
            );
            if self.provider == Provider::Claude {
                cmd.args([
                    "-p",
                    "--bare",
                    "--tools",
                    "",
                    "--disable-slash-commands",
                    "--strict-mcp-config",
                    "--no-session-persistence",
                    "--verbose",
                    "--output-format",
                    "stream-json",
                    "--include-partial-messages",
                ]);
            } else {
                let dir = root.join(".gemini");
                let policy = root.join("deny.toml");
                fs::create_dir_all(&dir).and_then(|_|fs::write(dir.join("settings.json"),r#"{"security":{"auth":{"selectedType":"gemini-api-key"}},"tools":{"core":["__none__"]},"general":{"enableAutoUpdate":false,"enableAutoUpdateNotification":false}}"#)).and_then(|_|fs::write(&policy,"[[rule]]\ntoolName = \"*\"\ndecision = \"deny\"\npriority = 999\n")).map_err(|_|"无法限制工具权限。")?;
                cmd.args([
                    "--prompt",
                    "禁止使用工具。",
                    "--output-format",
                    "stream-json",
                    "--skip-trust",
                    "--admin-policy",
                ])
                .arg(policy);
            }
            output = collect(&mut cmd, self.provider, Some(text), cancel, emit)?.trim()
                == "SpecPilot OK";
        }
        Ok(CodexReport {
            version,
            output,
            status: Status::Completed,
        })
    }
}

/// 后台读写避免管道阻塞取消。即使收到结果仍继续检查尾帧和真实退出码。
///
/// # Errors
/// 取消、超时、输出超限、异常退出与协议错误均触发整组清理。
fn collect(
    cmd: &mut Command,
    provider: Provider,
    prompt: Option<&str>,
    cancel: &AtomicBool,
    mut emit: impl FnMut(&str) -> bool,
) -> Result<String, &'static str> {
    if cancel.load(Ordering::Acquire) {
        return Err("已取消。");
    }
    let mut tree = Tree::spawn(
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .map_err(|_| "无法启动执行器。")?;
    let stdout = tree.child.stdout.take().ok_or("无法读取输出。")?;
    let mut stdin = tree.child.stdin.take().ok_or("无法发送任务。")?;
    let payload = prompt.unwrap_or_default().to_owned();
    let writer = thread::spawn(move || stdin.write_all(payload.as_bytes()));
    let (tx, rx) = mpsc::sync_channel(4);
    thread::spawn(move || read_frames(stdout, tx));
    let mut watchdog = Watchdog::new(prompt.is_some());
    let mut parser = JsonStream::new(provider);
    let mut version = None;
    let success = loop {
        if cancel.load(Ordering::Acquire) {
            return Err("已取消。");
        }
        if let Some(expiry) = watchdog.expired() {
            return Err(match expiry {
                Expiry::Idle => "执行器响应超时。",
                Expiry::Total => "执行器本轮超过最长运行时间（30 分钟），已停止。",
            });
        }
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(Ok(line)) if prompt.is_some() => {
                watchdog.feed();
                let frame = serde_json::from_slice(&line).map_err(|_| "执行器返回非法消息。")?;
                if let Some(chunk) = parser
                    .receive(&frame)
                    .map_err(|_| "模型失败或响应不符合纯文本协议。")?
                {
                    if !emit(chunk) {
                        return Err("输出通道已关闭。");
                    }
                }
            }
            Ok(Ok(line)) if version.is_none() => {
                watchdog.feed();
                version = std::str::from_utf8(&line)
                    .ok()
                    .and_then(|s| s.split_whitespace().next())
                    .filter(|v| {
                        v.len() < 64
                            && v.starts_with(|c: char| c.is_ascii_digit())
                            && v.chars()
                                .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
                    })
                    .map(String::from);
                if version.is_none() {
                    return Err("无法识别 CLI 版本。");
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(exit) = tree.child.try_wait().map_err(|_| "无法确认退出状态。")?
                {
                    break exit.success();
                }
                thread::sleep(Duration::from_millis(10));
            }
            Ok(Ok(_)) => return Err("执行器输出异常或超限。"),
            Ok(Err(FrameError::Oversize)) => {
                return Err("执行器单条消息超过 256 KiB，已停止读取。")
            }
            Ok(Err(FrameError::Exhausted)) => return Err("执行器本次输出超过总量上限。"),
            Ok(Err(FrameError::Truncated)) => return Err("执行器输出在读取时中断。"),
        }
    };
    tree.stop().map_err(|_| "无法确认进程已停止。")?;
    if !success || !matches!(writer.join(), Ok(Ok(()))) || cancel.load(Ordering::Acquire) {
        return Err("进程未正常完成。");
    }
    if prompt.is_some() {
        parser.finish(success).map_err(|_| "缺少模型终态。")
    } else {
        version.ok_or("未收到版本。")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 显式开启时只运行本机版本检查，不需要令牌。
    #[test]
    fn installed_versions() {
        if env::var_os("SPECPILOT_OTHER_TEST").is_none() {
            return;
        }
        for provider in [Provider::Claude, Provider::Gemini] {
            let cli = Installation::find(provider).unwrap();
            let report = cli.check(1, false, &AtomicBool::new(false)).unwrap();
            assert!(!report.version.is_empty());
            assert!(cli.check(1, false, &AtomicBool::new(true)).is_err());
        }
    }
}
