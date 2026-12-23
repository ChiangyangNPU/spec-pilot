//! SpecPilot 桌面程序的装配入口。平台命令和配置文件协议分别由独立模块维护。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(missing_docs)]

mod commands;
mod environment;
mod project;
mod settings;
mod updater;

/// 注册设置、预览与应用更新命令，并启动系统事件循环。
///
/// # Panics
///
/// Tauri 运行时无法启动时终止进程。用户配置的读写错误由命令返回给界面处理。
fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updater::UpdateState::default())
        .invoke_handler(tauri::generate_handler![
            commands::load_settings,
            commands::save_settings,
            commands::set_appearance,
            commands::preview_strategy,
            environment::inspect_environment,
            project::choose_project,
            updater::update_info,
            updater::check_update,
            updater::install_update
        ])
        .run(tauri::generate_context!())
        .expect("SpecPilot 启动失败");
}
