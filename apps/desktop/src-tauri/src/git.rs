//! Git 面板的授权边界。检查与每次写入分别确认，旧快照不能用于新目录或重放动作。
use crate::project::with_project;
use specpilot_core::flow::Life;
use specpilot_executor::git::{Action, Repository, Snapshot};
use std::sync::Mutex;
use tauri::{Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

/// 在应用进程内只保留最后一次展示的快照。
#[derive(Default)]
pub(crate) struct GitState {
    /// 应用内单调递增的检查序号。
    next: u32,
    /// 写入请求消费当前预览。
    last: Option<Preview>,
}

/// 检查编号、项目选择与程序路径一起绑定。
struct Preview {
    /// 原生选定的项目代次。
    selection: u32,
    /// 确认过的本机入口。
    repo: Repository,
    /// 审阅期间只读的内容。
    snapshot: Snapshot,
}

/// 新预览给出一次性操作票据。切换分支后同步首页清单。
#[derive(serde::Serialize)]
pub(crate) struct View {
    /// 后端授权序号。
    token: u32,
    /// 原生读取的仓库状态。
    snapshot: Snapshot,
    /// Git 实际结果，不含外部进程原始日志。
    message: String,
    /// 分支变更后需要刷新文档预检。
    report: Option<specpilot_workspace::ProjectReport>,
}

/// 固定授权提示，只有系统确认才能发起检查或单次写入。
fn confirm(window: &WebviewWindow, notice: String) -> bool {
    window
        .dialog()
        .message(notice)
        .parent(window)
        .title("确认本次 Git 操作？")
        .buttons(MessageDialogButtons::OkCancel)
        .blocking_show()
}

/// 仅处理已选仓库，命令不会从页面接收路径或补丁。进程和对话框都在项目锁内。
///
/// # Errors
/// 未确认、快照过期、活动运行中切换分支或 Git 故障需刷新实际状态。
#[tauri::command]
pub(crate) async fn git_workspace(
    window: WebviewWindow,
    selection: u32,
    token: Option<u32>,
    action: Option<Action>,
) -> Result<View, String> {
    // 无 action 的调用是高频只读刷新，不写日志；仅记录会改变工作区的动作请求。
    if action.is_some() {
        crate::log_info!(
            "git workspace action requested: selection={selection}, review_token={token:?}"
        );
    }
    let outcome = with_project(
        window.app_handle().clone(),
        selection,
        move |root, store| transact(window, selection, token, action, root, store),
    )
    .await;
    if let Err(error) = &outcome {
        crate::log_warn!("git workspace action failed: selection={selection}, error={error}");
    }
    outcome
}

/// 先消费审阅票据，再核对写操作与当前运行是否兼容。拒绝后也必须重新读取。
///
/// # Errors
/// 原生确认、Git 或复核失败时保留实际磁盘状态，不向窗口发新票据。
fn transact(
    window: WebviewWindow,
    selection: u32,
    token: Option<u32>,
    action: Option<Action>,
    root: &std::path::Path,
    store: &specpilot_storage::project::ProjectStore,
) -> Result<View, String> {
    let state = window.state::<Mutex<GitState>>();
    let mut state = state.try_lock().map_err(|_| "Git 工作区正在操作。")?;
    let switching = matches!(action, Some(Action::Switch(_) | Action::Create(_)));
    let (repo, message) = match (token, action) {
        (None, None) => {
            let repo = Repository::locate(root)?;
            if !confirm(&window,format!("{}\n{}\n读取分支、工作树、文件状态与差异。Git 配置和过滤器可能启动本机程序，请只检查可信仓库。",repo.program.display(),root.display())){return Err("已取消检查。".into())}
            (repo, "已刷新工作区。".into())
        }
        (Some(t), Some(a)) if t == state.next => {
            let old = state
                .last
                .take()
                .filter(|p| p.selection == selection)
                .ok_or("请重新检查工作区。")?;
            if switching
                && store
                    .head()
                    .map_err(|_| "无法核对运行。")?
                    .1
                    .is_some_and(|f| matches!(f.status, Life::Active | Life::Paused))
            {
                return Err("当前有未结束的运行，可改用独立工作树。".into());
            }
            let detail = old.repo.describe(&old.snapshot, &a)?;
            if !confirm(&window,format!("{}\n{}\n{} · {}\n\n{detail}\n\n仓库过滤器和钩子可能执行本机代码。请仅在可信仓库确认。",old.repo.program.display(),root.display(),old.snapshot.branch,old.snapshot.head)){
                    return Err("已放弃本次操作。".into())
                }
            let message = old.repo.apply(&old.snapshot, &a)?;
            (old.repo, message)
        }
        _ => return Err("操作已过期，请重新检查。".into()),
    };
    let snapshot = repo
        .inspect()
        .map_err(|reason| format!("{message} 请核对实际状态。{reason}"))?;
    let report = if switching {
        Some(specpilot_workspace::inspect(root).map_err(|_| "分支已切换，请重新打开项目。")?)
    } else {
        None
    };
    state.next = state.next.checked_add(1).ok_or("请重启应用。")?;
    state.last = Some(Preview {
        selection,
        repo,
        snapshot: snapshot.clone(),
    });
    Ok(View {
        token: state.next,
        snapshot,
        message,
        report,
    })
}
