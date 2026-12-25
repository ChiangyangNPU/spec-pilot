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
