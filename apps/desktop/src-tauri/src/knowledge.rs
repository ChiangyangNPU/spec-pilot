//! 项目知识 IPC。只接受宿主选择号、版本与显式编辑意图，仅通过原生选择器读取外部文档。
use crate::project::with_project;
use specpilot_core::limits::PROMPT_LIMIT;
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

/// 从原生选择结果读取一份有界文本。只返回不带目录的建议标题与标准化正文。
///
/// # Errors
/// 非普通文件、后缀不符、超过 [`PROMPT_LIMIT`]、非 UTF-8、空白文本或空字符均拒绝。
fn read_document(path: &std::path::Path) -> Result<(String, String), String> {
    use std::{fs, io::Read};
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let meta = fs::symlink_metadata(path).map_err(|_| "无法读取所选文件。")?;
    if !matches!(ext.as_str(), "md" | "markdown" | "txt")
        || !meta.is_file()
        || meta.len() > PROMPT_LIMIT as u64
    {
        return Err("请选择最多 1 MiB 的 Markdown 或 TXT 普通文件。".into());
    }
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|file| file.take(PROMPT_LIMIT as u64 + 1).read_to_string(&mut text))
        .map_err(|_| "无法读取 UTF-8 文本。")?;
    if text.len() > PROMPT_LIMIT || text.contains('\0') {
        return Err("文件超限或包含空字符。".into());
    }
    let body = text
        .strip_prefix('\u{feff}')
        .unwrap_or(&text)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    if body.trim().is_empty() {
        return Err("文件没有可导入的正文。".into());
    }
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| s.len() <= 140 && !s.chars().any(char::is_control))
        .unwrap_or("导入文档");
    Ok((title.into(), body))
}

/// 原生对话框不持有项目锁，选完后核对选择代次再读取，取消不改变项目库。
///
/// # Errors
/// 非本机路径、项目变化或文档无效时保留现有窗口草稿。
#[tauri::command]
pub(crate) async fn preview_knowledge(
    window: tauri::WebviewWindow,
    selection: u32,
) -> Result<Option<(String, String)>, String> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;
    let app = window.app_handle().clone();
    let choice = tauri::async_runtime::spawn_blocking(move || {
        window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("选择项目知识文档")
            .add_filter("Markdown 或纯文本", &["md", "markdown", "txt"])
            .blocking_pick_file()
    })
    .await
    .map_err(|_| "选择文件中断。")?;
    let Some(file) = choice else { return Ok(None) };
    let path = file.into_path().map_err(|_| "请选择本机文档。")?;
    with_project(app, selection, move |_, _| read_document(&path).map(Some)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 文本导入兼容 BOM 和混合换行，拒绝链接、二进制、超大文档和伪后缀。
    #[test]
    fn local_documents() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("约定.MD");
        std::fs::write(&file, "\u{feff}一\r\n二\r三").unwrap();
        assert_eq!(
            read_document(&file).unwrap(),
            ("约定".into(), "一\n二\n三".into())
        );
        #[cfg(unix)]
        {
            let link = dir.path().join("link.md");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(read_document(&link).is_err());
        }
        for data in [vec![0xff], vec![0], vec![32], vec![65; PROMPT_LIMIT + 1]] {
            std::fs::write(&file, data).unwrap();
            assert!(read_document(&file).is_err());
        }
        let other = dir.path().join("other.json");
        std::fs::write(&other, "{}").unwrap();
        assert!(read_document(&other).is_err());
    }
}
