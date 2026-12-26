//! 原生 CLI 定位和单次执行。复用 Codex 的工作区、进程组、时限和有界读帧，禁止通过 Shell 启动包装脚本。
use crate::{
    codex::{self, check_prompt, read_frames, CodexReport, Expiry, FrameError, Watchdog, PROMPT},
    tree::Tree,
    workspace::{Permission, Plan, Workspace},
    Provider,
};
use specpilot_agent::{stream::JsonStream, Status};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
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
    /// Gemini 与 DeepSeek Harness 的官方 npm 包入口，经 `program` 指向的 Node 解释执行。
    script: Option<PathBuf>,
    /// 既有双向协议使用专用握手。
    codex: Option<codex::Installation>,
}

/// 官方 npm 包内固定入口或原生程序的相对路径。npm 全局目录在 PATH 上时按这些位置探测，
/// 不接受同目录下的 `.cmd` 与 shell 包装脚本。
const PACKAGE_ENTRIES: [&str; 4] = [
    "gemini-cli/bundle/gemini.js",
    "gemini-cli/dist/index.js",
    "@anthropic-ai/claude-code/bin/claude.exe",
    "@deepseek-ai/dsh/lib/bin.js",
];

/// 叠加在 DeepSeek Harness 的 headless profile 之后要关闭的条目：dsh-base 暴露给模型的全部工具，
/// 以及自动生成会话标题（否则每轮多一次模型调用）。补丁层在 profile 之后应用、同一条目后写者胜出；
/// 正文只由模型生成，不执行任何工具，流内出现工具调用时解析层立即拒绝。
const HARNESS_DISABLED: [&str; 15] = [
    "tool-bash",
    "tool-pwsh",
    "tool-jobs",
    "tool-fs",
    "tool-fs-search",
    "tool-skill",
    "tool-agent-team",
    "tool-subagent-control",
    "tool-subagent",
    "tool-subagent-fork",
    "tool-workflow",
    "tool-todo",
    "tool-goal",
    "tool-web",
    "session-title-llm",
];

/// 生成写入一次性目录的补丁内容：每个条目一条 `disabled: true`，固定用 LF 换行，不随源码行尾变化。
fn harness_patch() -> String {
    HARNESS_DISABLED
        .iter()
        .map(|id| format!("- id: {id}\n  disabled: true\n"))
        .collect()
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
                    && (PACKAGE_ENTRIES.iter().any(|entry| file.ends_with(entry))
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
                // npm 安装把原生程序放在包内；原生安装器则直接把 claude.exe 放进 PATH 目录。
                &[
                    "claude.exe",
                    "node_modules/@anthropic-ai/claude-code/bin/claude.exe",
                ]
            } else {
                &["claude"]
            })
            .ok_or("未发现 Claude Code 原生程序，请检查 PATH。")?,
            Provider::Gemini => {
                // 先找官方包的入口脚本，再退回同名程序：npm 目录下的 shell 包装脚本不在允许之列，
                // 入口直接交给 Node 运行，Windows 下的 npm 安装因此也能识别。
                script = Some(
                    locate(&[
                        "node_modules/@google/gemini-cli/bundle/gemini.js",
                        "node_modules/@google/gemini-cli/dist/index.js",
                        "gemini",
                    ])
                    .ok_or("未发现 Gemini CLI 官方 npm 入口，请检查 PATH。")?,
                );
                locate(if cfg!(windows) {
                    &["node.exe"]
                } else {
                    &["node"]
                })
                .ok_or("Gemini CLI 需要 Node.js。")?
            }
            Provider::DeepSeek => {
                script = Some(
                    locate(&["node_modules/@deepseek-ai/dsh/lib/bin.js"])
                        .ok_or("未发现 DeepSeek Harness 官方 npm 入口，请检查 PATH。")?,
                );
                locate(if cfg!(windows) {
                    &["node.exe"]
                } else {
                    &["node"]
                })
                .ok_or("DeepSeek Harness 需要 Node.js。")?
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
        check_prompt(&prompt)?;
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
        let version = collect(
            self.base_command(&work).arg("--version"),
            self.provider,
            None,
            cancel,
            |_| true,
        )?;
        let mut output = false;
        if let Some(text) = prompt {
            let mut cmd = self.base_command(&work);
            for (name, value) in credentials(self.provider)? {
                cmd.env(name, value);
            }
            self.restrict(&mut cmd, root)?;
            output = collect(&mut cmd, self.provider, Some(text), cancel, emit)?.trim()
                == "SpecPilot OK";
        }
        Ok(CodexReport {
            version,
            output,
            status: Status::Completed,
        })
    }
    /// 重建一次性目录内的子进程：固定程序与 Node 入口，再按执行器关闭自动更新或隔离主目录。
    fn base_command(&self, work: &Workspace) -> Command {
        let mut cmd = Command::new(&self.program);
        work.configure(&mut cmd);
        if let Some(script) = &self.script {
            cmd.arg(script);
        }
        match self.provider {
            Provider::Gemini => {
                cmd.env("GEMINI_CLI_DISABLE_AUTO_UPDATE", "true");
            }
            Provider::DeepSeek => {
                // 主目录落在一次性目录内：dsh 在其中自动初始化 headless profile，
                // 不读取用户自己的 profile、插件、凭据文件与会话。
                cmd.env("DSH_HOME", work.root.path().join(".dsh"));
            }
            _ => {
                cmd.env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
            }
        }
        cmd
    }
    /// 为模型轮次补上各执行器的固定参数：关闭工具与会话持久化，正文另经标准输入送入。
    ///
    /// # Errors
    /// Gemini 与 DeepSeek Harness 需要先写入限制工具的配置，写入失败时拒绝启动。
    fn restrict(&self, cmd: &mut Command, root: &Path) -> Result<(), &'static str> {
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
        } else if self.provider == Provider::Gemini {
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
        } else {
            // 工具经叠加补丁关闭；正文取自流内的终态事件，任务仍由标准输入送入。
            let patch = root.join("no-tools.yml");
            fs::write(&patch, harness_patch()).map_err(|_| "无法限制工具权限。")?;
            cmd.args(["--profile", "headless", "--patch"])
                .arg(&patch)
                .args(["--json", "-"]);
        }
        Ok(())
    }
}

/// 注入一次性模型进程的一组环境变量：名称与取值。
type Variables = Vec<(String, String)>;

/// 解析本轮注入模型进程的环境变量：宿主显式密钥优先，缺失时只读复用本机 CLI 或 CC Switch 写入的当前供应商。
///
/// 与 Codex 同一边界：读取发生在 `Workspace::configure` 清空命令环境之前，读的是宿主真实配置目录，
/// 只提取令牌、端点与模型名。子进程仍运行在一次性目录内，不加载用户的插件、历史与会话。
///
/// # Errors
/// 没有任何可用凭据，或配置文件无法定位、不可读、格式非法时，返回可直接展示的脱敏提示。
fn credentials(provider: Provider) -> Result<Variables, &'static str> {
    let key = provider.key();
    if let Some(value) = env::var_os(key).filter(|v| !v.is_empty()) {
        return Ok(vec![(key.to_owned(), value.to_string_lossy().into_owned())]);
    }
    let missing = match provider {
        Provider::Codex => "Codex 使用专用握手，不应走到这里。",
        Provider::Claude => {
            "未设置 ANTHROPIC_API_KEY，也未在 Claude Code / CC Switch 中配置供应商密钥。"
        }
        Provider::Gemini => {
            "未设置 GEMINI_API_KEY，也未在 Gemini CLI / CC Switch 中配置供应商密钥。"
        }
        Provider::DeepSeek => "未设置 DEEPSEEK_API_KEY，也未在 DeepSeek Harness 中保存密钥。",
    };
    // Claude Code 与 dsh 允许用环境变量改配置目录；Gemini CLI 固定使用用户主目录下的 .gemini。
    let text = match provider {
        Provider::Claude => host_config(Some("CLAUDE_CONFIG_DIR"), ".claude", "settings.json"),
        Provider::Gemini => host_config(None, ".gemini", ".env"),
        Provider::DeepSeek => host_config(Some("DSH_HOME"), ".dsh", ".credentials.yaml"),
        Provider::Codex => None,
    }
    .ok_or(missing)?;
    match provider {
        Provider::Claude => claude_settings(&text),
        Provider::Gemini => gemini_env(&text),
        Provider::DeepSeek => harness_credentials(&text),
        Provider::Codex => Err(missing),
    }
}

/// 读取宿主真实配置目录里的一个文件：尊重该 CLI 的目录环境变量，否则取用户主目录下的默认目录。
/// 这里读取的是桌面宿主进程环境；子进程被隔离后的主目录不会反向影响本解析。
fn host_config(dir_var: Option<&str>, default_dir: &str, file: &str) -> Option<String> {
    let dir = match dir_var.and_then(env::var_os).filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => {
            let home = if cfg!(windows) {
                env::var_os("USERPROFILE")
            } else {
                env::var_os("HOME")
            }?;
            PathBuf::from(home).join(default_dir)
        }
    };
    fs::read_to_string(dir.join(file)).ok()
}

/// 从 Claude Code 的 `settings.json` 提取 CC Switch 写入的当前供应商。
///
/// 令牌取 `ANTHROPIC_AUTH_TOKEN` 或 `ANTHROPIC_API_KEY` 其一且必填，`ANTHROPIC_BASE_URL` 可选；
/// 模型名只接受 `ANTHROPIC_MODEL`、`ANTHROPIC_SMALL_FAST_MODEL` 与 `ANTHROPIC_DEFAULT_*_MODEL`，
/// 其余键不进入子进程。
///
/// # Errors
/// 没有令牌或 JSON 不合法时返回提示。
fn claude_settings(text: &str) -> Result<Variables, &'static str> {
    const MISSING: &str =
        "未设置 ANTHROPIC_API_KEY，也未在 Claude Code / CC Switch 中配置供应商密钥。";
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "本机 Claude Code 配置 settings.json 无法解析。")?;
    let env = value
        .get("env")
        .and_then(serde_json::Value::as_object)
        .ok_or(MISSING)?;
    let setting = |name: &str| env.get(name)?.as_str().filter(|v| !v.is_empty());
    let mut variables: Variables = ["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"]
        .into_iter()
        .filter_map(|name| setting(name).map(|value| (name.to_owned(), value.to_owned())))
        .collect();
    if variables.is_empty() {
        return Err(MISSING);
    }
    // 两种令牌同时出现时只取第一种，与 Claude Code 自己的优先级一致。
    variables.truncate(1);
    if let Some(base) = setting("ANTHROPIC_BASE_URL") {
        variables.push(("ANTHROPIC_BASE_URL".to_owned(), base.to_owned()));
    }
    let mut models: Variables = env
        .iter()
        .filter(|(name, _)| {
            matches!(
                name.as_str(),
                "ANTHROPIC_MODEL" | "ANTHROPIC_SMALL_FAST_MODEL"
            ) || (name.starts_with("ANTHROPIC_DEFAULT_") && name.ends_with("_MODEL"))
        })
        .filter_map(|(name, value)| {
            value
                .as_str()
                .filter(|v| !v.is_empty())
                .map(|v| (name.clone(), v.to_owned()))
        })
        .collect();
    models.sort();
    variables.extend(models);
    Ok(variables)
}

/// 从 Gemini CLI 的 `.env` 提取当前供应商：`GEMINI_API_KEY` 必填，`GOOGLE_GEMINI_BASE_URL` 可选，
/// 引号与 `export` 前缀被去掉，其余行忽略。
///
/// # Errors
/// 没有密钥时返回提示。
fn gemini_env(text: &str) -> Result<Variables, &'static str> {
    const MISSING: &str = "未设置 GEMINI_API_KEY，也未在 Gemini CLI / CC Switch 中配置供应商密钥。";
    let (mut key, mut base) = (None, None);
    for line in text.lines() {
        let line = line.trim().strip_prefix("export ").unwrap_or(line.trim());
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"').trim_matches('\'');
        if value.is_empty() {
            continue;
        }
        match name.trim() {
            "GEMINI_API_KEY" => key = Some(value),
            "GOOGLE_GEMINI_BASE_URL" => base = Some(value),
            _ => {}
        }
    }
    let mut variables = vec![("GEMINI_API_KEY".to_owned(), key.ok_or(MISSING)?.to_owned())];
    if let Some(base) = base {
        variables.push(("GOOGLE_GEMINI_BASE_URL".to_owned(), base.to_owned()));
    }
    Ok(variables)
}

/// 从 DeepSeek Harness 的凭据文件提取 `refs` 下的 `DEEPSEEK_API_KEY`。只识别这一行，不解析其余结构。
///
/// # Errors
/// `refs` 下没有该密钥时返回提示。
fn harness_credentials(text: &str) -> Result<Variables, &'static str> {
    const MISSING: &str = "未设置 DEEPSEEK_API_KEY，也未在 DeepSeek Harness 中保存密钥。";
    let mut refs = false;
    for line in text.lines() {
        if line == "refs:" {
            refs = true;
        } else if refs {
            if !line.starts_with([' ', '\t']) {
                break;
            }
            if let Some(value) = line.trim_start().strip_prefix("DEEPSEEK_API_KEY:") {
                let value = value.trim().trim_matches('"').trim_matches('\'');
                if !value.is_empty() {
                    return Ok(vec![("DEEPSEEK_API_KEY".to_owned(), value.to_owned())]);
                }
            }
        }
    }
    Err(MISSING)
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
    let mut opened = false;
    let success = loop {
        if cancel.load(Ordering::Acquire) {
            return Err("已取消。");
        }
        if let Some(expiry) = watchdog.expired() {
            return Err(match expiry {
                Expiry::Idle => "执行器响应超时。",
                Expiry::Total => "执行器本轮超过最长运行时间（60 分钟），已停止。",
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
                if provider == Provider::DeepSeek && !opened {
                    // Harness 在模型生成期间不输出事件，正文到步骤提交才到达；首帧之后只保留总时长上限。
                    opened = true;
                    watchdog.disable_idle();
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
            Ok(Err(FrameError::Oversize)) => return Err("执行器单条消息超过 1 MiB，已停止读取。"),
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
    use std::sync::Arc;
    /// 补丁逐条关闭已列出的条目，固定使用 LF，不随源码行尾变化。
    #[test]
    fn harness_patch_disables_every_listed_entry() {
        let patch = harness_patch();
        assert_eq!(
            patch.matches("disabled: true").count(),
            HARNESS_DISABLED.len()
        );
        assert!(!patch.contains('\r'));
        for id in HARNESS_DISABLED {
            assert!(patch.contains(&format!("- id: {id}\n")));
        }
    }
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
    /// 同一开关下只做 DeepSeek Harness 的本机版本检查：`dsh --version` 的输出直接成为授权框里的版本号。
    #[test]
    fn harness_version() {
        if env::var_os("SPECPILOT_HARNESS_TEST").is_none() {
            return;
        }
        let cli =
            Installation::find(Provider::DeepSeek).expect("需要已安装 DeepSeek Harness 与 Node.js");
        let report = cli.check(1, false, &AtomicBool::new(false)).unwrap();
        assert!(!report.version.is_empty());
        assert!(cli.check(1, false, &AtomicBool::new(true)).is_err());
    }
    /// 模拟接口讲的协议：Claude Code 与 DeepSeek Harness 用 Anthropic Messages，Gemini CLI 用 Gemini。
    #[derive(Clone, Copy)]
    enum Protocol {
        /// Anthropic Messages 的流式文本。
        Messages,
        /// Gemini 的 `generateContent` 与 `streamGenerateContent`。
        Gemini,
    }

    /// 本机的模型模拟接口：对每个请求回一段文本流，并记录请求体。
    /// `done` 置位后停止监听，线程返回全部请求，用来核对请求次数与工具列表。
    fn model_endpoint(
        protocol: Protocol,
        reply: &'static str,
        done: Arc<AtomicBool>,
    ) -> (
        std::net::SocketAddr,
        thread::JoinHandle<Vec<serde_json::Value>>,
    ) {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        server.set_nonblocking(true).unwrap();
        let responder = thread::spawn(move || {
            let mut requests = Vec::new();
            loop {
                let mut socket = match server.accept() {
                    // Windows 上接受的套接字沿用监听器的非阻塞模式，读取请求体前恢复阻塞。
                    Ok((socket, _)) => {
                        socket.set_nonblocking(false).unwrap();
                        socket
                    }
                    Err(_) if done.load(Ordering::Acquire) => break,
                    Err(_) => {
                        thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                };
                socket
                    .set_read_timeout(Some(Duration::from_secs(60)))
                    .unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let target = line.split_whitespace().nth(1).unwrap_or("");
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
                // GET 没有请求体，记为空值；其余请求解析为 JSON 以便断言。
                requests.push(if body.is_empty() {
                    serde_json::Value::Null
                } else {
                    serde_json::from_slice(&body).unwrap()
                });
                let path = target.split('?').next().unwrap_or("");
                let response = match protocol {
                    Protocol::Messages => messages_stream(reply),
                    Protocol::Gemini if path.ends_with(":generateContent") => {
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"OK\"}]},\"index\":0,\"finishReason\":\"STOP\"}]}".to_owned()
                    }
                    Protocol::Gemini if path.ends_with(":streamGenerateContent") => {
                        gemini_stream(reply)
                    }
                    Protocol::Gemini if path.ends_with("/models") => {
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{\"models\":[{\"name\":\"models/mock\"}]}".to_owned()
                    }
                    Protocol::Gemini => {
                        "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}".to_owned()
                    }
                };
                write!(socket, "{response}").unwrap();
            }
            requests
        });
        (address, responder)
    }

    /// Anthropic Messages 协议的一段文本流响应。
    fn messages_stream(reply: &str) -> String {
        use serde_json::json;
        let events = [
            (
                "message_start",
                json!({"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"mock","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":10,"output_tokens":1}}}),
            ),
            (
                "content_block_start",
                json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            ),
            (
                "content_block_delta",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":reply}}),
            ),
            (
                "content_block_stop",
                json!({"type":"content_block_stop","index":0}),
            ),
            (
                "message_delta",
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":5}}),
            ),
            ("message_stop", json!({"type":"message_stop"})),
        ];
        let mut response = String::from(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        );
        for (event, data) in events {
            response.push_str(&format!("event: {event}\ndata: {data}\n\n"));
        }
        response
    }

    /// Gemini 协议的一段文本流响应：一个文本分片加一个带结束原因的空分片。
    fn gemini_stream(reply: &str) -> String {
        use serde_json::json;
        let chunk = |parts: serde_json::Value, finish: Option<&str>| {
            format!(
                "data: {}\n\n",
                json!({"candidates":[{"content":{"role":"model","parts":parts},"index":0,"finishReason":finish}]})
            )
        };
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{}{}",
            chunk(json!([{"text": reply}]), None),
            chunk(json!([]), Some("STOP"))
        )
    }

    /// 用正式执行的同一套启动逻辑连接本机模拟服务：唯一的差别是接口地址与占位密钥。
    /// 返回执行器发出的全部请求，用来核对工具列表与请求次数。不读取用户令牌，也不访问模型。
    fn round_trip(
        protocol: Protocol,
        provider: Provider,
        base_url: &'static str,
        reply: &'static str,
    ) -> Vec<serde_json::Value> {
        let done = Arc::new(AtomicBool::new(false));
        let (address, responder) = model_endpoint(protocol, reply, done.clone());
        let cli = Installation::find(provider).expect("需要已安装对应的 CLI 与 Node.js");
        let work = Plan {
            id: 9,
            required: Permission::Model,
            isolated: false,
            inputs: vec![],
        }
        .authorize(Permission::Model)
        .unwrap()
        .prepare()
        .unwrap();
        let mut cmd = cli.base_command(&work);
        cli.restrict(&mut cmd, work.root.path()).unwrap();
        cmd.env(provider.key(), "local-test")
            .env(base_url, format!("http://{address}"));
        let text = collect(
            &mut cmd,
            provider,
            Some("只回复一句话。"),
            &AtomicBool::new(false),
            |_| true,
        );
        done.store(true, Ordering::Release);
        assert_eq!(text.unwrap(), reply);
        responder.join().unwrap()
    }

    /// 显式设置 `SPECPILOT_HARNESS_TEST` 时，用本机模拟的模型接口核对真实的 DeepSeek Harness：
    /// 工具补丁下只发出一次不带工具的模型请求，终态正文与模拟回复逐字一致。
    #[test]
    fn harness_round_trip() {
        if env::var_os("SPECPILOT_HARNESS_TEST").is_none() {
            return;
        }
        let requests = round_trip(
            Protocol::Messages,
            Provider::DeepSeek,
            "DEEPSEEK_BASE_URL",
            "需求分析师的第一稿。",
        );
        assert_eq!(
            requests.len(),
            1,
            "自动起标题已关闭，本轮只应有一次模型请求"
        );
        assert_eq!(
            requests[0]["tools"],
            serde_json::json!([]),
            "工具必须全部关闭"
        );
    }

    /// 显式设置 `SPECPILOT_CLAUDE_TEST` 时，用同一模拟接口核对真实的 Claude Code：
    /// 请求不携带工具，增量拼出的正文与终态一致。Windows 下经 npm 包内的原生程序启动。
    #[test]
    fn claude_round_trip() {
        if env::var_os("SPECPILOT_CLAUDE_TEST").is_none() {
            return;
        }
        let requests = round_trip(
            Protocol::Messages,
            Provider::Claude,
            "ANTHROPIC_BASE_URL",
            "架构师的第一稿。",
        );
        assert!(
            requests
                .iter()
                .any(|request| request["tools"] == serde_json::json!([])),
            "工具必须全部关闭"
        );
    }

    /// 显式设置 `SPECPILOT_GEMINI_TEST` 时，用本机模拟的 Gemini 接口核对真实的 Gemini CLI：
    /// 主生成请求不带函数声明，增量与终态一致。Windows 下经官方 npm 入口与 Node 启动。
    #[test]
    fn gemini_round_trip() {
        if env::var_os("SPECPILOT_GEMINI_TEST").is_none() {
            return;
        }
        let requests = round_trip(
            Protocol::Gemini,
            Provider::Gemini,
            "GOOGLE_GEMINI_BASE_URL",
            "开发工程师的第一稿。",
        );
        let main = requests
            .iter()
            .find(|request| request["contents"].is_array())
            .expect("应有一次主生成请求");
        let functions = main["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter(|tool| tool["functionDeclarations"].is_array())
                    .count()
            })
            .unwrap_or(0);
        assert_eq!(functions, 0, "工具必须全部关闭");
    }

    /// CC Switch 给 Claude Code 写入的 env 段：令牌、端点与模型名带出，其余键不进入子进程；
    /// 令牌缺失或文件损坏时给出提示。
    #[test]
    fn claude_settings_pick_cc_switch_provider() {
        let text = r#"{"codemossProviderId":"x","env":{"ANTHROPIC_AUTH_TOKEN":"sk-token","ANTHROPIC_BASE_URL":"https://api.deepseek.com/anthropic","ANTHROPIC_DEFAULT_SONNET_MODEL":"deepseek-chat","ANTHROPIC_DEFAULT_OPUS_MODEL":"deepseek-reasoner","ANTHROPIC_SMALL_FAST_MODEL":"deepseek-chat","ANTHROPIC_DEFAULT_HAIKU_MODEL":"deepseek-chat","CLAUDE_CODE_EFFORT_LEVEL":"high","CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC":"1"}}"#;
        let variables = claude_settings(text).unwrap();
        let names: Vec<&str> = variables.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
                "ANTHROPIC_DEFAULT_OPUS_MODEL",
                "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "ANTHROPIC_SMALL_FAST_MODEL",
            ]
        );
        assert_eq!(
            variables[1],
            (
                "ANTHROPIC_BASE_URL".to_owned(),
                "https://api.deepseek.com/anthropic".to_owned()
            )
        );
        let key = claude_settings(r#"{"env":{"ANTHROPIC_API_KEY":"sk-key"}}"#).unwrap();
        assert_eq!(
            key,
            vec![("ANTHROPIC_API_KEY".to_owned(), "sk-key".to_owned())]
        );
        assert!(claude_settings(r#"{"env":{"ANTHROPIC_BASE_URL":"https://x"}}"#).is_err());
        assert!(claude_settings("{").is_err());
    }

    /// Gemini CLI 的 .env：密钥必填、端点可选，引号与 export 前缀被去掉。
    #[test]
    fn gemini_env_requires_api_key() {
        let variables = gemini_env(
            "# comment\nexport GOOGLE_GEMINI_BASE_URL=\"https://proxy.example/v1\"\nGEMINI_API_KEY='sk-gemini'\nOTHER=1\n",
        )
        .unwrap();
        assert_eq!(
            variables,
            vec![
                ("GEMINI_API_KEY".to_owned(), "sk-gemini".to_owned()),
                (
                    "GOOGLE_GEMINI_BASE_URL".to_owned(),
                    "https://proxy.example/v1".to_owned()
                ),
            ]
        );
        assert!(gemini_env("GEMINI_API_KEY=\n").is_err());
        assert!(gemini_env("").is_err());
    }

    /// DeepSeek Harness 的凭据文件：只取 refs 下的 DEEPSEEK_API_KEY，其他段落里的同名键不算。
    #[test]
    fn harness_credentials_read_refs() {
        let text = "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-dsh\nrecords:\n  client-connection/browser-session:\n    kind: grant\n    payload:\n      version: 1\n      secret: sk-other\n";
        assert_eq!(
            harness_credentials(text).unwrap(),
            vec![("DEEPSEEK_API_KEY".to_owned(), "sk-dsh".to_owned())]
        );
        assert!(
            harness_credentials("version: 1\nrefs: {}\nDEEPSEEK_API_KEY: sk-elsewhere\n").is_err()
        );
        assert!(harness_credentials("").is_err());
    }

    /// 显式设置 `SPECPILOT_LOCAL_MODEL_TEST` 时，用本机真实配置完成一次固定模型轮次（可能产生少量费用）：
    /// 沿正式执行路径解析宿主环境变量或本机 CLI / CC Switch 的当前供应商。未安装的执行器跳过。
    #[test]
    fn installed_model_turn() {
        if env::var_os("SPECPILOT_LOCAL_MODEL_TEST").is_none() {
            return;
        }
        for provider in [Provider::Claude, Provider::DeepSeek, Provider::Gemini] {
            let Ok(cli) = Installation::find(provider) else {
                continue;
            };
            let report = cli
                .check(1, true, &AtomicBool::new(false))
                .unwrap_or_else(|error| {
                    panic!("{} 的真实模型固定轮次失败：{error}", provider.name())
                });
            assert_eq!(report.status, Status::Completed, "{}", provider.name());
            assert!(
                report.output,
                "{} 的固定回复必须逐字匹配 SpecPilot OK",
                provider.name()
            );
        }
    }
}
