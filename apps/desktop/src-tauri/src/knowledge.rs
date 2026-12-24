//! 项目知识 IPC。只接受宿主选择号、版本与显式编辑意图，不访问用户指定的文件。
use crate::project::with_project;
use specpilot_storage::knowledge::{Knowledge, Request, Revision};
use tauri::AppHandle;

/// 在项目独占锁内读取、修订知识或显式切换活动运行的知识快照。
///
/// # Errors
/// 项目已切换、运行过期、版本冲突或持久化失败时拒绝。
#[tauri::command]
pub(crate) async fn knowledge(
    app: AppHandle,
    selection: u32,
    request: Option<Request>,
) -> Result<Knowledge, String> {
    with_project(app, selection, move |_, store| store.knowledge(request)).await
}

/// 读取指定不可变历史修订，不改变编辑基线和运行的可选版本。
///
/// # Errors
/// 未知项目、非法版本或完整性检查失败时拒绝。
#[tauri::command]
pub(crate) async fn knowledge_revision(
    app: AppHandle,
    selection: u32,
    seq: i64,
) -> Result<Revision, String> {
    with_project(app, selection, move |_, store| {
        store.knowledge_revision(seq)
    })
    .await
}
