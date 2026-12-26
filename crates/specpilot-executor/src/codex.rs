//! Codex 连接、固定验证及用户单轮文本任务。没有任意命令入口，标准错误与宿主私有配置均不转发。
use crate::{
    tree::Tree,
    workspace::{Permission, Plan, Workspace},
};
use serde::{Deserialize, Serialize};
use specpilot_agent::{codex::Codex, Adapter, Event, Status};
use specpilot_core::limits::{PROMPT_LIMIT, REPLY_LIMIT};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Read, Write},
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
///
/// 终态帧可能携带整份回复并经 JSON 转义（一个换行变成两个字节），因此取回复上限的四倍。
const LINE_LIMIT: usize = 4 * REPLY_LIMIT;
/// 整次连接允许读取的总字节数。
///
/// 正文最多 [`REPLY_LIMIT`] 字节，而 Codex 0.180 给每个增量通知另加约 200 字节的
/// JSON-RPC 封装（单字增量实测 205 字节），按最细粒度逐字输出时正文最多约 54 MiB；
/// 推理摘要等不计入正文的通知还要占用流量，因此取 128 MiB。读帧线程逐行转发、主循环即读即弃，
/// 放宽该上限不增加内存占用。
const TOTAL_LIMIT: u64 = 128 * 1024 * 1024;
/// 模型轮次允许的最长静默时间，覆盖首个 token 之前的思考与网络停顿。
const MODEL_IDLE: Duration = Duration::from_secs(60);
/// 模型轮次的总时长兜底。回复上限在慢速模型（约每秒 30 字）上需要近一小时才能写完，取 60 分钟。
const MODEL_TOTAL: Duration = Duration::from_secs(60 * 60);
/// 连接检查只完成握手，静默与总时长共用这一时限。
const HANDSHAKE_TIME: Duration = Duration::from_secs(15);
/// 固定的模型探测消息，须与原生授权框一致。
pub const PROMPT: &str = "仅回复 SpecPilot OK，不调用工具。";
/// 注入隔离子进程的供应商密钥环境变量名，内联供应商表的 `env_key` 必须引用它。
const PROVIDER_KEY_ENV: &str = "SPECPILOT_PROVIDER_KEY";
/// 内置 OpenAI 官方端点，显式密钥与缺少自定义端点时均回退到此地址。
const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";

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

/// 三种执行器共用的发送前校验：空白、含空字符或超过 [`PROMPT_LIMIT`] 的提示不启动任何进程。
///
/// # Errors
/// 返回可直接展示的固定提示，不回显提示内容。
pub(crate) fn check_prompt(prompt: &str) -> Result<(), &'static str> {
    if prompt.trim().is_empty() || prompt.contains('\0') || prompt.len() > PROMPT_LIMIT {
        return Err("任务内容为空、无效或超过 1 MiB 上限。");
    }
    Ok(())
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
    /// 空输入、超过发送上限、断开、服务调用失败或工具请求均中止。
    pub fn stream(
        &self,
        id: u64,
        prompt: String,
        cancel: &AtomicBool,
        emit: impl FnMut(&str) -> bool,
    ) -> Result<CodexReport, &'static str> {
        check_prompt(&prompt)?;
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
            // 授权通过后才解析凭证；密钥只经一次性环境变量进入隔离进程，不写入临时目录或日志。
            let provider = resolve_model_provider()?;
            let overrides = provider.overrides();
            cmd.env(provider.env_key, provider.secret).args(overrides);
        }
        run(&work, cmd, prompt, cancel, emit)
    }
}

/// 本机 `~/.codex/config.toml` 的最小只读投影。
///
/// 原文件还包含 MCP、插件、界面与项目信任等大量字段，因此不能拒绝未知字段；
/// 这里只反序列化建立隔离模型会话所需的当前供应商字段，其余内容一律不读取。
#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexSettings {
    /// 顶层 `model_provider` 指定的生效供应商标识；缺省时按官方 `openai` 处理。
    model_provider: Option<String>,
    /// 顶层 `model` 指定的模型标识，随 `-c model=...` 注入隔离会话。
    model: Option<String>,
    /// `[model_providers.<id>]` 供应商连接定义表。
    model_providers: BTreeMap<String, ProviderSettings>,
}

/// 单个 `[model_providers.<id>]` 表中与连接和鉴权有关的字段。
#[derive(Default, Deserialize)]
#[serde(default)]
struct ProviderSettings {
    /// 供应商展示名，仅写入内联供应商表的 `name`。
    name: Option<String>,
    /// Responses/Chat 端点基础地址。
    base_url: Option<String>,
    /// 线路协议，Codex 0.180 通常取 `responses` 或 `chat`。
    wire_api: Option<String>,
    /// 存放密钥的宿主环境变量名，标准 Codex 供应商配置使用。
    env_key: Option<String>,
    /// CC Switch 等工具直接写入配置文件的承载令牌。
    experimental_bearer_token: Option<String>,
}

/// `~/.codex/auth.json` 中 API Key 模式的最小投影。
///
/// 不读取 ChatGPT OAuth 令牌字段，这类令牌不能用于自定义 OpenAI 兼容端点。
#[derive(Deserialize)]
struct CodexAuth {
    /// `codex login --api-key` 写入的 OpenAI 兼容密钥。
    #[serde(rename = "OPENAI_API_KEY")]
    openai_api_key: Option<String>,
}

/// 隔离会话实际使用的供应商档案。
///
/// 故意不派生 `Debug`，避免密钥随断言或错误链输出；密钥只通过显式环境变量传给子进程。
struct ProviderProfile {
    /// 注入 `-c model=...` 的模型名；`None` 表示不覆盖，沿用 CLI 默认模型。
    model: Option<String>,
    /// 内联供应商展示名。
    name: String,
    /// 端点基础地址。
    base_url: String,
    /// 线路协议（`responses`/`chat`）。
    wire_api: String,
    /// 子进程读取密钥所用的环境变量名。
    env_key: &'static str,
    /// 密钥明文，禁止序列化、写盘或进入日志。
    secret: String,
}

impl ProviderProfile {
    /// 生成 `codex app-server` 的 `-c` 覆盖片段，把隔离会话固定到本次解析出的供应商。
    ///
    /// 每个 `-c` 键值对占两个参数；动态值统一按 TOML 基本字符串转义，参数直传进程而不经 Shell。
    fn overrides(&self) -> Vec<String> {
        let mut args = vec![
            "-c".to_owned(),
            format!("model_provider={}", toml_quote("specpilot")),
        ];
        if let Some(model) = self.model.as_ref().filter(|v| !v.trim().is_empty()) {
            args.push("-c".to_owned());
            args.push(format!("model={}", toml_quote(model)));
        }
        let table = [
            format!("name={}", toml_quote(&self.name)),
            format!("base_url={}", toml_quote(&self.base_url)),
            format!("env_key={}", toml_quote(self.env_key)),
            format!("wire_api={}", toml_quote(&self.wire_api)),
        ]
        .join(",");
        args.push("-c".to_owned());
        args.push(format!("model_providers.specpilot={{{table}}}"));
        args
    }
}

/// 解析本轮模型供应商与密钥：显式 `OPENAI_API_KEY` 优先，否则只读复用本机 Codex/CC Switch 当前配置。
///
/// 安全边界：本函数在 `Workspace::configure` 清空命令环境之前运行，读取的是宿主真实配置目录；
/// 子进程的 `CODEX_HOME` 仍指向全新临时目录，因此不会加载用户 MCP、插件、历史、会话与项目信任配置。
///
/// # Errors
/// 缺少全部可用凭证、配置目录无法定位、`config.toml` 不可读或格式非法时，
/// 返回可直接展示给用户的脱敏中文提示，不回显文件内容或密钥。
fn resolve_model_provider() -> Result<ProviderProfile, &'static str> {
    if let Some(key) = env::var_os("OPENAI_API_KEY").filter(|v| !v.is_empty()) {
        return Ok(ProviderProfile {
            model: None,
            name: "OpenAI".to_owned(),
            base_url: OPENAI_BASE_URL.to_owned(),
            wire_api: "responses".to_owned(),
            env_key: PROVIDER_KEY_ENV,
            secret: key.to_string_lossy().into_owned(),
        });
    }
    let home = host_codex_home().ok_or("无法定位本机 Codex 配置目录，且未设置 OPENAI_API_KEY。")?;
    let text = fs::read_to_string(home.join("config.toml")).map_err(|_| {
        "未设置 OPENAI_API_KEY，也无法读取本机 Codex 配置（~/.codex/config.toml）。"
    })?;
    let settings = parse_settings(&text)?;
    let id = settings
        .model_provider
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "openai".to_owned());
    let provider = settings.model_providers.get(&id);
    let secret = provider_secret(&home, provider).ok_or(
        "未找到模型密钥：请设置 OPENAI_API_KEY，或先在 Codex/CC Switch 中完成供应商登录。",
    )?;
    Ok(ProviderProfile {
        model: settings.model.filter(|v| !v.trim().is_empty()),
        name: provider
            .and_then(|p| p.name.clone())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| id.clone()),
        base_url: provider
            .and_then(|p| p.base_url.clone())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| OPENAI_BASE_URL.to_owned()),
        wire_api: provider
            .and_then(|p| p.wire_api.clone())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "responses".to_owned()),
        env_key: PROVIDER_KEY_ENV,
        secret,
    })
}

/// 解析宿主真实 Codex 配置目录：尊重父进程的 `CODEX_HOME`，否则取用户主目录下的 `.codex`。
///
/// 这里读取的是桌面宿主进程环境；子进程被隔离后的 `CODEX_HOME` 不会反向影响本解析。
fn host_codex_home() -> Option<PathBuf> {
    if let Some(home) = env::var_os("CODEX_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(home));
    }
    let home = if cfg!(windows) {
        env::var_os("USERPROFILE")
    } else {
        env::var_os("HOME")
    }?;
    (!home.is_empty()).then(|| PathBuf::from(home).join(".codex"))
}

/// 将 `config.toml` 文本解析为最小投影；独立成纯函数以便单测覆盖 CC Switch 的实际写法。
///
/// # Errors
/// TOML 语法损坏或字段类型与 Codex 配置不符时返回固定提示，不向界面回显原文。
fn parse_settings(text: &str) -> Result<CodexSettings, &'static str> {
    toml::from_str(text).map_err(|_| {
        "本机 Codex 配置 config.toml 无法解析，请先在 Codex/CC Switch 中确认其可正常使用。"
    })
}

/// 按 `experimental_bearer_token` → 供应商 `env_key` 所指宿主变量 → `auth.json` 的顺序提取密钥。
///
/// 任一路径缺失都继续尝试下一路径；不读取 OAuth 令牌或其他可能的敏感字段。
fn provider_secret(home: &Path, provider: Option<&ProviderSettings>) -> Option<String> {
    if let Some(token) = provider
        .and_then(|p| p.experimental_bearer_token.as_ref())
        .filter(|v| !v.is_empty())
    {
        return Some(token.clone());
    }
    if let Some(var) = provider
        .and_then(|p| p.env_key.as_ref())
        .filter(|v| !v.is_empty())
    {
        if let Ok(value) = env::var(var) {
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    auth_json_key(home)
}

/// 读取 `~/.codex/auth.json` 的 API Key 模式凭证；文件缺失、JSON 不符或字段为空均返回 `None`。
fn auth_json_key(home: &Path) -> Option<String> {
    let text = fs::read_to_string(home.join("auth.json")).ok()?;
    let auth: CodexAuth = serde_json::from_str(&text).ok()?;
    auth.openai_api_key.filter(|v| !v.is_empty())
}

/// 按 TOML 基本字符串规则转义并包裹双引号，保证动态模型名、展示名和端点不会破坏 `-c` 覆盖语法。
fn toml_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 读帧中止的原因。调用方据此给出准确提示，不再笼统报告“消息缺失”。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FrameError {
    /// 单行超过行上限，多半不是协议帧。
    Oversize,
    /// 整次连接的流量达到总量上限。
    Exhausted,
    /// 管道读取失败，或末尾帧缺少换行（执行器写到一半退出）。
    Truncated,
}

/// 分行读取，单帧 1 MiB，总量 128 MiB，队列只保留四帧，避免无界分配。
///
/// 读到输入结束时不发送错误：调用方排空队列后会看到通道断开，再结合进程状态判断是否正常结束。
/// 只有超限和读取失败经通道报告具体原因。
pub(crate) fn read_frames(reader: impl Read, tx: mpsc::SyncSender<Result<Vec<u8>, FrameError>>) {
    read_with(reader, tx, LINE_LIMIT, TOTAL_LIMIT)
}

/// [`read_frames`] 的参数化实现，单测用小限额覆盖全部中止原因。
fn read_with(
    reader: impl Read,
    tx: mpsc::SyncSender<Result<Vec<u8>, FrameError>>,
    line_limit: usize,
    total_limit: u64,
) {
    let mut input = BufReader::new(reader.take(total_limit));
    loop {
        let mut line = Vec::new();
        let n = (&mut input)
            .take(line_limit as u64 + 1)
            .read_until(b'\n', &mut line);
        if matches!(n, Ok(0)) {
            // 总量到顶与执行器关闭输出都表现为读不到数据；没读够就不能当作完整结束。
            if input.get_ref().limit() == 0 {
                let _ = tx.send(Err(FrameError::Exhausted));
            }
            break;
        }
        if line.len() > line_limit {
            let _ = tx.send(Err(FrameError::Oversize));
            break;
        }
        if n.is_err() || !line.ends_with(b"\n") {
            let error = if n.is_ok() && input.get_ref().limit() == 0 {
                FrameError::Exhausted
            } else {
                FrameError::Truncated
            };
            let _ = tx.send(Err(error));
            break;
        }
        if tx.send(Ok(line)).is_err() {
            break;
        }
    }
}

/// 时限到期的两种原因。调用方按自己的执行器名称生成提示。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Expiry {
    /// 超过静默时间没有收到任何帧。
    Idle,
    /// 超过自启动以来的总时长。
    Total,
}

/// 流式轮次的时限。模型输出可能持续数分钟，所以只在长时间收不到任何帧时判定超时；
/// 总时长另设上限兜底，期间用户随时可以取消。
pub(crate) struct Watchdog {
    /// 距上一帧允许的最长静默时间。
    idle: Duration,
    /// 自启动起允许的最长总时长。
    total: Duration,
    /// 上一帧到达的时刻，启动时等于起始时刻。
    last: Instant,
    /// 启动时刻。
    start: Instant,
}

impl Watchdog {
    /// 连接检查只完成握手，静默与总时长都是 15 秒；模型轮次静默 60 秒、总时长 60 分钟。
    pub(crate) fn new(model: bool) -> Self {
        let (idle, total) = if model {
            (MODEL_IDLE, MODEL_TOTAL)
        } else {
            (HANDSHAKE_TIME, HANDSHAKE_TIME)
        };
        Self {
            idle,
            total,
            last: Instant::now(),
            start: Instant::now(),
        }
    }

    /// 收到任何帧后重新开始计算静默时间。
    pub(crate) fn feed(&mut self) {
        self.last = Instant::now();
    }

    /// 首帧之后取消静默判定，只保留总时长上限。
    ///
    /// DeepSeek Harness 在模型生成期间不输出任何事件，正文要到步骤提交才到达，这段时间的静默不代表卡死；
    /// 首帧之前的启动阶段仍按静默时限判定。期间用户随时可以取消。
    pub(crate) fn disable_idle(&mut self) {
        self.idle = Duration::MAX;
    }

    /// 静默或总时长到期时返回原因。握手阶段两个时限相同，持续有帧直到到顶也按响应超时提示。
    pub(crate) fn expired(&self) -> Option<Expiry> {
        if self.last.elapsed() >= self.idle {
            Some(Expiry::Idle)
        } else if self.start.elapsed() >= self.total {
            Some(if self.idle == self.total {
                Expiry::Idle
            } else {
                Expiry::Total
            })
        } else {
            None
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
    let mut watchdog = Watchdog::new(model);
    loop {
        if cancel.load(Ordering::Acquire) && step.end.is_none() {
            step = agent.cancel()
        }
        if let Some(expiry) = watchdog.expired() {
            return Err(match expiry {
                Expiry::Idle => "Codex 响应超时。",
                Expiry::Total => "Codex 本轮超过最长运行时间（60 分钟），已停止。",
            });
        }
        for frame in step.send.drain(..) {
            writeln!(stdin, "{frame}").map_err(|_| "Codex 连接中断。")?;
        }
        for event in step.events.drain(..) {
            match event {
                Event::Text(s) if reply.len() + s.len() <= REPLY_LIMIT => {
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
                watchdog.feed();
                step = agent
                    .receive(serde_json::from_slice(&line).map_err(|_| "Codex 返回非法 JSON。")?)
                    .map_err(|_| "Codex 响应不符合只读协议或服务调用失败。")?
            }
            Ok(Err(FrameError::Oversize)) => return Err("Codex 单条消息超过 1 MiB，已停止读取。"),
            Ok(Err(FrameError::Exhausted)) => return Err("Codex 本次输出超过总量上限。"),
            Ok(Err(FrameError::Truncated)) => return Err("Codex 输出在读取时中断。"),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("Codex 在发出完成通知前退出。")
            }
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
        roundtrip(1, "本机回复", 0)
    }

    /// 在两个真实临时目录分别连接本机测试服务。不同输出用于检测会话交叉和环境串用。
    #[test]
    fn concurrent_local_streams() {
        if env::var_os("SPECPILOT_CODEX_TEST").is_none() {
            return;
        }
        let first = thread::spawn(|| roundtrip(2, "独立回复甲", 0));
        let second = thread::spawn(|| roundtrip(3, "独立回复乙", 0));
        first.join().unwrap();
        second.join().unwrap();
    }

    /// 逐字流式的长回复会在 stdout 上产生远超旧 2 MiB 上限的通知流量，正文本身也超过旧的
    /// 64 KiB 回复上限，仍须完整交付。
    ///
    /// Codex 0.180 对每个单字增量写出约 205 字节的 JSON-RPC 封装，三万个增量的传输量约 6 MiB，
    /// 而正文是 90 KiB，低于 256 KiB 的正文上限。
    #[test]
    fn long_local_stream() {
        if env::var_os("SPECPILOT_CODEX_TEST").is_none() {
            return;
        }
        use std::sync::LazyLock;
        static REPLY: LazyLock<String> = LazyLock::new(|| "需求".repeat(15_000));
        roundtrip(4, &REPLY, 1)
    }

    /// 为给定编号分配独立的回环端口和临时目录，核对真实 CLI 只收到当前测试服务的正文。
    /// `chunk` 为每个增量携带的字符数，零表示整段回复一次送达。
    fn roundtrip(id: u64, reply: &'static str, chunk: usize) {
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
            let text: Vec<char> = reply.chars().collect();
            for part in text.chunks(chunk.max(1)) {
                let delta: String = part.iter().collect();
                write!(
                    socket,
                    "event: response.output_text.delta\ndata: {}\n\n",
                    json!({"type":"response.output_text.delta","item_id":"msg_1","output_index":0,"content_index":0,"delta":delta})
                )
                .unwrap();
            }
            let events = [
                json!({"type":"response.output_item.done","output_index":0,"item":item}),
                json!({"type":"response.completed","response":{"id":"resp1","status":"completed","output":[item]}}),
            ];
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
    /// 超长帧不截成合法消息，损坏的末尾不被签收，两种原因分开报告。
    #[test]
    fn reject_oversize() {
        let (tx, rx) = mpsc::sync_channel(1);
        read_frames(&vec![b'x'; LINE_LIMIT + 1][..], tx);
        assert_eq!(rx.recv().unwrap(), Err(FrameError::Oversize));
        let (tx, rx) = mpsc::sync_channel(1);
        read_frames(&b"{}"[..], tx);
        assert_eq!(rx.recv().unwrap(), Err(FrameError::Truncated));
    }

    /// 总量上限用小额度复现：额度用尽后的结束报告为总量耗尽，没用满额度的正常结束不报错。
    #[test]
    fn total_limit_is_reported() {
        // 额度恰好在换行处用尽，此前的帧照常交付。
        let (tx, rx) = mpsc::sync_channel(4);
        read_with(&b"a\nb\n"[..], tx, 1024, 4);
        assert_eq!(rx.recv().unwrap(), Ok(b"a\n".to_vec()));
        assert_eq!(rx.recv().unwrap(), Ok(b"b\n".to_vec()));
        assert_eq!(rx.recv().unwrap(), Err(FrameError::Exhausted));
        // 额度把一行截成两半：残缺的末尾算总量耗尽，而不是读取中断。
        let (tx, rx) = mpsc::sync_channel(4);
        read_with(&b"a\nbcdef"[..], tx, 1024, 6);
        assert_eq!(rx.recv().unwrap(), Ok(b"a\n".to_vec()));
        assert_eq!(rx.recv().unwrap(), Err(FrameError::Exhausted));
        // 正常结束不发送错误，调用方排空后只看到通道断开。
        let (tx, rx) = mpsc::sync_channel(4);
        read_with(&b"a\nb\n"[..], tx, 1024, 6);
        assert_eq!(rx.recv().unwrap(), Ok(b"a\n".to_vec()));
        assert_eq!(rx.recv().unwrap(), Ok(b"b\n".to_vec()));
        assert!(rx.recv().is_err());
    }

    /// 静默计时随每一帧重置：持续有帧的流即使超过静默时限也不超时，停下来才报告。
    #[test]
    fn watchdog_resets_on_frames() {
        let now = Instant::now();
        let mut watchdog = Watchdog {
            idle: Duration::from_millis(300),
            total: Duration::from_secs(30),
            last: now,
            start: now,
        };
        for _ in 0..8 {
            thread::sleep(Duration::from_millis(60));
            assert_eq!(watchdog.expired(), None, "帧间隔小于静默时限");
            watchdog.feed();
        }
        thread::sleep(Duration::from_millis(400));
        assert_eq!(watchdog.expired(), Some(Expiry::Idle));
    }

    /// 总时长到期不受持续来帧影响；握手阶段两个时限相同，到顶也只按响应超时报告。
    #[test]
    fn watchdog_total_limit() {
        let now = Instant::now();
        let mut model = Watchdog {
            idle: Duration::from_secs(10),
            total: Duration::from_millis(500),
            last: now,
            start: now,
        };
        thread::sleep(Duration::from_millis(100));
        model.feed();
        assert_eq!(model.expired(), None, "总时长未到");
        thread::sleep(Duration::from_millis(600));
        model.feed();
        assert_eq!(
            model.expired(),
            Some(Expiry::Total),
            "持续来帧也不能超过总时长"
        );
        let handshake = Watchdog::new(false);
        let model = Watchdog::new(true);
        assert_eq!(handshake.idle, handshake.total);
        assert!(model.idle > handshake.idle && model.total > model.idle);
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

    /// 显式开启时用本机真实 Codex/CC Switch 配置完成一次固定模型轮次（可能产生少量费用），
    /// 用于人工核验 OpenAI 兼容供应商（如 DeepSeek）在隔离 CODEX_HOME 下的完整注入与协议链路。
    #[test]
    fn installed_model_turn() {
        if env::var_os("SPECPILOT_CODEX_MODEL_TEST").is_none() {
            return;
        }
        let report = Installation::locate()
            .expect("应能定位本机 Codex 原生程序")
            .check(1, true, &AtomicBool::new(false))
            .expect("真实模型固定轮次应成功");
        assert_eq!(report.status, Status::Completed);
        assert!(report.output, "固定回复必须逐字匹配 SpecPilot OK");
    }

    /// CC Switch 写入的 config.toml 片段必须解析出当前供应商、模型、端点、协议与令牌字段。
    #[test]
    fn parse_cc_switch_settings() {
        let text = r#"
model_provider = "custom"
model = "deepseek-v4-flash"
disable_response_storage = true

[model_providers.custom]
name = "deepseek"
base_url = "https://api.deepseek.com"
wire_api = "responses"
requires_openai_auth = false
experimental_bearer_token = "sk-secret-value"

[mcp_servers.node_repl]
command = "node_repl.exe"
"#;
        let settings = parse_settings(text).expect("配置片段应可解析");
        assert_eq!(settings.model_provider.as_deref(), Some("custom"));
        assert_eq!(settings.model.as_deref(), Some("deepseek-v4-flash"));
        let provider = settings
            .model_providers
            .get("custom")
            .expect("应存在 custom 供应商表");
        assert_eq!(provider.name.as_deref(), Some("deepseek"));
        assert_eq!(
            provider.base_url.as_deref(),
            Some("https://api.deepseek.com")
        );
        assert_eq!(provider.wire_api.as_deref(), Some("responses"));
        assert_eq!(
            provider.experimental_bearer_token.as_deref(),
            Some("sk-secret-value")
        );
    }

    /// 损坏的 TOML 必须返回固定错误而不是 panic 或回显原文。
    #[test]
    fn reject_broken_settings() {
        assert!(parse_settings("model_provider = [unterminated").is_err());
    }

    /// 发送前校验对三种执行器一致：空白、空字符和超限在启动进程前被拒，刚好达到上限的内容可以通过。
    #[test]
    fn prompt_limit_is_enforced_before_launch() {
        assert!(check_prompt(" \n ").is_err());
        assert!(check_prompt("a\0b").is_err());
        assert!(check_prompt(&"a".repeat(PROMPT_LIMIT + 1)).is_err());
        assert!(check_prompt(&"需".repeat(REPLY_LIMIT / 3)).is_ok());
        assert_eq!(check_prompt(&"a".repeat(PROMPT_LIMIT)), Ok(()));
    }

    /// 动态值转义后生成的内联供应商表必须仍是合法 TOML，且成对输出 `-c` 参数。
    #[test]
    fn provider_overrides_are_valid_toml() {
        let profile = ProviderProfile {
            model: Some("m\"x".to_owned()),
            name: "A\\B".to_owned(),
            base_url: "https://example.test/v1".to_owned(),
            wire_api: "responses".to_owned(),
            env_key: PROVIDER_KEY_ENV,
            secret: "must-not-appear".to_owned(),
        };
        let args = profile.overrides();
        assert_eq!(args.len() % 2, 0, "每个 -c 键值对占两个参数");
        assert!(args.contains(&"model_provider=\"specpilot\"".to_owned()));
        assert!(args.contains(&"model=\"m\\\"x\"".to_owned()));
        let table_arg = args.last().expect("应以内联供应商表结尾");
        let inline = table_arg
            .strip_prefix("model_providers.specpilot=")
            .expect("最后一个参数应为 specpilot 供应商表");
        let doc = format!("provider = {inline}");
        let parsed: toml::Value = toml::from_str(&doc).expect("生成的内联表必须合法");
        assert_eq!(parsed["provider"]["name"].as_str(), Some("A\\B"));
        assert_eq!(
            parsed["provider"]["base_url"].as_str(),
            Some("https://example.test/v1")
        );
        assert_eq!(
            parsed["provider"]["env_key"].as_str(),
            Some(PROVIDER_KEY_ENV)
        );
        assert_eq!(parsed["provider"]["wire_api"].as_str(), Some("responses"));
        assert!(
            !args.iter().any(|arg| arg.contains("must-not-appear")),
            "密钥只能经环境变量传递，不得出现在命令参数中"
        );
    }

    /// 密钥优先级：bearer 字面量最高；缺失时回退 auth.json 的 API Key。
    #[test]
    fn secret_resolution_order() {
        let dir = tempfile::tempdir().expect("临时目录应可创建");
        fs::write(
            dir.path().join("auth.json"),
            r#"{"OPENAI_API_KEY":"sk-auth"}"#,
        )
        .expect("写入 auth.json");
        let with_bearer = ProviderSettings {
            experimental_bearer_token: Some("sk-bearer".to_owned()),
            ..ProviderSettings::default()
        };
        assert_eq!(
            provider_secret(dir.path(), Some(&with_bearer)).as_deref(),
            Some("sk-bearer")
        );
        let missing_env = ProviderSettings {
            env_key: Some("SPECPILOT_TEST_DEFINITELY_MISSING_VAR".to_owned()),
            ..ProviderSettings::default()
        };
        assert_eq!(
            provider_secret(dir.path(), Some(&missing_env)).as_deref(),
            Some("sk-auth")
        );
        assert_eq!(
            provider_secret(dir.path(), None).as_deref(),
            Some("sk-auth")
        );
    }

    /// auth.json 缺失或结构不符时安全返回 None，由上层给出可操作错误。
    #[test]
    fn auth_json_absent_or_invalid() {
        let dir = tempfile::tempdir().expect("临时目录应可创建");
        assert_eq!(auth_json_key(dir.path()), None);
        fs::write(dir.path().join("auth.json"), r#"{"tokens":{}}"#).expect("写入 auth.json");
        assert_eq!(auth_json_key(dir.path()), None);
    }
}
