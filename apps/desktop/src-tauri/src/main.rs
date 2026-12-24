//! SpecPilot 桌面程序的装配入口。平台命令和配置文件协议分别由独立模块维护。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(missing_docs)]

mod codex;
mod commands;
mod debug;
mod environment;
mod git;
mod knowledge;
mod nodes;
mod pipeline;
mod probe;
mod project;
mod repair;
mod settings;
mod team;
mod templates;
mod updater;

/// 注册设置、预览与应用更新命令，并启动系统事件循环。
///
/// # Panics
///
/// Tauri 运行时无法启动时终止进程。用户配置的读写错误由命令返回给界面处理。
fn main() {
    // 样例进程必须在创建窗口和插件前退出，避免递归启动桌面应用。
    if let Some(code) = specpilot_executor::probe_entry() {
        std::process::exit(code);
    }
    tauri::Builder::default()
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
        .invoke_handler(tauri::generate_handler![
            commands::compare_text,
            commands::load_settings,
            commands::save_settings,
            commands::set_appearance,
            commands::preview_strategy,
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
        .run(tauri::generate_context!())
        .expect("SpecPilot 启动失败");
}
