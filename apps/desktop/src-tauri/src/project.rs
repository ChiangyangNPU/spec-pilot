//! 项目选择命令。仅接受系统选择器的结果，页面无权直接提交本机路径。

use specpilot_workspace::{inspect, ProjectReport};
use tauri::WebviewWindow;
use tauri_plugin_dialog::DialogExt;

/// 让用户选择单个项目，返回只读清单。取消时返回空值，由界面保留上一次选择。
/// 在阻塞线程池等待目录选择器，避免阻塞窗口事件循环。
///
/// # Errors
///
/// 非本机路径、目录不可列举或任务中断时返回可重试提示，不回显底层系统错误。
#[tauri::command]
pub(crate) async fn choose_project(window: WebviewWindow) -> Result<Option<ProjectReport>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let selected = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("选择项目根目录")
            .blocking_pick_folder();
        let Some(folder) = selected else {
            return Ok(None);
        };
        let root = folder.into_path().map_err(|_| "请选择本机目录。")?;
        inspect(&root)
            .map(Some)
            .map_err(|_| "无法读取该项目，请检查目录类型和访问权限后重新选择。".into())
    })
    .await
    .map_err(|_| "项目预检未完成，请重新选择。".to_string())?
}
