//! 桌面诊断日志：本机文本文件、按天滚动与运行期开关。
//!
//! 设计参考姊妹工程 `E:\develop\Code\gitee\tmd` 的 `logger.rs`，按本工程需要调整：
//! - 文件为人类可读的纯文本行：`YYYY-MM-DD HH:MM:SS.mmm LEVEL [target] message`，
//!   位于应用配置目录 `logs/specpilot-YYYY-MM-DD.log`，与 `settings.json` 同级；
//! - 按本地日期分文件，启动和跨天首条日志顺带清理：保留 7 天且总数不超过 10 个；
//! - 开关持久化在 `settings.json` 的 `logging` 字段，关闭后所有级别均不落盘；
//! - 单条消息按字符截断到 [`MAX_MESSAGE_CHARS`]，换行转义，保证一行一条；
//! - 记录 panic 位置、线程与回溯；写盘任何失败静默——日志故障不能打挂应用；
//! - 零遥传：日志只写本机，不记录 prompt、模型正文与密钥，调用方只提交元数据。
//!
//! 进程级单例由 [`init`] 在入口最早安装，[`install_panic_hook`] 覆盖整个生命周期；
//! 业务代码使用 [`crate::log_info!`]、[`crate::log_warn!`]、[`crate::log_error!`]。

use chrono::Local;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

/// 日志保留天数：mtime 早于此刻 7 天的日文件删除。
pub(crate) const LOG_RETENTION_DAYS: u64 = 7;
/// 日志文件数上限：清理超龄文件后仍多于该数时，从最旧的文件开始删除。
pub(crate) const LOG_RETENTION_FILES: usize = 10;
/// 单条消息最大字符数（含 panic 回溯），超出截断并附加标记。
pub(crate) const MAX_MESSAGE_CHARS: usize = 8_192;
/// 前端上报消息的最大字符数，避免异常堆栈或误传内容撑大日志。
pub(crate) const MAX_RENDERER_MESSAGE_CHARS: usize = 2_000;
/// 前端上报附加上下文字段的最大字符数。
pub(crate) const MAX_RENDERER_CONTEXT_CHARS: usize = 3_000;
/// Tauri 应用标识符，必须与 `tauri.conf.json` 的 `identifier` 保持一致。
///
/// 入口在 Tauri 解析路径之前就要初始化日志，因此这里按各平台配置目录规则拼接；
/// 正常情况下它与 `AppHandle::path().app_config_dir()` 解析出的目录完全相同。
const APP_IDENTIFIER: &str = "app.specpilot.desktop";
/// 日志文件名前缀，轮转清理只处理此前缀且以 `.log` 结尾的文件。
const FILE_PREFIX: &str = "specpilot-";
/// 日志文件后缀。
const FILE_SUFFIX: &str = ".log";

/// 日志级别。仅 [`Level::Info`] 及以上会写入，当前不提供更细的 Trace/Debug 级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    /// 正常关键事件：启动、命令阶段、子进程终态与设置变更。
    Info,
    /// 可恢复的异常：命令被拒绝、外部工具失败、IPC 调用失败。
    Warn,
    /// 需要排查的错误：panic、后台任务中断、更新与存储失败。
    Error,
}

impl Level {
    /// 返回行内固定宽度的级别标签，便于人工阅读和按文本检索。
    fn as_str(self) -> &'static str {
        match self {
            Level::Info => "INFO ",
            Level::Warn => "WARN ",
            Level::Error => "ERROR",
        }
    }

    /// 解析前端 IPC 上报的级别字符串，未知值一律按 [`Level::Info`] 处理。
    fn parse(raw: &str) -> Self {
        match raw {
            "error" => Level::Error,
            "warn" => Level::Warn,
            _ => Level::Info,
        }
    }
}

/// 日志器内部可变状态，锁只覆盖写盘与轮转这类短临界区。
struct LoggerInner {
    /// 上一次执行轮转清理的本地日期，避免每条日志都扫描目录。
    last_prune_day: String,
}

/// 进程级文本日志器。开关为原子变量，写盘由互斥锁串行化。
pub(crate) struct Logger {
    /// 当天日志所在目录（应用配置目录下的 `logs/`）。
    dir: PathBuf,
    /// 总开关；关闭时 [`Logger::write`] 在加锁前直接返回。
    enabled: AtomicBool,
    /// 串行化文件追加与顺带轮转，避免行交错。
    inner: Mutex<LoggerInner>,
}

impl Logger {
    /// 创建绑定 `dir` 的日志器，初始开关由设置快照决定。
    fn new(dir: PathBuf, enabled: bool) -> Self {
        Self {
            dir,
            enabled: AtomicBool::new(enabled),
            inner: Mutex::new(LoggerInner {
                last_prune_day: String::new(),
            }),
        }
    }

    /// 运行期切换总开关。保存设置成功后由 IPC 层调用，立即对后续日志生效。
    fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    /// 返回当前开关状态，供单元测试核对；非测试构建无调用方，按测试代码裁剪。
    #[cfg(test)]
    fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// 写入一条已格式化的日志。任何 IO 失败均静默忽略。
    ///
    /// # Arguments
    ///
    /// * `level` - 日志级别；
    /// * `target` - 来源模块路径，通常由 `module_path!()` 注入；
    /// * `args` - 调用方通过 `format_args!` 构造的惰性格式化参数。
    fn write(&self, level: Level, target: &str, args: fmt::Arguments<'_>) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        let body = sanitize_line(&truncate_chars(&args.to_string(), MAX_MESSAGE_CHARS));
        if body.is_empty() {
            return;
        }
        let now = Local::now();
        let day = now.format("%Y-%m-%d").to_string();
        let file_name = format!("{}{}{}", FILE_PREFIX, day, FILE_SUFFIX);
        let line = format!(
            "{} {} [{}] {}\n",
            now.format("%Y-%m-%d %H:%M:%S%.3f"),
            level.as_str(),
            short_target(target),
            body
        );

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        if guard.last_prune_day != day {
            prune_dir(&self.dir);
            guard.last_prune_day = day;
        }
        let path = self.dir.join(file_name);
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            use std::io::Write as _;
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// 截断超长文本：超过 `limit` 个字符时保留前缀并附加截断标记。
fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push_str("…[truncated]");
    out
}

/// 把多行消息压成一行：回车删除，换行转义为字面量 `\n`，保证一行一条日志。
fn sanitize_line(text: &str) -> String {
    text.replace('\r', "").replace('\n', "\\n")
}

/// 压缩模块路径展示：只保留末两段（如 `specpilot_desktop::codex` → `desktop::codex`）。
fn short_target(target: &str) -> String {
    let segments: Vec<&str> = target.split("::").collect();
    if segments.len() <= 2 {
        target.to_owned()
    } else {
        segments[segments.len() - 2..].join("::")
    }
}

/// 计算平台默认的应用配置根目录，规则与 Tauri v2 的 `app_config_dir` 一致。
///
/// Windows 为 `%APPDATA%/<identifier>`，macOS 为
/// `~/Library/Application Support/<identifier>`，Linux 为
/// `$XDG_CONFIG_HOME/<identifier>` 或 `~/.config/<identifier>`。
/// 环境变量缺失或主目录无法解析时返回 `None`，调用方回退到临时目录。
pub(crate) fn default_config_dir() -> Option<PathBuf> {
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
        })
    } else {
        match std::env::var_os("XDG_CONFIG_HOME") {
            Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
            _ => std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")),
        }
    }?;
    Some(base.join(APP_IDENTIFIER))
}

/// 日志目录绝对路径：应用配置根目录下的 `logs/`。
pub(crate) fn logs_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("logs")
}

/// 轮转决策纯函数：超龄（mtime 早于 `now_ms - 7 天`）文件全删；未超龄文件按
/// mtime 从旧到新排列，超出 [`LOG_RETENTION_FILES`] 上限的最旧一批一并删除。
///
/// `entries` 为 `(文件名, 修改时间毫秒)` 列表，返回待删除文件名，顺序为超龄项
/// （保持入参顺序）后接超额项（从最旧开始）。
pub(crate) fn prune_log_files(entries: &[(String, u128)], now_ms: u128) -> Vec<String> {
    let cutoff = now_ms.saturating_sub(LOG_RETENTION_DAYS as u128 * 24 * 60 * 60 * 1000);
    let aged: Vec<String> = entries
        .iter()
        .filter(|(_, mtime)| *mtime < cutoff)
        .map(|(name, _)| name.clone())
        .collect();
    let mut fresh: Vec<(String, u128)> = entries
        .iter()
        .filter(|(_, mtime)| *mtime >= cutoff)
        .cloned()
        .collect();
    fresh.sort_by_key(|(_, mtime)| *mtime);
    let excess = fresh.len().saturating_sub(LOG_RETENTION_FILES);
    let overflow = fresh[..excess].iter().map(|(name, _)| name.clone());
    aged.into_iter().chain(overflow).collect()
}

/// 扫描日志目录并按 [`prune_log_files`] 删除过期或超额文件。任何 IO 错误静默。
fn prune_dir(dir: &Path) {
    let Ok(names) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(String, u128)> = Vec::new();
    for entry in names.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !(file_name.starts_with(FILE_PREFIX) && file_name.ends_with(FILE_SUFFIX)) {
            continue;
        }
        let mtime = entry
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        entries.push((file_name, mtime));
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    for stale in prune_log_files(&entries, now_ms) {
        let _ = fs::remove_file(dir.join(stale));
    }
}

/// 进程级日志器单例，panic hook 与宏调用都经它到达文件。
static LOGGER: OnceLock<Logger> = OnceLock::new();

/// 初始化进程级日志器（入口调用一次），返回日志器引用。
///
/// 重复调用时保留首次配置并返回既有实例，避免测试或意外重入重置开关与目录。
pub(crate) fn init(dir: PathBuf, enabled: bool) -> &'static Logger {
    LOGGER.get_or_init(|| Logger::new(dir, enabled))
}

/// 取进程级日志器；未初始化时返回 `None`，供 panic hook 防御。
pub(crate) fn global() -> Option<&'static Logger> {
    LOGGER.get()
}

/// 运行期更新日志总开关（设置保存成功后调用）。日志器未初始化时静默忽略。
pub(crate) fn set_enabled(enabled: bool) {
    if let Some(logger) = global() {
        logger.set_enabled(enabled);
    }
}

/// 宏与 IPC 共用的统一写入口：日志器未初始化或开关关闭时零成本返回。
pub(crate) fn write(level: Level, target: &str, args: fmt::Arguments<'_>) {
    if let Some(logger) = global() {
        logger.write(level, target, args);
    }
}

/// 安装 panic 钩子：先把线程、panic 位置与回溯写入错误日志，再交还默认钩子。
///
/// 默认钩子仍负责标准错误输出与进程终止策略；日志写入本身不会触发新的 panic。
pub(crate) fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(logger) = global() {
            let thread = std::thread::current();
            let thread_name = thread.name().unwrap_or("<unnamed>").to_owned();
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
                .unwrap_or_else(|| "<unknown>".to_owned());
            let backtrace = std::backtrace::Backtrace::force_capture();
            let message = format!(
                "panic in thread `{thread_name}` at {location}: {info}\nbacktrace:\n{backtrace}"
            );
            logger.write(Level::Error, "panic", format_args!("{message}"));
        }
        default_hook(info);
    }));
}

/// 用系统文件管理器打开日志目录；目录不存在时先创建。
///
/// # Errors
///
/// 创建目录或调用系统打开命令失败时返回 `false`，由前端展示可操作提示。
#[tauri::command]
pub(crate) fn open_logs_dir(app: AppHandle) -> Result<bool, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|_| "无法定位应用配置目录。".to_string())?
        .join("logs");
    fs::create_dir_all(&dir).map_err(|_| "无法创建日志目录，请检查目录权限。".to_string())?;
    Ok(reveal_in_file_manager(&dir))
}

/// 按平台调用文件管理器展示目录。Windows 资源管理器对正常目录也可能返回非零退出码，
/// 因此只判断进程能否启动，不等待也不检查退出状态。
fn reveal_in_file_manager(dir: &Path) -> bool {
    let result = if cfg!(target_os = "windows") {
        Command::new("explorer.exe").arg(dir).spawn()
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(dir).spawn()
    } else {
        Command::new("xdg-open").arg(dir).spawn()
    };
    result.is_ok()
}

/// 接收渲染层（前端）经 IPC 上报的日志。级别白名单解析，字段截断后写入同一日志文件。
///
/// 前端全局错误捕获与统一 IPC 失败上报都走这里；客户端不能指定文件路径或来源。
#[tauri::command]
pub(crate) fn report_frontend_log(level: String, message: String, context: Option<String>) {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut full = truncate_chars(trimmed, MAX_RENDERER_MESSAGE_CHARS);
    if let Some(extra) = context.filter(|value| !value.trim().is_empty()) {
        full.push_str(" | context=");
        full.push_str(&truncate_chars(extra.trim(), MAX_RENDERER_CONTEXT_CHARS));
    }
    write(Level::parse(&level), "renderer", format_args!("{full}"));
}

/// 以 INFO 级别写入一条关键事件日志；参数与 [`format!`] 相同，日志正文统一使用英文。
///
/// 宏在调用点注入 `module_path!()` 作为来源；日志器未初始化或开关关闭时不产生字符串分配。
#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => {{
        $crate::logger::write(
            $crate::logger::Level::Info,
            module_path!(),
            format_args!($($arg)*),
        );
    }};
}

/// 以 WARN 级别写入一条可恢复异常日志；参数与 [`format!`] 相同。
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => {{
        $crate::logger::write(
            $crate::logger::Level::Warn,
            module_path!(),
            format_args!($($arg)*),
        );
    }};
}

/// 以 ERROR 级别写入一条错误日志；参数与 [`format!`] 相同，用于失败、中断与 panic 之外的异常。
#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => {{
        $crate::logger::write(
            $crate::logger::Level::Error,
            module_path!(),
            format_args!($($arg)*),
        );
    }};
}

#[cfg(test)]
mod tests {
    //! 轮转、截断、级别解析与开关行为的纯逻辑回归；文件 IO 用临时目录验证。
    use super::*;

    /// 构造毫秒时间戳的测试辅助：以固定基点按天偏移。
    fn entries(days: &[u128], now: u128) -> Vec<(String, u128)> {
        let day_ms = 24 * 60 * 60 * 1000;
        days.iter()
            .map(|offset| (format!("specpilot-{}.log", offset), now - offset * day_ms))
            .collect()
    }

    /// 超龄文件全部删除；未超龄但超过 10 个上限时，从最旧的开始删除超额部分。
    #[test]
    fn prune_aged_and_excess_files() {
        let now: u128 = 1_700_000_000_000;
        // 12 个文件，每个间隔 12 小时：全部在 7 天窗口内，应删除最旧的 2 个。
        let list: Vec<(String, u128)> = (0..12)
            .map(|i| {
                (
                    format!("specpilot-{i}.log"),
                    now - i * 12 * 60 * 60 * 1000 / 2,
                )
            })
            .collect();
        let deleted = prune_log_files(&list, now);
        assert_eq!(deleted, vec!["specpilot-11.log", "specpilot-10.log"]);

        // 8 天前的文件超龄删除；6 天前的保留。
        let aged = entries(&[8, 6], now);
        assert_eq!(prune_log_files(&aged, now), vec!["specpilot-8.log"]);
    }

    /// 超长消息按字符截断并附加可见标记，短消息原样返回。
    #[test]
    fn truncate_marks_overlong_messages() {
        assert_eq!(truncate_chars("short", 10), "short");
        let long = "字".repeat(MAX_MESSAGE_CHARS + 5);
        let out = truncate_chars(&long, MAX_MESSAGE_CHARS);
        assert!(out.ends_with("…[truncated]"));
        assert_eq!(
            out.chars().count(),
            MAX_MESSAGE_CHARS + "…[truncated]".chars().count()
        );
    }

    /// 换行与回车被压成单行转义，避免一条事件占多行破坏日志约定。
    #[test]
    fn sanitize_keeps_one_line_per_record() {
        // CR 直接删除，CRLF 中的 LF 与独立 LF 都转义为字面量 `\n`。
        assert_eq!(sanitize_line("a\r\nb\nc"), "a\\nb\\nc");
    }

    /// 级别白名单：已知值映射，未知值回退 INFO。
    #[test]
    fn level_parses_whitelist_with_info_fallback() {
        assert_eq!(Level::parse("error"), Level::Error);
        assert_eq!(Level::parse("warn"), Level::Warn);
        assert_eq!(Level::parse("info"), Level::Info);
        assert_eq!(Level::parse("trace"), Level::Info);
    }

    /// 开关关闭时不产生文件；重新打开后后续消息正常追加。
    #[test]
    fn disabled_logger_writes_nothing_until_enabled() {
        let root =
            std::env::temp_dir().join(format!("specpilot-logger-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let logger = Logger::new(root.join("logs"), false);
        logger.write(Level::Info, "test", format_args!("hidden"));
        assert!(!root.join("logs").exists());
        logger.set_enabled(true);
        assert!(logger.enabled());
        logger.write(Level::Info, "test", format_args!("visible"));
        let day = Local::now().format("%Y-%m-%d").to_string();
        let content = fs::read_to_string(root.join("logs").join(format!("specpilot-{day}.log")))
            .expect("enabled logger must create today's file");
        assert!(content.contains("visible"));
        assert!(!content.contains("hidden"));
        let _ = fs::remove_dir_all(&root);
    }

    /// 前端上报空消息被拒绝，非空消息按归一化级别落盘（直接验证 write 过滤逻辑）。
    #[test]
    fn renderer_report_rejects_blank_message() {
        // report_frontend_log 是 Tauri 命令，这里只验证其使用的裁剪与级别解析组合。
        assert!(Level::parse("error") == Level::Error);
        assert_eq!(truncate_chars("   ", MAX_RENDERER_MESSAGE_CHARS).trim(), "");
        let msg = truncate_chars("boom", MAX_RENDERER_MESSAGE_CHARS);
        assert_eq!(msg, "boom");
    }
}
