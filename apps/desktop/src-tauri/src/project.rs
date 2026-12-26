//! 项目路径只来自系统选择器。后续命令携带本次选择编号，不能用显示路径重新授权。
use serde::{Deserialize, Serialize};
use specpilot_core::limits::EDIT_LIMIT;
use specpilot_storage::project::{Node, ProjectStore, ResultKind, Snapshot};
use specpilot_storage::recent::Recent;
use specpilot_workspace::{inspect, ProjectReport};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

/// 一次选择的界面投影。
#[derive(Serialize)]
pub(crate) struct Selection {
    /// 窗口代次，后续命令只认当前值。
    selection: u32,
    /// 最近项目记账失败不应阻塞本次手动选择。
    remembered: bool,
    /// 预检数据，界面展示路径仅供阅读。
    #[serde(flatten)]
    report: ProjectReport,
}

/// 只在当前进程内保存一个活动目录。
#[derive(Default)]
pub(crate) struct ProjectState {
    /// 单调的选择编号。
    next: AtomicU32,
    /// 目录是原生选择结果，清除或更换时撤销旧编号。
    current: Mutex<Option<(u32, PathBuf)>>,
    /// 当前选择专用的临时团队连接，替换目录前先释放凭证。
    pub(crate) team: Mutex<Option<crate::team::Session>>,
}

/// 让用户选择项目并预检，取消时保留上次选择。
///
/// # Errors
/// 拒绝特殊目录、失效路径与后台中断。
#[tauri::command]
pub(crate) async fn choose_project(
    window: WebviewWindow,
    recent: Option<i64>,
) -> Result<Option<Selection>, String> {
    crate::log_info!("project choose requested: reopen_recent_id={recent:?}");
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let base = window.app_handle().path().app_local_data_dir().ok();
        let root = if let Some(id) = recent {
            let base = base.as_deref().ok_or("无法读取最近项目。")?;
            let entry = Recent::list(base, None, None)
                .map_err(|_| "最近项目不可用。")?
                .into_iter()
                .find(|r| r.id == id)
                .ok_or("记录已变化，请刷新。")?;
            if !window
                .dialog()
                .message(format!("重新打开此目录并读取项目清单？\n{}", entry.path))
                .parent(&window)
                .title("确认重新打开")
                .buttons(MessageDialogButtons::OkCancel)
                .blocking_show()
            {
                return Ok(None);
            }
            entry
                .resolve(base)
                .map_err(|_| "目录已变化或失效，请通过选择器重新打开。")?
        } else {
            let selected = window
                .dialog()
                .file()
                .set_parent(&window)
                .set_title("选择项目根目录")
                .blocking_pick_folder();
            let Some(folder) = selected else {
                return Ok(None);
            };
            folder.into_path().map_err(|_| "请选择本机目录。")?
        };
        let state = window.state::<ProjectState>();
        let mut current = state
            .current
            .try_lock()
            .map_err(|_| "项目正在操作，请稍后重试。")?;
        let report =
            inspect(&root).map_err(|_| "无法读取该项目，请检查目录类型和访问权限后重新选择。")?;
        let selection = state.next.fetch_add(1, Ordering::Relaxed);
        let canonical = root.canonicalize().map_err(|_| "目录已变化。")?;
        if recent.is_some() && canonical != root {
            return Err("目录已变化，请重新选择。".into());
        }
        let remembered = base.is_some_and(|dir| Recent::list(&dir, Some(&canonical), None).is_ok());
        *state.team.lock().map_err(|_| "团队连接不可用。")? = None;
        *current = Some((selection, canonical));
        Ok(Some(Selection {
            selection,
            report,
            remembered,
        }))
    })
    .await
    .map_err(|join_error| {
        crate::log_error!("project choose background task aborted: {join_error}");
        "项目预检未完成，请重新选择。".to_string()
    })?;
    match &outcome {
        Ok(Some(selection)) => crate::log_info!(
            "project selected: selection={}, remembered={}",
            selection.selection,
            selection.remembered
        ),
        Ok(None) => crate::log_info!("project choose cancelled by user"),
        Err(error) => crate::log_warn!("project choose failed: {error}"),
    }
    outcome
}

/// 仅清除指定代次，迟到命令不得撤销新项目。
///
/// # Errors
/// 状态锁损坏时不确认清除。
#[tauri::command]
pub(crate) fn forget_project(state: State<'_, ProjectState>, selection: u32) -> Result<(), String> {
    let mut current = state
        .current
        .try_lock()
        .map_err(|_| "项目正在操作，请稍后重试。")?;
    if current.as_ref().is_some_and(|(id, _)| *id == selection) {
        *state.team.lock().map_err(|_| "团队连接不可用。")? = None;
        *current = None
    }
    Ok(())
}

/// 只读节点操作，界面不能指定路径、状态或结果。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Action {
    /// 用于幂等的窗口命令编号。
    command: String,
    /// 上次读取的项目版本。
    expected: i64,
    /// 是否为最新中断或失败节点的新尝试。
    retry: bool,
    /// 固定业务动作。
    node: Node,
}

/// 人工新指引，目标运行和修复日志版本必须仍然匹配。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Guidance {
    /// 所属项目运行。
    run: i64,
    /// 修复日志版本，与项目清单事件序号独立。
    expected: u32,
    /// 本次命令编号。
    command: String,
    /// 不含凭证的人工建议。
    text: String,
}

/// 执行一次只读检查，不解释用户项目的脚本。
fn check(
    root: &Path,
    node: Node,
    blocked: bool,
    flow: Option<&specpilot_core::flow::Flow>,
) -> (ResultKind, String) {
    match node {
        Node::Inventory => match inspect(root) {
            Ok(r) => (
                ResultKind::Finished,
                format!(
                    "发现 {} 份阶段文档，{} 份未确认",
                    r.documents.len(),
                    r.missing.len()
                ),
            ),
            Err(_) => (ResultKind::Failed, "无法重新读取清单".into()),
        },
        Node::Contracts => {
            let docs = specpilot_workspace::documents(root);
            // 只有运行服务留存且仍匹配的证据才可用于预检。仅有 Markdown 时仍然阻塞。
            let source = specpilot_workspace::Source::load(root).ok();
            let mut facts = flow
                .zip(source.as_ref())
                .map(|(f, s)| specpilot_storage::approval::verified(f, &docs, s))
                .unwrap_or_default();
            facts.blocked = blocked;
            let report = docs.evaluate(&facts);
            if docs != specpilot_workspace::documents(root)
                || source != specpilot_workspace::Source::load(root).ok()
            {
                return (
                    ResultKind::Failed,
                    "文档在检查期间发生变化，请重新核对。".into(),
                );
            }
            let result = if report.passed(6) {
                ResultKind::Finished
            } else {
                ResultKind::Blocked
            };
            (result, report.summary())
        }
    }
}

/// 读取项目历史或在相同独占锁下登记、执行并结算一项操作。
///
/// # Errors
/// 已切换项目、旧版本、运行库不可用或任务中断时要求刷新。
#[tauri::command]
pub(crate) async fn project_runs(
    app: AppHandle,
    selection: u32,
    action: Option<Action>,
    guidance: Option<Guidance>,
    before: Option<i64>,
) -> Result<Snapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<ProjectState>();
        let current = state
            .current
            .try_lock()
            .map_err(|_| "项目正在操作，请稍后重试。")?;
        let (_, root) = current
            .as_ref()
            .filter(|(id, _)| *id == selection)
            .ok_or("选择已过期，请重新选择。")?;
        let base = app
            .path()
            .app_local_data_dir()
            .map_err(|_| "无法定位应用数据目录。")?;
        if root.canonicalize().ok().as_ref() != Some(root) {
            return Err("目录已变化，请重新选择。".into());
        }
        let mut store = ProjectStore::open(&base, root).map_err(project_error)?;
        if let Some(g) = guidance {
            if action.is_some() || before.is_some() {
                return Err("指引需单独提交。".into());
            }
            store
                .record_repair(
                    g.run,
                    &g.command,
                    g.expected,
                    &specpilot_core::repair::Change::Guide(g.text),
                )
                .map_err(|_| "指引为空、重复或版本已过期，请核对并刷新。")?;
        }
        if let Some(a) = action {
            let key = store
                .begin(a.node, &a.command, a.expected, a.retry)
                .map_err(|_| "运行状态发生变化，请刷新记录。")?;
            if key.fresh {
                let blocked = !store
                    .active_repairs()
                    .map_err(|_| "修复记录无法验证。")?
                    .is_empty();
                let flow = store.head().map_err(|_| "无法核对研发运行。")?.1;
                let (result, detail) = check(root, a.node, blocked, flow.as_ref());
                store
                    .finish(key, result, &detail)
                    .map_err(|_| "检查结果未保存，请重新打开记录。")?;
            }
        }
        store
            .snapshot(before)
            .map_err(|_| "读取运行记录失败。".into())
    })
    .await
    .map_err(|_| "项目检查已中断。".to_string())?
}

/// 在后台对已选择目录执行一次项目操作，持有代次锁，避免切换后仍向原目录提交。
///
/// # Errors
/// 选择已撤销、目录被替换、存储忙或后台线程退出时拒绝。
pub(crate) async fn with_project<T: Send + 'static>(
    app: AppHandle,
    selection: u32,
    operation: impl FnOnce(&Path, &mut ProjectStore) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<ProjectState>();
        let current = state
            .current
            .try_lock()
            .map_err(|_| "项目正在操作，请稍后重试。")?;
        let (_, root) = current
            .as_ref()
            .filter(|(id, _)| *id == selection)
            .ok_or("选择已过期，请重新选择。")?;
        if root.canonicalize().ok().as_ref() != Some(root) {
            return Err("目录已变化，请重新选择。".into());
        }
        let base = app
            .path()
            .app_local_data_dir()
            .map_err(|_| "无法定位应用数据目录。")?;
        let mut store = ProjectStore::open(&base, root).map_err(project_error)?;
        operation(root, &mut store)
    })
    .await
    .map_err(|join_error| {
        // 仅记录后台任务中断这类 Rust 侧严重错误；业务 Err 原样返回，
        // 关键写命令会补充 run/动作上下文，其余 IPC 失败由前端统一上报。
        crate::log_error!(
            "project operation background task aborted: selection={selection}, error={join_error}"
        );
        "后台项目操作已中断。".to_string()
    })?
}

/// 读取研发运行或执行一次生命周期控制。只读检查有独立的版本。
///
/// # Errors
/// 不接受过期按钮、非法转换和损坏的运行库。
#[tauri::command]
pub(crate) async fn workflow(
    app: AppHandle,
    selection: u32,
    request: Option<specpilot_storage::workflow::Request>,
    before: Option<i64>,
) -> Result<specpilot_storage::workflow::Timeline, String> {
    with_project(app, selection, move |_, store| {
        store
            .workflow(request, before)
            .map_err(|_| "运行已变化或记录不可用，请刷新。".into())
    })
    .await
}

/// 手动读取、存草稿或发布固定需求文件，不接受路径。
///
/// # Errors
/// 原文、草稿或项目代次已变化时要求重新比对。
#[tauri::command]
pub(crate) async fn requirement(
    app: AppHandle,
    selection: u32,
    edit: Option<specpilot_storage::manuscript::Edit>,
) -> Result<specpilot_storage::manuscript::Manuscript, String> {
    with_project(app,selection,move |root,store|{
        let mut view = match edit {Some(change)=>store.edit(root,change),None=>store.manuscript(root)}
            .map_err(|_| String::from("无法读写需求，可能发生外部修改、草稿冲突、文件异常或正文超过窗口可编辑的 4 MiB。请保留输入并重新读取比对。"))?;
        // 超大正文不送入窗口，窗口据此只读展示，磁盘上的文件不受影响。
        view.withhold_oversized();
        Ok(view)
    }).await
}

/// 按当前项目内的修订号读取需求原文。
///
/// # Errors
/// 旧项目、无效修订、损坏内容或超过窗口可编辑上限时拒绝加载。
#[tauri::command]
pub(crate) async fn requirement_revision(
    app: AppHandle,
    selection: u32,
    revision: i64,
) -> Result<String, String> {
    with_project(app, selection, move |_, store| {
        store
            .revision(revision)
            .map_err(|_| "无法验证历史版本。".to_owned())
            .and_then(|text| {
                // 历史修订同样只把可编辑大小的正文送入窗口。
                if text.len() > EDIT_LIMIT {
                    Err(format!(
                        "该修订超过窗口可编辑的 {} MiB，无法载入窗口。",
                        EDIT_LIMIT / 1024 / 1024
                    ))
                } else {
                    Ok(text)
                }
            })
    })
    .await
}

/// 首页只读的项目待办，两个来源独立展示，不包含阶段材料和评论。
#[derive(Serialize)]
pub(crate) struct Inbox {
    /// 目前未终结的本机运行。
    local: Option<specpilot_storage::dashboard::Progress>,
    /// 只使用原生内存会话中的最近一次核对。
    team: crate::team::TeamQueue,
}

/// 在同一选择代次内读取本机运行和团队分工，禁止在待办入口自动连接。
///
/// # Errors
/// 项目过期、其他操作占用或读取运行失败时要求显式刷新。
#[tauri::command]
pub(crate) async fn inbox(app: AppHandle, selection: u32) -> Result<Inbox, String> {
    with_project(app.clone(), selection, move |root, store| {
        let state = app.state::<ProjectState>();
        let active = state.team.try_lock().map_err(|_| "团队操作尚未结束。")?;
        let team = active
            .as_ref()
            .map_or(crate::team::TeamQueue::Offline, |session| {
                session.pending(root)
            });
        let local = store
            .current_progress(root)
            .map_err(|_| "无法核对当前运行，请刷新。")?;
        Ok(Inbox { local, team })
    })
    .await
}

/// 获取或提交活动运行的检查点，复核阶段产物。投票不能启动外部程序。
///
/// # Errors
/// 意见无效、审批材料过时或缺少证据时拒绝。
#[tauri::command]
pub(crate) async fn checkpoint(
    app: AppHandle,
    selection: u32,
    vote: Option<specpilot_storage::approval::Vote>,
) -> Result<Option<specpilot_storage::approval::Checkpoint>, String> {
    with_project(app, selection, move |root, store| {
        store
            .checkpoint(root, vote)
            .map_err(|_| "检查点已变化、意见无效或门禁未通过，请刷新核对。".into())
    })
    .await
}

/// 查看项目历史验收时的固定原文，不读取当前工作树代替副本。
///
/// # Errors
/// 事件不存在或签收摘要不匹配时拒绝显示。
#[tauri::command]
pub(crate) async fn delivery(app: AppHandle, selection: u32, event: i64) -> Result<String, String> {
    with_project(app, selection, move |_, store| {
        store
            .delivery(event)
            .map_err(|_| "交付副本缺失或摘要不符。".into())
    })
    .await
}

/// 将恢复冲突与普通占用区分开，防止用户误以为重试即可覆盖外部编辑。
fn project_error(error: specpilot_storage::StoreError) -> String {
    match error {
        specpilot_storage::StoreError::Recovery => {
            "存在未恢复的变更集。请先备份外部改动，核对冲突文件及写入权限后重新打开。".into()
        }
        _ => "项目记录被占用、不可用或版本不兼容，请刷新。".into(),
    }
}

/// 读取或移除应用级最近项目。移除不会访问记录中的目录。
///
/// # Errors
/// 未知数据库格式、并发移除和后台错误均提示刷新。
#[tauri::command]
pub(crate) async fn recent_projects(
    app: AppHandle,
    remove: Option<i64>,
) -> Result<Vec<Recent>, String> {
    let base = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "无法定位最近项目。")?;
    tauri::async_runtime::spawn_blocking(move || {
        Recent::list(&base, None, remove).map_err(|_| "最近项目不可用，请重新检查。".into())
    })
    .await
    .map_err(|_| "最近项目读取中断。")?
}

/// 只在当前代次的项目库处理主动保存和历史读取，不自动建立 CLI 会话。
///
/// # Errors
/// 无效选择、过期任务和不完整交接需由用户重新核对。
#[tauri::command]
pub(crate) async fn sessions(
    app: AppHandle,
    selection: u32,
    request: Option<specpilot_storage::sessions::Request>,
) -> Result<specpilot_storage::sessions::History, String> {
    with_project(app, selection, move |_, store| store.sessions(request)).await
}

/// 仅查询当前选择的本地节点日志。查询和执行共用项目锁，不接受路径。
///
/// # Errors
/// 选择已过期、执行尚未结束或数据损坏时保留重试入口。
#[tauri::command]
pub(crate) async fn node_logs(
    app: AppHandle,
    selection: u32,
    filter: specpilot_storage::node_logs::Filter,
) -> Result<specpilot_storage::node_logs::Page, String> {
    with_project(app, selection, move |_, store| {
        store
            .node_logs(filter)
            .map_err(|_| "节点日志不可用，请刷新重试。".into())
    })
    .await
}

/// 按已选项目操作角色配置。所有变更只影响之后显式复制出的任务。
///
/// # Errors
/// 拒绝过期选择、非法配置、修订冲突或损坏的本地列表。
#[tauri::command]
pub(crate) async fn profiles(
    app: AppHandle,
    selection: u32,
    request: Option<specpilot_storage::profiles::Request>,
) -> Result<Vec<specpilot_storage::profiles::Entry>, String> {
    with_project(app, selection, move |_, store| store.profiles(request)).await
}

/// 只接受选择号和固定统计范围。统计过程离开窗口线程并复用项目锁。
///
/// # Errors
/// 选择已撤销、项目繁忙或统计来源损坏时拒绝展示不完整数据。
#[tauri::command]
pub(crate) async fn dashboard(
    app: AppHandle,
    selection: u32,
    scope: specpilot_storage::dashboard::Scope,
) -> Result<specpilot_storage::dashboard::Dashboard, String> {
    with_project(app, selection, move |root, store| {
        store
            .dashboard(root, scope)
            .map_err(|_| "项目统计不可用，请核对运行历史与节点日志。".into())
    })
    .await
}
