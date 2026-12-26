//! 桌面 IPC 边界。命令接收类型化输入，返回可直接显示的提示或预览结果。
//! 配置路径只由应用句柄解析，界面无须拥有文件系统权限。

use crate::settings::{Mode, Preferences, SettingsStore, StrategyChoice};
use specpilot_core::{stage_exit, Decision, Stage, Strategy};
use tauri::{AppHandle, Manager, Theme, WebviewWindow};

/// 根据应用标识定位用户配置目录，避免依赖启动目录或项目路径。
///
/// # Errors
///
/// 系统无法解析应用配置目录时返回可显示的错误。
fn store(app: &AppHandle) -> Result<SettingsStore, String> {
    app.path()
        .app_config_dir()
        .map(SettingsStore::new)
        .map_err(|_| "无法定位应用配置目录，请检查系统账户。".into())
}

/// 在阻塞线程池读取桌面偏好。只有明确缺少文件时才向界面返回空值。
///
/// # Errors
///
/// 路径、读取、版本校验或后台任务出错时返回提示，避免误触发旧键迁移。
#[tauri::command]
pub(crate) async fn load_settings(app: AppHandle) -> Result<Option<Preferences>, String> {
    let settings = store(&app)?;
    let outcome = tauri::async_runtime::spawn_blocking(move || settings.load())
        .await
        .map_err(|_| "读取设置的后台任务未完成。")?;
    match &outcome {
        Ok(Some(preferences)) => crate::log_info!("settings loaded: {}", preferences.log_summary()),
        Ok(None) => crate::log_info!("settings file absent, built-in defaults will be used"),
        Err(error) => crate::log_warn!("settings load rejected: {error}"),
    }
    outcome
}

/// 以 `expected` 为比较基准提交完整 `settings`。磁盘同步移到阻塞线程池执行。
///
/// 保存成功后按新快照即时同步文件日志开关；注意确认日志先按旧开关落盘，
/// 这样“关闭日志”的动作本身仍会留下最后一条记录。
///
/// # Errors
///
/// 后台任务失败、并发冲突和写入异常均拒绝本次保存，界面须保留旧基准。
#[tauri::command]
pub(crate) async fn save_settings(
    app: AppHandle,
    expected: Option<Preferences>,
    settings: Preferences,
) -> Result<(), String> {
    let store = store(&app)?;
    let outcome = tauri::async_runtime::spawn_blocking(move || store.save(expected, settings))
        .await
        .map_err(|_| "保存设置的后台任务未完成。")?;
    match &outcome {
        Ok(()) => {
            crate::log_info!("settings saved: {}", settings.log_summary());
            crate::logger::set_enabled(settings.logging);
        }
        Err(error) => crate::log_warn!("settings save rejected: {error}"),
    }
    outcome
}

/// 将 `mode` 应用到当前窗口。跟随系统时先清除覆盖，再读取有效明暗。
/// `initial` 只在首帧恢复时为真，后续切换不会重复显示窗口或抢回焦点。
///
/// # Errors
///
/// 同步、读取主题或首次显示失败时返回提示。主题失败也要让首次启动的窗口可见。
#[tauri::command]
pub(crate) fn set_appearance(
    window: WebviewWindow,
    mode: Mode,
    initial: bool,
) -> Result<Mode, String> {
    let theme = match mode {
        Mode::Light => Some(Theme::Light),
        Mode::Dark => Some(Theme::Dark),
        Mode::System => None,
    };
    let applied = window.set_theme(theme).and_then(|()| window.theme());
    if initial {
        window.show().map_err(|_| "无法显示设置窗口。")?;
    }
    match applied {
        Ok(Theme::Dark) => Ok(Mode::Dark),
        Ok(Theme::Light) => Ok(Mode::Light),
        _ => Err("原生窗口外观未能同步。".into()),
    }
}

/// 把内核判定转为设置页文字，确保新增领域分支时编译器要求补全展示映射。
fn decision_label(decision: Decision) -> &'static str {
    match decision {
        Decision::Blocked => "阻塞",
        Decision::AwaitRequirementsConfirmation => "确认需求",
        Decision::AwaitStageApproval => "等待审批",
        Decision::WaitForStart => "等待手动启动",
        Decision::Continue => "自动继续",
        Decision::AwaitAcceptance => "最终验收",
    }
}

/// 按需求、设计、编码和测试的顺序预览 `strategy` 的四个出口。
///
/// 这里固定假设门禁通过。结果仅用于展示，真实运行必须另行获取验证证据。
#[tauri::command]
pub(crate) fn preview_strategy(strategy: StrategyChoice) -> [&'static str; 4] {
    let strategy = match strategy {
        StrategyChoice::Auto => Strategy::Automatic,
        StrategyChoice::Review => Strategy::StageReview,
        StrategyChoice::Step => Strategy::SingleStep,
    };
    [
        Stage::Requirements,
        Stage::Design,
        Stage::Implementation,
        Stage::Test,
    ]
    .map(|stage| decision_label(stage_exit(stage, strategy, true)))
}

/// 允许交给系统默认程序打开的链接协议，其余协议一律拒绝。
const EXTERNAL_SCHEMES: &[&str] = &["http", "https", "mailto"];

/// 打开关于页中的外部链接（GitHub、Gitee 仓库与联系邮箱）。
///
/// 界面不直接让 WebView 导航到外站，而是统一调用本命令，由系统默认浏览器或
/// 邮件客户端处理。链接先经过 [`validate_external_url`] 白名单校验，再以独立
/// 参数启动平台打开器，不经过 shell 解释，避免借链接注入系统命令。
///
/// # Errors
///
/// 协议不在白名单、URL 结构不完整、含控制字符或系统打开器无法启动时，
/// 返回可直接显示的中文提示。
#[tauri::command]
pub(crate) fn open_external(url: String) -> Result<(), String> {
    let target = validate_external_url(&url)?;
    launch_external(&target)
}

/// 校验外部链接形态，返回去除首尾空白后的规范文本。
///
/// 网页链接（http/https）必须包含主机名；邮箱链接（mailto）必须包含
/// `本地名@域名` 且域名含点。`file:`、`javascript:`、`data:` 等协议与
/// 缺少协议的字符串均被拒绝。
///
/// # Errors
///
/// 输入为空、含控制字符或双引号、协议非法、协议不在白名单或结构不完整时
/// 返回中文错误，错误文案可直接展示给用户。
fn validate_external_url(url: &str) -> Result<String, String> {
    let target = url.trim();
    if target.is_empty() || target.chars().any(|c| c.is_control() || c == '"') {
        return Err("链接为空或包含非法字符，已阻止打开。".into());
    }
    let (scheme, rest) = target
        .split_once(':')
        .ok_or_else(|| "链接缺少协议，已阻止打开。".to_string())?;
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return Err("链接协议无效，已阻止打开。".into());
    }
    if !EXTERNAL_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()) {
        return Err("仅支持打开网页（http/https）或邮箱（mailto）链接。".into());
    }
    if scheme.eq_ignore_ascii_case("mailto") {
        // 去掉 ?subject= 等邮件头参数后再校验收件人。
        let address = rest.split(['?', '#']).next().unwrap_or_default();
        let mut parts = address.splitn(2, '@');
        let local = parts.next().unwrap_or_default();
        let domain = parts.next().unwrap_or_default();
        if local.is_empty()
            || !domain.contains('.')
            || domain.starts_with('.')
            || domain.ends_with('.')
        {
            return Err("邮箱地址无效，已阻止打开。".into());
        }
    } else {
        let authority = rest
            .strip_prefix("//")
            .ok_or_else(|| "网页链接格式无效，缺少主机名。".to_string())?;
        let host = authority.split(['/', '?', '#']).next().unwrap_or_default();
        // 剥离可能存在的 userinfo@ 与 :端口，只校验主机部分非空。
        let host_part = host.rsplit('@').next().unwrap_or(host);
        let hostname = host_part.split(':').next().unwrap_or(host_part);
        if hostname.is_empty() {
            return Err("网页链接缺少主机名，已阻止打开。".into());
        }
    }
    Ok(target.to_string())
}

/// 按平台启动系统默认打开器。只判断进程能否启动，不等待也不检查退出状态，
/// 与日志目录打开策略一致：部分系统的打开器即使成功也可能返回非零退出码。
///
/// # Errors
///
/// 打开器进程无法创建时记录英文警告并返回中文提示。
fn launch_external(target: &str) -> Result<(), String> {
    let launched = if cfg!(target_os = "windows") {
        // rundll32 的 FileProtocolHandler 按协议分派默认浏览器或邮件客户端；
        // 链接作为单个 argv 传入，不经过 cmd.exe，规避命令拼接注入。
        std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", target])
            .spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(target).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(target).spawn()
    };
    launched.map(|_| ()).map_err(|error| {
        crate::log_warn!("Failed to launch external link handler: {error}");
        "无法调用系统打开程序，请检查默认浏览器或邮件客户端设置。".to_string()
    })
}

#[cfg(test)]
mod tests {
    //! IPC 协议和中文输出回归，不需要启动 WebView。
    use super::*;

    /// 所有合法短名称按协议映射到内核，未知策略不得隐式降级为自动流。
    #[test]
    fn preview_validates_inputs_and_orders_actions() {
        for (name, action) in [
            ("auto", "自动继续"),
            ("review", "等待审批"),
            ("step", "等待手动启动"),
        ] {
            let choice = serde_json::from_value(serde_json::json!(name)).unwrap();
            assert_eq!(
                preview_strategy(choice),
                ["确认需求", action, action, "最终验收"]
            );
        }
        assert!(serde_json::from_str::<StrategyChoice>(r#""unknown""#).is_err());
    }

    /// 外链只放行 http/https/mailto，且网页须有主机、邮箱须有完整域名，
    /// 危险协议和畸形地址一律拒绝。
    #[test]
    fn external_url_validation_uses_scheme_allowlist_and_shape_checks() {
        for valid in [
            "https://github.com/ChiangyangNPU/spec-pilot",
            "http://gitee.com/chiangyangNPU/spec-pilot",
            "mailto:chiangyangnpu@163.com",
            "  https://example.org/path?q=1#frag  ",
            "mailto:user.name@sub.example.com?subject=hi",
        ] {
            assert!(
                validate_external_url(valid).is_ok(),
                "valid link should be accepted: {valid}"
            );
        }
        for invalid in [
            "",
            "   ",
            "javascript:alert(1)",
            "file:///C:/Windows/win.ini",
            "data:text/html,<script>alert(1)</script>",
            "https://",
            "not-a-link",
            "mailto:nobody",
            "mailto:a@",
            "mailto:a@example",
            "https://example.org/\nSet-Cookie:x",
            "https://example.org/\"quoted",
        ] {
            assert!(
                validate_external_url(invalid).is_err(),
                "invalid link should be rejected: {invalid:?}"
            );
        }
    }
}

/// 在后台生成两份内存文本的差异。无路径参数、磁盘写入或执行权限。
///
/// # Errors
/// 文本超限或计算线程异常时不返回部分结果。
#[tauri::command]
pub(crate) async fn compare_text(
    before: String,
    after: String,
) -> Result<specpilot_core::diff::Diff, String> {
    tauri::async_runtime::spawn_blocking(move || specpilot_core::diff::compare(&before, &after))
        .await
        .map_err(|_| "差异计算中断。")?
}
