//! 模板文件只通过原生选择器读写。确认时消费原先核对的内存内容，防止路径或内容被替换。
use crate::project::with_project;
use specpilot_core::{
    recipe::Recipe,
    template::{TemplateBundle, MAX_BYTES},
};
use specpilot_storage::template::TemplateEntry;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

/// 本进程最近一次经过完整验证的文件选择。
struct PendingImport {
    /// 只用来匹配原生预览。
    id: u32,
    /// 目标项目的选择代次。
    selection: u32,
    /// 预览时项目内最新模板号。
    expected: i64,
    /// 保持原始定义，提交时重新计算本地映射。
    bundle: TemplateBundle,
}

/// 多窗口共用一个待确认名额。后一次有效预览会替换前一次。
#[derive(Default)]
pub(crate) struct ImportState {
    /// 进程内递增，不能在应用重启后恢复。
    next: AtomicU32,
    /// 只在保存或消费计划时短暂持锁。
    pending: Mutex<Option<PendingImport>>,
}

impl ImportState {
    /// 从内存取得唯一匹配的计划并立即消费，过期确认不得删除他人的预览。
    ///
    /// # Errors
    /// 编号失效、目标选择不符或互斥锁异常时拒绝操作。
    fn consume(&self, selection: u32, id: u32) -> Result<PendingImport, String> {
        let mut guard = self.pending.lock().map_err(|_| "模板预览不可用。")?;
        if !guard
            .as_ref()
            .is_some_and(|p| p.selection == selection && p.id == id)
        {
            return Err("模板预览已过期，请重新选择。".into());
        }
        guard.take().ok_or_else(|| "缺少模板预览。".into())
    }
}

/// 只读一个有界的本机普通文件，读取时再次限制字节数以处理外部追加。
///
/// # Errors
/// 链接、目录、超限、读失败或非法格式均不得进入预览。
fn read_bundle(path: &Path) -> Result<TemplateBundle, String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "无法读取所选文件。")?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return Err(format!(
            "请选择最大 {} MiB 的普通 JSON 文件。",
            MAX_BYTES / 1024 / 1024
        ));
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut data))
        .map_err(|_| "读取模板包失败。")?;
    TemplateBundle::decode(&data)
}

/// 同目录临时文件写完并同步后才新建目标文件，不覆盖已存在的文件。
///
/// # Errors
/// 文件名后缀不正确、目录不可写、目标已存在或同步失败时不报告成功。
fn write_bundle(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return Err("请使用 .json 文件名。".into());
    }
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or("请选择本机目录。")?)
        .map_err(|_| "无法创建临时文件。")?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|_| "无法写入模板包。")?;
    temp.persist_noclobber(path)
        .map_err(|_| "无法保存，请选择尚不存在的新文件名。")?;
    Ok(())
}

/// 查阅当前项目的历史名称和版本。无文件选择或执行副作用。
///
/// # Errors
/// 选择失效、锁冲突或历史损坏时返回可见提示。
#[tauri::command]
pub(crate) async fn template_page(
    app: AppHandle,
    selection: u32,
    before: Option<i64>,
) -> Result<Vec<TemplateEntry>, String> {
    with_project(app, selection, move |_, store| store.template_page(before)).await
}

/// 先取得不可变版本内容，再释放项目锁打开原生另存为窗口。返回假代表用户取消。
///
/// # Errors
/// 版本无效、路径不可用或新文件发布失败时拒绝。
#[tauri::command]
pub(crate) async fn export_template(
    window: WebviewWindow,
    selection: u32,
    version: i64,
) -> Result<bool, String> {
    let bytes = with_project(window.app_handle().clone(), selection, move |_, store| {
        store.template_bundle(version)?.encode()
    })
    .await?;
    tauri::async_runtime::spawn_blocking(move || {
        let choice = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("导出模板包 · 包含任务、节点参数和审批问题")
            .add_filter("模板包", &["json"])
            .set_file_name(format!("specpilot-v{version}.json"))
            .blocking_save_file();
        let Some(file) = choice else { return Ok(false) };
        write_bundle(&file.into_path().map_err(|_| "请选择本机文件。")?, &bytes)?;
        Ok(true)
    })
    .await
    .map_err(|_| "导出中断。")?
}

/// 选取本机模板包并生成目标版号预览。窗口收到只读副本及一次性编号，不能取得本机路径。
///
/// # Errors
/// 文件损坏、项目变化或图不合法时不写入项目。
#[tauri::command]
pub(crate) async fn preview_template(
    window: WebviewWindow,
    state: State<'_, ImportState>,
    selection: u32,
    expected: i64,
) -> Result<Option<(u32, Vec<Recipe>)>, String> {
    let app = window.app_handle().clone();
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        let file = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("选择 SpecPilot 模板包")
            .add_filter("模板包", &["json"])
            .blocking_pick_file();
        let Some(file) = file else {
            return Ok::<_, String>(None);
        };
        read_bundle(&file.into_path().map_err(|_| "请选择本机文件。")?).map(Some)
    })
    .await
    .map_err(|_| "导入中断。")??;
    let Some(bundle) = chosen else {
        return Ok(None);
    };
    let (bundle, plan) = with_project(app, selection, move |root, store| {
        if store.recipe(root, None, false)?.0.version != expected {
            return Err("模板版本已变化，请重新加载。".into());
        }
        let plan = bundle.plan(expected)?;
        Ok((bundle, plan))
    })
    .await?;
    let id = state.next.fetch_add(1, Ordering::Relaxed);
    *state.pending.lock().map_err(|_| "预览暂不可用。")? = Some(PendingImport {
        id,
        selection,
        expected,
        bundle,
    });
    Ok(Some((id, plan)))
}

/// 只接受当前项目和一次性原生编号。不得指定导入路径、替换正文或覆盖旧图。
///
/// # Errors
/// 预览过期、版本冲突或事务失败时需重新选取。
#[tauri::command]
pub(crate) async fn import_template(
    app: AppHandle,
    state: State<'_, ImportState>,
    selection: u32,
    id: u32,
) -> Result<Recipe, String> {
    let pending = state.consume(selection, id)?;
    with_project(app, selection, move |_, store| {
        store.import_templates(pending.expected, &pending.bundle)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 以不存在的新文件导出，不覆盖同名状态，拒绝链接和超限文件。
    #[test]
    fn local_template_files() {
        let root = Recipe {
            version: 1,
            name: "接口核对".into(),
            ..Default::default()
        };
        let body = TemplateBundle::from_project(root, Default::default())
            .unwrap()
            .encode()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.json");
        write_bundle(&path, &body).unwrap();
        assert!(write_bundle(&path, b"bad").is_err());
        assert_eq!(read_bundle(&path).unwrap().encode().unwrap(), body);
        assert!(write_bundle(&dir.path().join("template.txt"), &body).is_err());
        assert!(read_bundle(dir.path()).is_err());
        #[cfg(unix)]
        {
            let link = dir.path().join("link.json");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(read_bundle(&link).is_err());
        }
        fs::write(&path, vec![0; MAX_BYTES + 1]).unwrap();
        assert!(read_bundle(&path).is_err());
    }

    /// 预览凭据绑定项目选择代次并且只能消费一次，过期窗口不能覆盖新预览。
    #[test]
    fn one_use_import() {
        let state = ImportState::default();
        let bundle = TemplateBundle::from_project(
            Recipe {
                version: 1,
                ..Default::default()
            },
            Default::default(),
        )
        .unwrap();
        *state.pending.lock().unwrap() = Some(PendingImport {
            id: 0,
            selection: 1,
            expected: 3,
            bundle,
        });
        assert!(state.consume(0, 0).is_err());
        assert!(state.consume(1, 1).is_err());
        assert_eq!(state.consume(1, 0).unwrap().expected, 3);
        assert!(state.consume(1, 0).is_err());
    }
}
