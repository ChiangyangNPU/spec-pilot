//! Rust CLI 模板的桌面边界。工作区写入和本机执行分开授权。
use crate::{probe::ProbeState, project::with_project};
use specpilot_storage::{
    operation::Ticket,
    pipeline::{execute, Pipeline, Publication, Review, RunContext},
};
use tauri::{ipc::Channel, AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

/// 流水线专用取消命名空间，与自检和 Agent 独立。
#[derive(Default)]
pub(crate) struct PipelineState(ProbeState);

/// 在相同锁内读取、发布单份产物或变更集或提交人工新指引。超过窗口可编辑上限的
/// 文件只返回名称与大小，正文在送出前清空。
///
/// # Errors
/// 多项操作、无效编号、旧版本、不可写目标或无效指引均拒绝。
#[tauri::command]
pub(crate) async fn pipeline(
    app: AppHandle,
    selection: u32,
    ticket: Option<Ticket>,
    change: Option<Publication>,
    changes: Option<Vec<Publication>>,
    guidance: Option<String>,
) -> Result<Pipeline, String> {
    with_project(app, selection, move |root, store| {
        match (ticket, change, changes, guidance) {
            (None, None, None, None) => {}
            (Some(key), None, Some(files), None) => store.publish_set(root, key, files)?,
            (Some(key), Some(file), None, None) => store.publish_artifact(root, key, file)?,
            (Some(key), None, None, Some(note)) => store.guide_pipeline(key, note)?,
            _ => return Err("请单独提交一项有效操作。".into()),
        }
        // 超大正文不送入窗口，避免整份装入文本框卡住界面。
        let mut view = store.pipeline(root)?;
        view.withhold_oversized();
        Ok(view)
    })
    .await
}

/// 用户确认实际编译入口、读写范围与系统权限后，在后台重新核验并运行。
///
/// # Errors
/// 拒绝、目录切换、输入漂移、工具失败或取消时不签发通过结论。
#[tauri::command]
pub(crate) async fn run_pipeline(
    window: WebviewWindow,
    debug: Option<crate::debug::DebugPlan>,
    selection: u32,
    ticket: Ticket,
    review: Review,
    on_started: Channel<u32>,
    on_text: Channel<crate::nodes::Output>,
) -> Result<String, String> {
    let run = window.state::<PipelineState>().0.begin()?;
    let run_id = run.id;
    crate::log_info!(
        "pipeline run requested: run={run_id}, selection={selection}, debug_session={}",
        debug.is_some()
    );
    let debugger = debug
        .map(|plan| {
            window
                .state::<crate::debug::DebugState>()
                .start(run.id, plan)
        })
        .transpose()?;
    let checking = debugger.clone();
    let app = window.app_handle().clone();
    let expected = ticket.expected;
    let revision = review.revision.clone();
    let keep = review.keep;
    let resume = review.resume.clone();
    // 构造授权摘要只读所选项目，真正派发仍重新获取锁并复核版本。
    let notice = with_project(app.clone(), selection, move |root, store| {
        let p = store.pipeline(root)?;
        let mut extra = String::new();
        if let Some(controller) = checking {
            controller.plan.validate(&p.route)?;
            extra = format!(
                "真实调试 · 首节点前暂停，按序执行。输入与回复预览显示在本机窗口。断点 {}\n",
                controller
                    .plan
                    .points
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("、")
            );
        }
        Ok(extra + &execution_notice(root, p, expected, revision, keep, resume)?)
    })
    .await?;
    let host = crate::nodes::DesktopNodes {
        debugger,
        window: window.clone(),
        output: on_text.clone(),
    };
    let allowed = tauri::async_runtime::spawn_blocking(move || {
        window
            .dialog()
            .message(notice)
            .parent(&window)
            .title("授权本次本机执行？")
            .buttons(MessageDialogButtons::OkCancel)
            .blocking_show()
    })
    .await
    .map_err(|_| "未取得授权。")?;
    if !allowed {
        crate::log_info!("pipeline authorization declined by user: run={run_id}");
        return Err("未授权执行。".into());
    }
    crate::log_info!("pipeline authorized by user: run={run_id}, launching execution");
    let outcome = with_project(app, selection, move |root, store| {
        store.operation_with_store(ticket, "Rust CLI", move |flow, store| {
            on_started.send(run.id).map_err(|_| "窗口已关闭。")?;
            // 通道断开后不能再向失去监督的任务派发新命令。
            let emit = |line: &str| {
                if on_text
                    .send(crate::nodes::Output::Command(line.to_owned()))
                    .is_err()
                {
                    run.cancelled
                        .store(true, std::sync::atomic::Ordering::Release);
                }
            };
            execute(
                RunContext {
                    root,
                    store,
                    attempt: expected + 1,
                },
                flow,
                review,
                &run.cancelled,
                emit,
                &host,
            )
        })
    })
    .await;
    match &outcome {
        Ok(_) => crate::log_info!("pipeline run completed: run={run_id}, selection={selection}"),
        Err(error) => crate::log_warn!(
            "pipeline run failed: run={run_id}, selection={selection}, error={error}"
        ),
    }
    outcome
}

/// 只允许撤销当前流水线尝试，用户点击后等待执行器确认终态。
///
/// # Errors
/// 当前进程锁异常时无法确认撤销。
#[tauri::command]
pub(crate) fn cancel_pipeline(state: State<'_, PipelineState>, id: u32) -> Result<bool, String> {
    let result = state.0.cancel(id);
    match &result {
        Ok(matched) => {
            crate::log_info!("pipeline cancel requested: id={id}, active_run_matched={matched}")
        }
        Err(error) => crate::log_warn!("pipeline cancel failed: id={id}, error={error}"),
    }
    result
}

/// 仅查询已选择项目的工作树或同项目历史验收副本，无模型或命令副作用。
///
/// # Errors
/// 目录选择失效、锁冲突、文件异常或历史无法复核时返回原因。
#[tauri::command]
pub(crate) async fn trace_matrix(
    app: AppHandle,
    selection: u32,
    event: Option<i64>,
) -> Result<specpilot_storage::trace::Trace, String> {
    with_project(app, selection, move |root, store| store.trace(root, event)).await
}

/// 比较当前矩阵和同项目较早的交付。目录和归档读取只发生在原生选择限定的项目锁内。
///
/// # Errors
/// 过期选择、不可信签收、版本变化或关联歧义时返回明确原因。
#[tauri::command]
pub(crate) async fn change_impact(
    app: AppHandle,
    selection: u32,
    base: Option<i64>,
    event: Option<i64>,
    revision: String,
) -> Result<specpilot_storage::trace::Impact, String> {
    with_project(app, selection, move |root, store| {
        store.impact(root, base, event, &revision)
    })
    .await
}

/// 诊断所选项目的模板草稿，条件来自合成输入，不申请执行权限或保存版本。
///
/// # Errors
/// 选择或版本过期、模板库不可用时返回可展示的错误。
#[tauri::command]
pub(crate) async fn diagnose_recipe(
    app: AppHandle,
    selection: u32,
    draft: specpilot_core::recipe::Recipe,
) -> Result<specpilot_core::recipe::Diagnosis, String> {
    with_project(app, selection, move |_, store| store.diagnose_recipe(draft)).await
}

/// 处理项目流程模板，预演只读取固定材料，不运行程序。
///
/// # Errors
/// 项目变化、冲突或无效图返回可展示原因。
#[tauri::command]
pub(crate) async fn recipe(
    app: AppHandle,
    selection: u32,
    draft: Option<specpilot_core::recipe::Recipe>,
    version: Option<i64>,
    layout: Option<specpilot_storage::layout::Layout>,
    save: bool,
) -> Result<
    (
        specpilot_core::recipe::Recipe,
        Option<specpilot_core::recipe::Route>,
        Option<specpilot_storage::layout::State>,
    ),
    String,
> {
    with_project(app, selection, move |root, store| {
        if let Some(v) = version {
            if save || draft.is_some() || layout.is_some() {
                return Err("查看历史版本不能同时提交草稿。".into());
            }
            return Ok((store.recipe_version(v)?, None, None));
        }
        let (graph, route) = store.recipe_with_layout(root, draft, save, layout)?;
        // 损坏的本机视图不能阻碍打开、预演或另存流程。
        let state = if route.is_none() {
            store.layout(&graph).ok()
        } else {
            None
        };
        Ok((graph, route, state))
    })
    .await
}

/// 清除所选项目的本机断点，保持运行事件、正式材料与审阅内容不变。
///
/// # Errors
/// 选择过期、运行冲突或数据库不可写时拒绝清除。
#[tauri::command]
pub(crate) async fn clear_resume(
    app: AppHandle,
    selection: u32,
    expected: i64,
) -> Result<(), String> {
    with_project(app, selection, move |_, store| store.clear_resume(expected)).await
}

/// 由原生宿主解释冻结计划和恢复范围，用户在发起任何真实命令前可拒绝本轮。
///
/// # Errors
/// 输入过期、断点无效、节点不存在、条件阻断或编译器不可用时不展示授权。
fn execution_notice(
    root: &std::path::Path,
    p: Pipeline,
    expected: i64,
    revision: String,
    keep: bool,
    resume: Option<String>,
) -> Result<String, String> {
    if p.version != expected || p.revision != revision {
        return Err("输入已变化，请刷新。".into());
    }
    if !p.route.allowed {
        return Err("流程分支阻断执行，请刷新查看检查结果。".into());
    }
    if let Some(id) = &resume {
        if !keep
            || !p.recovery.is_some_and(|r| r.valid)
            || (id != "Continue" && !p.route.jobs.iter().any(|j| &j.id == id))
        {
            return Err("断点或重试目标已失效，请刷新。".into());
        }
    }
    let privacy = match resume {
        Some(target) => {
            format!("恢复断点 · {target}。复用已复核的有效结果，继续在本机明文保存回复。")
        }
        None if keep => "替换旧断点，并允许在本机明文保存有效回复。".into(),
        None => "从头执行，清除旧断点，本轮不保存模型回复。".into(),
    };
    let compiler = specpilot_executor::rust_runner::compiler()?;
    let mode = if let Some(name) = p.package {
        let vendor = if p.names.iter().any(|n| n == "Cargo.lock") {
            "包含只读 vendor 依赖和锁文件，请核对第三方代码与授权。"
        } else {
            ""
        };
        format!(
            "Cargo 包 {name} · 入口 {} · {} 份输入 · 离线构建并执行全部成员测试。{vendor}",
            p.names[8],
            p.names.len() - 8
        )
    } else {
        "单文件 src/main.rs · 编译和单测".into()
    };
    let scope = if p.behavior {
        "执行冻结用例并创建或替换 docs/06-test-report.md。"
    } else {
        "本次只编译和运行单元测试。"
    };
    let count = p
        .route
        .jobs
        .iter()
        .filter(|job| matches!(job.task, specpilot_core::node::Task::Agent(_)))
        .count();
    let agents = format!(
        "最多 {count} 个 Agent 请求，可能产生费用。另有 {} 个命令或审批。逐项原生确认后才执行。",
        p.route.jobs.len() - count
    );
    Ok(format!("项目 {}\n运行 #{} · {}\n编译器 {}\n临时目录执行 {mode}。{scope}\n\n被测代码具有当前用户权限，可能访问网络或修改本机文件。仅对已核对的可信源码授权。{agents}\n{privacy}",root.display(),p.run,p.revision,compiler.display()))
}

/// 根据项目选择号更新当前模板的本机布局，不授予执行能力。
///
/// # Errors
/// 过期选择、修订冲突及无效节点位置由项目库拒绝。
#[tauri::command]
pub(crate) async fn save_layout(
    app: AppHandle,
    selection: u32,
    version: i64,
    expected: i64,
    layout: specpilot_storage::layout::Layout,
) -> Result<i64, String> {
    with_project(app, selection, move |_, store| {
        store.save_layout(version, expected, &layout)
    })
    .await
}

/// 供编辑、预演和回放共用的静态节点定义。无需选择项目或取得文件权限。
///
/// # Errors
/// 内置目录解码或校验失败时拒绝提供可用于编辑的定义。
#[tauri::command]
pub(crate) fn node_registry() -> Result<&'static [specpilot_core::registry::Definition], String> {
    specpilot_core::registry::definitions()
}

/// 在当前选择的项目管理自定义声明，仅返回本机目录。
///
/// # Errors
/// 选择已变化、声明无效、修订冲突或项目库异常时拒绝。
#[tauri::command]
pub(crate) async fn blueprints(
    app: AppHandle,
    selection: u32,
    request: Option<specpilot_storage::blueprints::Request>,
) -> Result<Vec<specpilot_storage::blueprints::Entry>, String> {
    with_project(app, selection, move |_, store| store.blueprints(request)).await
}

/// 无副作用编译实例，实际来源和执行资格仍在保存、预演及运行时按图复核。
///
/// # Errors
/// 任务、参数或端口不合规时返回不含正文的提示。
#[tauri::command]
pub(crate) fn compile_instance(
    instance: specpilot_core::custom::Instance,
) -> Result<specpilot_core::node::AgentSpec, String> {
    instance.compile()
}
