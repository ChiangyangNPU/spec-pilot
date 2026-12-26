//! 自托管连接只由用户选择。凭证留在原生进程，页面只能提交当前项目的显式意图。
use crate::project::{with_project, ProjectState};
use serde::{Deserialize, Serialize};
use specpilot_core::{
    audit::valid_hex,
    limits::{TEAM_CONNECT_TIMEOUT, TEAM_RESPONSE_LIMIT, TEAM_TIMEOUT},
    team::{
        allowed_origin, member_name, Assignment, Change, Decision, Intent, Link, Note, Request,
        Task, Workspace,
    },
};
use specpilot_executor::git::Repository;
use std::{io::Read, path::Path};
use tauri::{Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

/// 连接和最近一次成功读取的版本只在当前项目选择期间有效。
pub(crate) struct Session {
    /// 文件对端及身份。
    link: Link,
    /// 最近一次成功响应中的项目名称，仅供用户主动收藏。
    name: String,
    /// 出错或提交后须重新核对。
    version: Option<i64>,
    /// 与最后一次响应绑定的完整提交号，窗口不能覆盖。
    commit: Option<String>,
    /// 最后一次发给此窗口的最新评论序号，用于服务端并发比较。
    seen: i64,
    /// 只在最近一次请求成功时存在的个人待办摘要。
    assignment: Option<Assignment>,
}

/// 本机待办的团队来源，将未连接与失效明确分开，避免误报已经处理完毕。
#[derive(Serialize, Debug, PartialEq, Eq)]
pub(crate) enum TeamQueue {
    /// 未选择团队空间。
    Offline,
    /// 上次请求失败，需用户手动核对。
    Stale,
    /// 最后一次手动核对的事件和本人分工。
    Checked {
        /// 空间事件号。
        version: i64,
        /// 当前分工，空表示无需本人处理。
        task: Option<Task>,
    },
}

impl Session {
    /// 只读上次核对和本地文件，不调用 Git、HTTP 或授权对话框。不可读视为材料待核对。
    pub(crate) fn pending(&self, root: &Path) -> TeamQueue {
        match self.version {
            None => TeamQueue::Stale,
            Some(version) => TeamQueue::Checked {
                version,
                task: self
                    .assignment
                    .as_ref()
                    .map(|item| item.resolve(local(root).ok().flatten().as_deref())),
            },
        }
    }
}

/// 页面动作不包含端点、令牌、路径或发布者。
#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub(crate) enum Action {
    /// 用户选择本机连接文件并同意访问。
    Connect,
    /// 按编号选定书签后重新选文件，不能从页面提供原点。
    Reconnect {
        /// 当前项目的书签编号。
        id: i64,
    },
    /// 读远端后重新核对本机摘要。
    Refresh,
    /// 释放本机连接，不访问远端。
    Leave,
    /// 当前指派双方可发送单条公开意见。
    Comment {
        /// 所见空间事件。
        expected: i64,
        /// 当前本机需求摘要。
        revision: String,
        /// 明确撰写的内容和条目。
        note: Note,
    },
    /// 针对当前发布发起问题、引用回复或处置。
    Discuss {
        /// 最新核对的任务号。
        expected: i64,
        /// 当前正式需求摘要。
        revision: String,
        /// 用户拟提交的变更。
        change: Change,
    },
    /// 返修后向原评审人重新送审，关联策略由会话决定。
    Resubmit {
        /// 所见退回版本。
        expected: i64,
        /// 新需求摘要。
        revision: String,
        /// 确认框与服务端均需核对的原评审人。
        reviewer: String,
    },
    /// 对当前任务指派或提交具名决定。
    Review {
        /// 读取时的最新空间事件。
        expected: i64,
        /// 本机与空间共同的摘要。
        revision: String,
        /// 交给服务端按身份复核。
        decision: Decision,
    },
    /// 分享前显式读取 Git，页面无权提供提交号或文件路径。
    PublishGit {
        /// 所见空间版本。
        expected: i64,
        /// 所见正式文件摘要。
        revision: String,
    },
    /// 发布当前正式需求版本。
    Publish {
        /// 最近一次核对得到的事件号。
        expected: i64,
        /// 页面所见的本机摘要，发送前从正式文件复读。
        revision: String,
    },
}

/// 页面仅获得服务原点、团队历史和本机摘要。
#[derive(Serialize)]
pub(crate) struct View {
    /// 仅指定的评审人可在本机核对已匹配的正式文件，绝不进入网络请求。
    material: Option<String>,
    /// 可评论时返回可选的唯一编号列表，空列表仍能评论整份需求。
    targets: Option<Vec<String>>,
    /// 已确认的服务原点。
    origin: String,
    /// 认证后的只读状态。
    workspace: Workspace,
    /// 本地尚未发布正式需求时为空。
    local: Option<String>,
}

/// 校验连接文件及规范原点。只接受用户明确选择的项目外普通小文件。
///
/// # Errors
/// 路径异常、格式错误、明文远端或夹带额外字段时拒绝。
fn read_link(path: &Path, root: &Path) -> Result<Link, String> {
    let invalid = "请选择项目外的有效 .spteam 连接文件。";
    if path.extension().is_none_or(|ext| ext != "spteam")
        || !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 2048)
        || path
            .canonicalize()
            .map_err(|_| invalid)?
            .starts_with(root.canonicalize().map_err(|_| invalid)?)
    {
        return Err(invalid.into());
    }
    let mut data = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(2049).read_to_end(&mut data))
        .map_err(|_| invalid)?;
    if data.len() > 2048 {
        return Err(invalid.into());
    }
    let link: Link = serde_json::from_slice(&data).map_err(|_| invalid)?;
    let url = reqwest::Url::parse(&link.origin).map_err(|_| invalid)?;
    if link.format != 1
        || !valid_hex(&link.space, 32)
        || !valid_hex(&link.token, 64)
        || !member_name(&link.member)
        || !allowed_origin(&link.origin, &url.origin().ascii_serialization())
    {
        return Err(invalid.into());
    }
    Ok(link)
}

/// 向固定原点做一次有界请求。不跟随重定向、不重试、不向窗口返回原始错误或响应体。
///
/// # Errors
/// 超时、失权、并发冲突或协议不一致均须重新核对，不能推断上次写入失败。
fn exchange(link: &Link, intent: Intent) -> Result<Workspace, String> {
    let offline = "连接中断或服务异常，提交状态未知。保留本机材料，请重新核对。";
    let invalid = "空间响应不匹配，请重新核对服务和身份。";
    // 升级插件也使用 ring，团队连接可能先于第一次检查更新。
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        // 连接须尽快建立，服务不可达时快速失败；已建立的连接留出传完大响应的时间。
        .connect_timeout(TEAM_CONNECT_TIMEOUT)
        .timeout(TEAM_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| offline)?;
    let response = client
        .post(format!("{}/v1/workspace", link.origin))
        .bearer_auth(&link.token)
        .json(&Request {
            space: link.space.clone(),
            intent,
        })
        .send()
        .map_err(|_| offline)?;
    match response.status().as_u16() {
        200 => {}
        403 => return Err("凭证已失效或无权限，请联系空间管理员。".into()),
        409 => return Err("空间或评论已有变化，或修订重复，请重新核对并手工合并。".into()),
        _ => return Err(offline.into()),
    }
    // 响应带着最近二十条评论和全部阻塞问题的原文，预算与服务端的评论上限配套。
    let mut bytes = Vec::new();
    response
        .take(TEAM_RESPONSE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| offline)?;
    if bytes.len() > TEAM_RESPONSE_LIMIT {
        return Err(invalid.into());
    }
    let workspace: Workspace = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
    if !workspace.matches(link) {
        return Err(invalid.into());
    }
    Ok(workspace)
}

/// 仅使用本机正式需求的原始字节，不读取草稿、源码和运行记录。
///
/// # Errors
/// 不可安全读取文件时禁止发送。
fn local(root: &Path) -> Result<Option<String>, String> {
    let text = material(root)?;
    Ok((!text.trim().is_empty()).then(|| specpilot_storage::manuscript::digest(&text)))
}

/// 读取固定需求文件，用于本机预览和决定前的最后一次核对。
///
/// # Errors
/// 读取失败时不以草稿或上次内容代替。
fn material(root: &Path) -> Result<String, String> {
    specpilot_workspace::requirement(root).map_err(|_| "无法读取正式需求，请检查文件。".into())
}

/// 人工确认前展示实际项目、目标及身份。无法确认时不发送请求。
fn approve(window: &WebviewWindow, root: &Path, link: &Link, action: &str) -> bool {
    window
        .dialog()
        .message(format!(
            "{action}\n项目 {}\n服务 {}\n空间 {}\n成员 {}",
            root.display(),
            link.origin,
            link.space,
            link.member
        ))
        .parent(window)
        .title("确认团队操作")
        .buttons(MessageDialogButtons::OkCancel)
        .blocking_show()
}

impl Session {
    /// 校验用户所见状态并按需重新授权。请求失败后先读再写。
    ///
    /// # Errors
    /// 断网、用户拒绝、目录或需求漂移、版本失效均阻止使用旧快照。
    fn sync(
        &mut self,
        root: &Path,
        action: Action,
        mut confirm: impl FnMut(&Link, &str) -> bool,
    ) -> Result<View, String> {
        self.assignment = None;
        let version = self.version.take();
        let previous = self.commit.take();
        let resubmit = match &action {
            Action::Resubmit { reviewer, .. } if member_name(reviewer) => Some(reviewer.clone()),
            Action::Resubmit { .. } => return Err("原评审人账号无效。".into()),
            _ => None,
        };
        let git =
            matches!(action, Action::PublishGit { .. }) || resubmit.is_some() && previous.is_some();
        let current = local(root)?;
        let intent = match action {
            Action::Refresh => Intent::Read,
            Action::Publish { expected, revision }
            | Action::PublishGit { expected, revision }
            | Action::Resubmit {
                expected, revision, ..
            } => {
                if version != Some(expected) || current.as_ref() != Some(&revision) {
                    return Err("项目或空间已变化，请重新核对。".into());
                }
                let repo = if git {
                    let repo = Repository::locate(root)?;
                    if !confirm(
                        &self.link,
                        &format!(
                            "允许使用 {} 在可信仓库读取 HEAD 及已提交的正式需求？不会拉取或推送。",
                            repo.program.display()
                        ),
                    ) {
                        return Err("已取消读取 Git。".into());
                    }
                    Some(repo)
                } else {
                    None
                };
                let commit = repo
                    .as_ref()
                    .map(|repo| repo.requirement_commit(None, &material(root)?))
                    .transpose()?;
                let label = commit.as_ref().map_or_else(
                    || "仅分享正式需求摘要".to_owned(),
                    |id| format!("分享 Git 提交号 {id} 和正式需求摘要"),
                );
                if !confirm(
                    &self.link,
                    &format!(
                        "{label}至版本 #{expected} 之后{}？\n{revision}",
                        resubmit
                            .as_ref()
                            .map(|r| format!("并重新指派给 {r}"))
                            .unwrap_or_default()
                    ),
                ) {
                    return Err("已取消分享。".into());
                }
                if local(root)? != current {
                    return Err("确认期间需求已变化，请重新核对。".into());
                }
                if let Some(repo) = repo {
                    if Some(repo.requirement_commit(None, &material(root)?)?) != commit
                        || local(root)? != current
                    {
                        return Err("确认期间 Git 提交或需求已变化，请重新核对。".into());
                    }
                }
                if let Some(reviewer) = resubmit {
                    Intent::Resubmit {
                        expected,
                        revision,
                        commit,
                        reviewer,
                        seen: self.seen,
                    }
                } else {
                    Intent::Publish {
                        expected,
                        revision,
                        commit,
                    }
                }
            }
            Action::Discuss {
                expected,
                revision,
                change,
            } => {
                if version != Some(expected) || current.as_ref() != Some(&revision) {
                    return Err("请重新核对需求与任务。".into());
                }
                let label = match &change {
                    Change::Resolve { parent, resolved } => {
                        format!("{}问题 #{parent}", if *resolved { "解决" } else { "重开" })
                    }
                    Change::Issue { note } | Change::Reply { note, .. } => {
                        let body = material(root)?;
                        if !note.valid()
                            || specpilot_storage::manuscript::digest(&body) != revision
                            || note.target.as_ref().is_some_and(|id| {
                                !specpilot_workspace::Documents::requirement_ids(&body).contains(id)
                            })
                        {
                            return Err("请重新检查评论目标、字节数和内容。".into());
                        }
                        let op = if let Change::Reply { parent, .. } = &change {
                            format!("回复 #{parent}")
                        } else {
                            "提出阻塞问题".into()
                        };
                        format!(
                            "{op} · {}\n明文开始\n{}\n明文结束",
                            note.target.as_deref().unwrap_or("整份需求"),
                            note.text
                        )
                    }
                };
                if !confirm(
                    &self.link,
                    &format!(
                        "确认提交至空间？全体成员可见。\n事件 #{expected} · {revision}\n{label}"
                    ),
                ) || local(root)? != current
                {
                    return Err("已取消或需求发生变化。".into());
                }
                Intent::Discuss {
                    expected,
                    revision,
                    change,
                    seen: self.seen,
                }
            }
            Action::Comment {
                expected,
                revision,
                note,
            } => {
                if version != Some(expected) || current.as_ref() != Some(&revision) || !note.valid()
                {
                    return Err("请核对需求，评论不能为空或含控制符，最多 256 KiB。".into());
                }
                let body = material(root)?;
                if specpilot_storage::manuscript::digest(&body) != revision
                    || note.target.as_ref().is_some_and(|id| {
                        !specpilot_workspace::Documents::requirement_ids(&body).contains(id)
                    })
                {
                    return Err("评论目标已变化，请重新核对。".into());
                }
                let target = note.target.as_deref().unwrap_or("整份需求");
                if !confirm(&self.link,&format!("向空间所有成员发送明文评论？需求事件 #{expected} · {target}\n摘要 {revision}\n评论开始\n{}\n评论结束",note.text)) {
                    return Err("已取消发送。".into());
                }
                if local(root)? != current {
                    return Err("确认期间需求已变化。".into());
                }
                Intent::Comment {
                    expected,
                    revision,
                    seen: self.seen,
                    note,
                }
            }
            Action::Review {
                expected,
                revision,
                decision,
            } => {
                if version != Some(expected) || current.as_ref() != Some(&revision) {
                    return Err("材料或任务已变化，请重新核对。".into());
                }
                let label = match &decision {
                    Decision::Assign { reviewer } if member_name(reviewer) => {
                        format!("指派给 {reviewer}")
                    }
                    Decision::Approve => "通过".into(),
                    Decision::Reject => "退回".into(),
                    _ => return Err("请填写有效的评审人账号。".into()),
                };
                let check = previous
                    .as_ref()
                    .map(|id| format!("\n授权本机 Git 核对提交 {id}，仅在可信仓库确认。"))
                    .unwrap_or_default();
                if !confirm(
                    &self.link,
                    &format!("需求 #{expected} · {label}？\n{revision}{check}"),
                ) {
                    return Err("已取消决定。".into());
                }
                if local(root)? != current {
                    return Err("确认期间需求已变化，请重新核对。".into());
                }
                if let Some(id) = previous {
                    Repository::locate(root)?.requirement_commit(Some(&id), &material(root)?)?;
                    if local(root)? != current {
                        return Err("核验期间需求已变化。".into());
                    }
                }
                Intent::Review {
                    seen: self.seen,
                    expected,
                    revision,
                    decision,
                }
            }
            _ => return Err("请重新连接。".into()),
        };
        let workspace = exchange(&self.link, intent)?;
        let body = if workspace.entries.first().is_some_and(|entry| {
            entry.may_comment(&workspace.member, workspace.role)
                && current.as_ref() == Some(&entry.revision)
        }) {
            let body = material(root)?;
            if current != Some(specpilot_storage::manuscript::digest(&body)) {
                return Err("本机材料有变化，请重新核对。".into());
            }
            Some(body)
        } else {
            None
        };
        let targets = body
            .as_deref()
            .map(specpilot_workspace::Documents::requirement_ids);
        let material = body.filter(|_| workspace.role == specpilot_core::team::Role::Reviewer);
        self.assignment = Assignment::from_workspace(&workspace);
        self.name.clone_from(&workspace.directory.name);
        self.seen = workspace.seen();
        self.version = Some(workspace.version());
        self.commit = workspace.entries.first().and_then(|e| e.commit.clone());
        Ok(View {
            targets,
            material,
            origin: self.link.origin.clone(),
            workspace,
            local: current,
        })
    }
}

/// 离线书签操作，收藏的来源固定为最近成功核对的身份。
#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub(crate) enum BookmarkAction {
    /// 只读本机书签。
    List,
    /// 新增或更新当前连接。
    Save,
    /// 删除本项目的一条书签。
    Remove {
        /// 唯一编号。
        id: i64,
    },
}

/// 使用同一项目锁维护书签，不读取连接文件，不发起网络请求。
///
/// # Errors
/// 选择失效、未成功连接或存储失败时提示重新核对。
#[tauri::command]
pub(crate) async fn team_bookmarks(
    window: WebviewWindow,
    selection: u32,
    action: BookmarkAction,
) -> Result<Vec<specpilot_storage::bookmarks::Bookmark>, String> {
    with_project(window.app_handle().clone(), selection, move |_, store| {
        match action {
            BookmarkAction::List => {}
            BookmarkAction::Save => {
                let state = window.state::<ProjectState>();
                let active = state.team.try_lock().map_err(|_| "团队操作尚未结束。")?;
                let session = active
                    .as_ref()
                    .filter(|s| s.version.is_some())
                    .ok_or("请先核对当前空间。")?;
                store
                    .remember_space(&session.link, &session.name)
                    .map_err(|_| "无法保存，请检查存储和 32 条书签上限。")?;
            }
            BookmarkAction::Remove { id } => store
                .forget_space(id)
                .map_err(|_| "删除失败，请刷新书签。")?,
        }
        store.bookmarks().map_err(|_| "无法读取本项目书签。".into())
    })
    .await
}

/// 操作在后台执行，沿用原生项目锁，保证凭证和目录不被其他选择替换。
///
/// # Errors
/// 选择过期、用户拒绝、空间冲突或网络异常时不自动重新提交。
#[tauri::command]
pub(crate) async fn team_sync(
    window: WebviewWindow,
    selection: u32,
    action: Action,
) -> Result<Option<View>, String> {
    with_project(
        window.app_handle().clone(),
        selection,
        move |root, store| {
            let state = window.state::<ProjectState>();
            let mut active = state.team.try_lock().map_err(|_| "团队操作尚未结束。")?;
            match action {
                Action::Leave => {
                    *active = None;
                    Ok(None)
                }
                Action::Connect | Action::Reconnect { .. } => {
                    if active.is_some() {
                        return Err("请先断开已有连接。".into());
                    }
                    let Some(file) = window
                        .dialog()
                        .file()
                        .set_parent(&window)
                        .add_filter("团队连接", &["spteam"])
                        .blocking_pick_file()
                    else {
                        return Ok(None);
                    };
                    let link = read_link(&file.into_path().map_err(|_| "请选择本机文件。")?, root)?;
                    if let Action::Reconnect { id } = action {
                        if !store
                            .bookmarks()
                            .map_err(|_| "无法读取书签。")?
                            .iter()
                            .any(|b| b.id == id && b.matches(&link))
                        {
                            return Err("文件与书签的服务、空间或成员不符，未发起连接。".into());
                        }
                    }
                    if !approve(
                        &window,
                        root,
                        &link,
                        "仅本次打开期间连接并读取团队空间？不上传文件。",
                    ) {
                        return Ok(None);
                    }
                    let mut session = Session {
                        link,
                        version: None,
                        seen: 0,
                        assignment: None,
                        commit: None,
                        name: String::new(),
                    };
                    let view = session.sync(root, Action::Refresh, |_, _| false)?;
                    *active = Some(session);
                    Ok(Some(view))
                }
                other => active
                    .as_mut()
                    .ok_or("请先连接团队空间。")?
                    .sync(root, other, |link, text| approve(&window, root, link, text))
                    .map(Some),
            }
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use specpilot_server::Service;

    /// 同一监听端口上同名成员按空间隔离，重复挂载拒绝启动、跨库凭证被拒。
    #[test]
    fn multiple_spaces_on_one_port() {
        use specpilot_core::team::Role;
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        // 由系统分配独立回环端口，测试后随运行时释放。
        let bind = || {
            runtime
                .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
                .unwrap()
        };
        let socket = bind();
        let origin = format!("http://{}", socket.local_addr().unwrap());
        let mut projects = Vec::new();
        let mut links = Vec::new();
        for (name, role) in [("alpha", Role::Publisher), ("beta", Role::Reviewer)] {
            let service = Service::init(&base.join(name)).unwrap();
            service.rename(name).unwrap();
            let file = base.join(format!("{name}.spteam"));
            service.grant("alice", &origin, &file, role).unwrap();
            let link: Link = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
            projects.push(service);
            links.push(link);
        }
        assert!(runtime
            .block_on(specpilot_server::serve_projects(
                bind(),
                vec![projects[0].clone(); 2]
            ))
            .is_err());
        let server = runtime.spawn(specpilot_server::serve_projects(socket, projects));
        let a = exchange(&links[0], Intent::Read).unwrap();
        assert_eq!(a.directory.name, "alpha");
        assert_eq!(a.role, Role::Publisher);
        assert_eq!(
            exchange(&links[1], Intent::Read).unwrap().role,
            Role::Reviewer
        );
        links[0].space = links[1].space.clone();
        assert!(exchange(&links[0], Intent::Read).is_err());
        server.abort();
    }

    /// 本机真实 HTTP 贯通两份独立工作树。断线、冲突、用户取消、复读漂移和撤权均不得发布。
    #[test]
    fn two_clients_offline_and_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let service = Service::init(&base.join("team.db")).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let socket = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let origin = format!("http://{}", socket.local_addr().unwrap());
        let running = runtime.spawn(specpilot_server::serve(socket, service.clone()));
        let mut clients = Vec::new();
        for member in ["alice", "bob"] {
            let root = base.join(member);
            std::fs::create_dir_all(root.join("docs")).unwrap();
            std::fs::write(root.join("docs/01-srs.md"), member).unwrap();
            let file = base.join(format!("{member}.spteam"));
            service.issue(member, &origin, &file).unwrap();
            assert!(read_link(&file, base).is_err());
            let link = read_link(&file, &root).unwrap();
            let mut session = Session {
                link,
                version: None,
                seen: 0,
                assignment: None,
                commit: None,
                name: String::new(),
            };
            let view = session.sync(&root, Action::Refresh, |_, _| false).unwrap();
            assert_eq!(view.workspace.version(), 0);
            assert!(!serde_json::to_string(&view)
                .unwrap()
                .contains(&session.link.token));
            clients.push((root, session, view.local.unwrap()));
        }
        let (root, alice, a) = &mut clients[0];
        let publish = |expected, revision: &str| Action::Publish {
            expected,
            revision: revision.into(),
        };
        assert!(alice.sync(root, publish(0, a), |_, _| false).is_err());
        alice.sync(root, Action::Refresh, |_, _| false).unwrap();
        let path = root.join("docs/01-srs.md");
        assert!(alice
            .sync(root, publish(0, a), |_, _| {
                std::fs::write(&path, "updated").unwrap();
                true
            })
            .is_err());
        let updated = alice
            .sync(root, Action::Refresh, |_, _| false)
            .unwrap()
            .local
            .unwrap();
        assert_eq!(
            alice
                .sync(root, publish(0, &updated), |_, _| true)
                .unwrap()
                .workspace
                .version(),
            1
        );
        let (root, bob, b) = &mut clients[1];
        assert!(bob
            .sync(root, publish(0, b), |_, _| true)
            .err()
            .unwrap()
            .contains("合并"));
        assert!(bob.sync(root, publish(1, b), |_, _| true).is_err());
        let latest = bob.sync(root, Action::Refresh, |_, _| false).unwrap();
        assert_eq!(latest.workspace.entries[0].revision, updated);
        service.revoke("bob").unwrap();
        assert!(bob
            .sync(root, publish(1, b), |_, _| true)
            .err()
            .unwrap()
            .contains("无权限"));
        assert_eq!(
            std::fs::read_to_string(root.join("docs/01-srs.md")).unwrap(),
            "bob"
        );
        // 真实服务拒绝超限请求，不将正文或认证信息放入错误响应。
        let response = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("{origin}/v1/workspace"))
            .bearer_auth(&bob.link.token)
            .body("z".repeat(2050))
            .send()
            .unwrap();
        assert_eq!(response.status().as_u16(), 400);
        assert!(response.bytes().unwrap().is_empty());
        running.abort();
        let _ = runtime.block_on(running);
        let (root, alice, _) = &mut clients[0];
        assert!(alice.sync(root, Action::Refresh, |_, _| false).is_err());
        assert!(alice.version.is_none());
        assert_eq!(alice.pending(root), TeamQueue::Stale);
        // 离线保存的草稿重连后仍是草稿，重新读取不会分享或覆盖它。
        let mut store =
            specpilot_storage::project::ProjectStore::open(&base.join("state"), root).unwrap();
        let saved = store
            .edit(
                root,
                specpilot_storage::manuscript::Edit {
                    base: updated.clone(),
                    generation: 0,
                    text: "本机草稿".into(),
                    publish: false,
                },
            )
            .unwrap();
        let addr = origin.strip_prefix("http://").unwrap();
        let socket = runtime
            .block_on(tokio::net::TcpListener::bind(addr))
            .unwrap();
        let restarted = runtime.spawn(specpilot_server::serve(socket, service));
        let after = alice.sync(root, Action::Refresh, |_, _| false).unwrap();
        assert_eq!(after.workspace.version(), 1);
        assert_eq!(after.local, Some(updated));
        assert_eq!(saved.draft.as_deref(), Some("本机草稿"));
        assert_eq!(store.manuscript(root).unwrap().draft, saved.draft);
        restarted.abort();
    }

    /// 真实回环向两个角色返回不同的本机视图，未匹配的需求和确认期间的编辑不能获得审批。
    #[test]
    fn two_member_review() {
        exercise_review(false);
    }

    /// 同一需求跨仓库评审须拥有指定提交。确认期间产生的新提交不能带着旧授权发布。
    #[test]
    fn two_member_git_review() {
        exercise_review(true);
    }

    /// 仅在临时测试目录初始化仓库或从相邻测试仓库获取对象，使用固定的虚构身份。
    fn git(root: &Path, args: &[&str]) {
        assert!(std::process::Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=SpecPilot",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgSign=false"
            ])
            .args(args)
            .status()
            .unwrap()
            .success());
    }

    /// 重用双人回环交互，对比两种分享方式的授权和材料核验。
    fn exercise_review(linked: bool) {
        use specpilot_core::team::{Kind, Role};
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let service = Service::init(&base.join("review.db")).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let socket = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let origin = format!("http://{}", socket.local_addr().unwrap());
        let running = runtime.spawn(specpilot_server::serve(socket, service.clone()));
        let setup = |member: &str, role: Role| {
            let root = base.join(member);
            std::fs::create_dir_all(root.join("docs")).unwrap();
            let file = base.join(format!("{member}.spteam"));
            service.grant(member, &origin, &file, role).unwrap();
            let link = read_link(&file, &root).unwrap();
            (
                root,
                Session {
                    link,
                    version: None,
                    seen: 0,
                    assignment: None,
                    commit: None,
                    name: String::new(),
                },
            )
        };
        let (first, mut author) = setup("alice", Role::Publisher);
        let (second, mut reviewer) = setup("bob", Role::Reviewer);
        let text = "仅在本机显示的正式需求\n| FR-1 | 登录 |\n| NFR-2 | 耗时 |\n| FR-2 | 重复 |\n| FR-2 | 重复 |\n~~~\n| FR-3 | 示例 |\n~~~";
        std::fs::write(first.join("docs/01-srs.md"), text).unwrap();
        let revision = author
            .sync(&first, Action::Refresh, |_, _| false)
            .unwrap()
            .local
            .unwrap();
        if linked {
            git(&first, &["init"]);
            git(&first, &["add", "docs/01-srs.md"]);
            git(&first, &["commit", "-m", "first"]);
            let publish = || Action::PublishGit {
                expected: 0,
                revision: revision.clone(),
            };
            // 模拟用户阅读第二次确认窗口期间，其他程序改变了 HEAD。
            assert!(author
                .sync(&first, publish(), |_, label| {
                    if label.contains("分享 Git") {
                        git(&first, &["commit", "--allow-empty", "-m", "next"]);
                    }
                    true
                })
                .is_err());
            assert_eq!(
                author
                    .sync(&first, Action::Refresh, |_, _| false)
                    .unwrap()
                    .workspace
                    .version(),
                0
            );
            author.sync(&first, publish(), |_, _| true).unwrap();
        } else {
            author
                .sync(
                    &first,
                    Action::Publish {
                        expected: 0,
                        revision: revision.clone(),
                    },
                    |_, _| true,
                )
                .unwrap();
        }
        assert_eq!(
            author.pending(&first),
            TeamQueue::Checked {
                version: 1,
                task: Some(Task::Assign)
            }
        );
        let review = |expected, decision| Action::Review {
            expected,
            revision: revision.clone(),
            decision,
        };
        let sent = author
            .sync(
                &first,
                review(
                    1,
                    Decision::Assign {
                        reviewer: "bob".into(),
                    },
                ),
                |_, label| label.contains("bob"),
            )
            .unwrap();
        assert!(sent.material.is_none());
        assert_eq!(sent.workspace.entries[0].commit.is_some(), linked);
        assert!(reviewer
            .sync(&second, Action::Refresh, |_, _| false)
            .unwrap()
            .material
            .is_none());
        assert!(reviewer
            .sync(&second, review(2, Decision::Approve), |_, _| true)
            .is_err());
        let path = second.join("docs/01-srs.md");
        std::fs::write(&path, text).unwrap();
        if linked {
            git(&second, &["init"]);
            reviewer
                .sync(&second, Action::Refresh, |_, _| false)
                .unwrap();
            assert!(reviewer
                .sync(&second, review(2, Decision::Approve), |_, _| true)
                .is_err());
            git(&second, &["fetch", "../alice", "HEAD"]);
        }
        let pending = reviewer
            .sync(&second, Action::Refresh, |_, _| false)
            .unwrap();
        assert_eq!(pending.material.as_deref(), Some(text));
        assert_eq!(
            reviewer.pending(&second),
            TeamQueue::Checked {
                version: 2,
                task: Some(Task::Review)
            }
        );
        std::fs::write(&path, "本地外部改动").unwrap();
        assert_eq!(
            reviewer.pending(&second),
            TeamQueue::Checked {
                version: 2,
                task: Some(Task::Material)
            }
        );
        std::fs::write(&path, text).unwrap();
        assert_eq!(pending.targets.unwrap(), ["FR-1", "NFR-2"]);
        let comment = |id: &str| Action::Comment {
            expected: 2,
            revision: revision.clone(),
            note: Note {
                target: Some(id.into()),
                text: "请补充边界".into(),
            },
        };
        assert!(reviewer
            .sync(&second, comment("FR-2"), |_, _| true)
            .is_err());
        reviewer
            .sync(&second, Action::Refresh, |_, _| false)
            .unwrap();
        let posted = reviewer
            .sync(&second, comment("FR-1"), |_, label| {
                label.contains("请补充边界")
            })
            .unwrap();
        assert_eq!(posted.workspace.version(), 2);
        assert_eq!(posted.workspace.comments[0].member, "bob");
        assert!(author.sync(&first, comment("NFR-2"), |_, _| true).is_err());
        author.sync(&first, Action::Refresh, |_, _| false).unwrap();
        assert_eq!(
            author.pending(&first),
            TeamQueue::Checked {
                version: 2,
                task: Some(Task::Discuss)
            }
        );
        author.sync(&first, comment("NFR-2"), |_, _| true).unwrap();
        // 发布人的回复抢先到达，不能以未读过回复的状态签收。
        assert!(reviewer
            .sync(&second, review(2, Decision::Approve), |_, _| true)
            .is_err());
        reviewer
            .sync(&second, Action::Refresh, |_, _| false)
            .unwrap();
        assert!(!serde_json::to_string(&pending.workspace)
            .unwrap()
            .contains(text));
        assert!(reviewer
            .sync(&second, review(2, Decision::Approve), |_, _| {
                std::fs::write(&path, "已修改").unwrap();
                true
            })
            .is_err());
        std::fs::write(&path, text).unwrap();
        reviewer
            .sync(&second, Action::Refresh, |_, _| false)
            .unwrap();
        reviewer
            .sync(&second, review(2, Decision::Approve), |_, label| {
                label.contains("通过")
            })
            .unwrap();
        let result = author.sync(&first, Action::Refresh, |_, _| false).unwrap();
        assert_eq!(result.workspace.entries[0].kind, Kind::Approved);
        assert_eq!(
            author.pending(&first),
            TeamQueue::Checked {
                version: 3,
                task: None
            }
        );
        assert_eq!(result.workspace.entries[0].member, "bob");
        running.abort();
    }

    /// 拒绝额外路径、用户信息、明文远端和伪造的非规范回环原点。
    #[test]
    fn connection_file_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client.spteam");
        let root = dir.path().join("other");
        std::fs::create_dir(&root).unwrap();
        for origin in [
            "http://example.org",
            "https://user@example.org",
            "https://example.org/p",
            "http://127.0.0.1.example.org",
            "https://example.org?token=1",
            "https://example.org",
        ] {
            let data = Link {
                format: 1,
                origin: origin.into(),
                space: "a".repeat(32),
                member: "a".into(),
                token: "b".repeat(64),
            };
            std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
            assert_eq!(
                read_link(&path, &root).is_ok(),
                origin == "https://example.org"
            );
        }
    }
}
