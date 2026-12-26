//! SpecPilot 桌面程序的装配入口。平台命令和配置文件协议分别由独立模块维护。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(missing_docs)]

mod codex;
mod commands;
mod debug;
mod environment;
mod git;
mod knowledge;
mod logger;
mod nodes;
mod pipeline;
mod probe;
mod project;
mod repair;
mod settings;
mod team;
mod templates;
mod updater;

// setup 闭包通过 Manager::path 读取 Tauri 权威配置目录，trait 必须在作用域内。
use tauri::Manager;

/// 注册设置、预览与应用更新命令，并启动系统事件循环。
///
/// 启动顺序：样例探测进程最先退出；随后在创建任何窗口前初始化文件日志与 panic 钩子，
/// 使启动阶段失败也能落盘；最后装配 Tauri 插件、状态与 IPC 处理器。
///
/// # Panics
///
/// Tauri 运行时无法启动时记录错误日志并终止进程。用户配置的读写错误由命令返回给界面处理。
fn main() {
    // 样例进程必须在创建窗口和插件前退出，避免递归启动桌面应用，也不写 GUI 诊断日志。
    if let Some(code) = specpilot_executor::probe_entry() {
        std::process::exit(code);
    }

    // 日志目录在 Tauri 路径解析之前就需要确定：优先平台标准配置目录，异常时回退临时目录。
    let config_root = logger::default_config_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("specpilot-desktop"));
    // 启动期开关直接读 settings.json；文件缺失或损坏时按“默认开启”处理，保证首次启动可观测。
    let initial_logging = settings::SettingsStore::new(config_root.clone())
        .load()
        .ok()
        .flatten()
        .map(|preferences| preferences.logging)
        .unwrap_or(true);
    logger::init(logger::logs_dir(&config_root), initial_logging);
    logger::install_panic_hook();
    crate::log_info!(
        "SpecPilot desktop starting: version={}, profile={}, os={}, logging={}, config_dir={}",
        env!("CARGO_PKG_VERSION"),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        std::env::consts::OS,
        initial_logging,
        config_root.display()
    );

    let run_result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(codex::CodexState::default())
        .manage(project::ProjectState::default())
        .manage(std::sync::Mutex::new(git::GitState::default()))
        .manage(probe::ProbeState::default())
        .manage(pipeline::PipelineState::default())
        .manage(debug::DebugState::default())
        .manage(templates::ImportState::default())
        .manage(updater::UpdateState::default())
        .setup(|app| {
            // Windows/Linux 隐藏系统标题栏，由页面顶部的自绘标题栏（ui/titlebar.js）承接
            // 拖拽、双击最大化与最小化/关闭按钮，使标题栏颜色直接跟随主题变量，避免与
            // 内容区色差。此处在窗口首次 show（前端 set_appearance）之前执行，不会闪现原
            // 生标题栏。macOS 保留红绿灯，由 tauri.conf.json 的 Overlay + hiddenTitle 让
            // 网页内容延伸到标题栏区域，并由前端为红绿灯预留左侧空间。
            #[cfg(not(target_os = "macos"))]
            if let Some(main_window) = app.get_webview_window("main") {
                if let Err(error) = main_window.set_decorations(false) {
                    crate::log_warn!("Failed to hide native title bar: {error}");
                }
            }
            // Tauri 权威路径与启动期按平台规则推导的路径应当一致；记录实际值便于排查目录问题。
            match app.path().app_config_dir() {
                Ok(dir) => {
                    crate::log_info!("Tauri setup complete: app_config_dir={}", dir.display())
                }
                Err(error) => crate::log_warn!("Tauri app_config_dir unavailable: {error}"),
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::compare_text,
            commands::load_settings,
            commands::save_settings,
            commands::set_appearance,
            commands::preview_strategy,
            commands::open_external,
            logger::open_logs_dir,
            logger::report_frontend_log,
            repair::preview_repair,
            environment::inspect_environment,
            codex::check_codex,
            codex::agent_turn,
            codex::agent_schedule,
            codex::draft_stage,
            codex::cancel_codex,
            probe::run_probe,
            probe::cancel_probe,
            probe::probe_history,
            git::git_workspace,
            project::recent_projects,
            project::sessions,
            project::choose_project,
            team::team_sync,
            team::team_bookmarks,
            project::project_runs,
            project::inbox,
            project::dashboard,
            project::workflow,
            project::node_logs,
            project::profiles,
            knowledge::preview_knowledge,
            knowledge::knowledge,
            knowledge::knowledge_revision,
            project::checkpoint,
            project::delivery,
            pipeline::trace_matrix,
            pipeline::change_impact,
            pipeline::diagnose_recipe,
            pipeline::recipe,
            pipeline::node_registry,
            pipeline::compile_instance,
            pipeline::blueprints,
            pipeline::save_layout,
            templates::template_page,
            templates::export_template,
            templates::preview_template,
            templates::import_template,
            pipeline::pipeline,
            pipeline::clear_resume,
            pipeline::run_pipeline,
            debug::debug_resume,
            pipeline::cancel_pipeline,
            project::requirement,
            project::requirement_revision,
            project::forget_project,
            updater::update_info,
            updater::check_update,
            updater::install_update
        ])
        .run(tauri::generate_context!());

    if let Err(error) = run_result {
        // 运行时启动失败（如上下文或插件错误）必须落盘，再维持原有的终止与提示行为。
        crate::log_error!("Tauri runtime failed to start: {error}");
        panic!("SpecPilot 启动失败: {error}");
    }
}
