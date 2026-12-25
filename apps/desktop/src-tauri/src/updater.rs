//! 桌面应用更新。检查和安装共享一个互斥槽，页面只能确认刚刚检查到的版本。
//!
//! 地址、签名和安装位置均留在 Rust。开发构建可以查看版本信息，不能执行替换。
//! 安装前由界面等待设置保存，下载和安装时分别由 Tauri 校验签名与版本。

use semver::Version;
use serde::Serialize;
use std::time::Duration;
use tauri::{ipc::Channel, AppHandle, State};
use tauri_plugin_updater::{Error, RemoteRelease, Update, UpdaterExt};
use tokio::sync::Mutex;

/// 仅允许两个本项目的 Release 根路径。清单不能指向第三方仓库或本地文件。
const RELEASE_ROOTS: [&str; 2] = [
    "https://gitee.com/chiangyangNPU/spec-pilot/releases/download",
    "https://github.com/ChiangyangNPU/spec-pilot/releases/download",
];

/// 每次开始新检查时失效旧候选，安装时消费候选。持锁任务退出即自动解锁。
#[derive(Default)]
pub(crate) struct UpdateState {
    /// 包含插件解析的签名、下载地址及安装上下文，不序列化给页面。
    pending: Mutex<Option<Update>>,
}

/// 随桌面程序固定的来源信息。字段缺失时保留空值，避免将未知状态推断为干净构建。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BuildInfo {
    /// SpecPilot 构建源码的完整 Git 提交号，源码包可能没有仓库记录。
    commit: Option<&'static str>,
    /// 构建输入是否有未提交的修改，无法核对时为空。
    modified: Option<bool>,
    /// 编译期采集的 Unix 秒数，与应用启动时间和提交时间相互独立。
    built_at: Option<u64>,
    /// Cargo 构建配置，与是否签名或发布到更新源无关。
    profile: &'static str,
}

impl BuildInfo {
    /// 读取构建脚本写入的常量。解析失败只影响对应字段，不访问用户项目或网络。
    fn current() -> Self {
        Self {
            commit: option_env!("SPECPILOT_COMMIT"),
            modified: option_env!("SPECPILOT_MODIFIED").and_then(|value| value.parse().ok()),
            built_at: option_env!("SPECPILOT_BUILT_AT").and_then(|value| value.parse().ok()),
            profile: env!("SPECPILOT_PROFILE"),
        }
    }
}

/// 设置页首次打开时显示的本机信息，不触发网络请求。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateInfo {
    /// 来自编译时应用元数据的完整版本。
    version: String,
    /// 仅供用户核对程序来源，不参与更新版本比较。
    build: BuildInfo,
    /// 当前环境仅可查看新版时说明原因，可安装时为空。
    restriction: Option<&'static str>,
    /// 是否为已经配置发布附件的平台架构。
    supported: bool,
}

/// 页面显示的候选摘要。只将远端说明作为文本展示。
#[derive(Serialize)]
pub(crate) struct Candidate {
    /// 安装确认需要原样带回的稳定版本。
    version: String,
    /// 限长后的版本说明。
    notes: String,
}

/// 只支持发布脚本能为之生成清单的两个平台。
fn supported() -> bool {
    cfg!(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64")
    ))
}

/// 计算本次进程的安装限制。安装命令也要复核，避免将开发目录当作应用包替换。
fn restriction() -> Option<&'static str> {
    if !supported() {
        return Some("当前系统或架构尚未提供在线更新。");
    }
    if cfg!(debug_assertions) {
        return Some("开发模式只检查版本，请从已安装的应用中升级。");
    }
    #[cfg(target_os = "macos")]
    {
        let Ok(path) = std::env::current_exe() else {
            return Some("无法确定应用的安装位置。");
        };
        if !path.ends_with("SpecPilot.app/Contents/MacOS/specpilot-desktop")
            || path.starts_with("/Volumes")
            || path
                .components()
                .any(|part| part.as_os_str() == "AppTranslocation")
        {
            return Some("请先把 SpecPilot.app 拖入“应用程序”，再从那里打开并更新。");
        }
    }
    None
}

/// 返回真实版本和本机更新能力。即使离线，用户也能查看已安装版本。
#[tauri::command]
pub(crate) fn update_info(app: AppHandle) -> UpdateInfo {
    UpdateInfo {
        version: app.package_info().version.to_string(),
        build: BuildInfo::current(),
        restriction: restriction(),
        supported: supported(),
    }
}

/// 只接受版本号严格升高的稳定发布。排除预发布和带构建元数据的候选。
fn newer(current: &Version, remote: &Version) -> bool {
    remote.pre.is_empty() && remote.build.is_empty() && remote.cmp_precedence(current).is_gt()
}

/// 将纯版本比较函数适配为 Tauri 插件的版本选择器。
fn select_release(current: Version, release: RemoteRelease) -> bool {
    newer(&current, &release.version)
}

/// 按清单版本与平台校验附件全路径，不接受额外的用户信息、端口或查询参数。
fn valid_asset(url: &str, version: &str, platform: &str) -> bool {
    let file = match platform {
        "darwin" => "SpecPilot.app.tar.gz".to_string(),
        "windows" => format!("SpecPilot_{version}_x64-setup.exe"),
        _ => return false,
    };
    RELEASE_ROOTS
        .iter()
        .any(|root| url == format!("{root}/v{version}/{file}"))
}

/// 接受可展示的候选。这里只检查元数据，文件内容和版本要等下载完成后由插件验签。
///
/// # Errors
///
/// 缺少签名或附件与本仓库、平台、版本不符时拒绝该源，不缓存候选。
fn validate_candidate(update: &Update) -> Result<(), &'static str> {
    if update.signature.trim().is_empty()
        || !valid_asset(
            update.download_url.as_str(),
            &update.version,
            &update.target,
        )
    {
        return Err("更新包来源或签名信息不符合要求。");
    }
    Ok(())
}

/// 把插件初始化异常转换为操作提示。保留对含符号链接的启动路径的保护，不回显本机路径。
fn initialization_error(error: Error) -> &'static str {
    match error {
        Error::Io(_) | Error::FailedToDetermineExtractPath => {
            "无法确认应用路径，请直接从应用所在目录打开 SpecPilot 后重试。"
        }
        _ => "更新服务初始化失败，请重新打开应用后重试。",
    }
}

/// 单独检查一个受信清单源，使返回 HTML、错误附件或不支持本平台的源也可回退。
///
/// # Errors
///
/// 请求超时、清单无法解析、平台缺失或附件未通过约束时返回提示，调用方尝试下一源。
async fn check_source(app: &AppHandle, endpoint: &str) -> Result<Option<Update>, &'static str> {
    let url = endpoint.parse().map_err(|_| "更新源配置无效。")?;
    let updater = app
        .updater_builder()
        .endpoints(vec![url])
        .and_then(|builder| {
            builder
                .timeout(Duration::from_secs(10))
                .version_comparator(select_release)
                .build()
        })
        .map_err(initialization_error)?;
    let result = updater.check().await.map_err(|err| match err {
        Error::TargetNotFound(_) | Error::TargetsNotFound(_) => "新版暂未提供当前平台的安装包。",
        Error::ReleaseNotFound => "暂未取得更新清单，可能尚未发布或服务不可用。",
        _ => "无法读取更新清单，请检查网络或稍后重试。",
    })?;
    if let Some(update) = &result {
        validate_candidate(update)?;
    }
    Ok(result)
}

/// 依次查询配置中的 Gitee 与 GitHub，缓存首个有效响应的候选包。
///
/// # Errors
///
/// 有任务进行中、平台不支持或所有来源失败时返回明确提示，绝不将失败视为已是最新。
#[tauri::command]
pub(crate) async fn check_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
) -> Result<Option<Candidate>, String> {
    if !supported() {
        crate::log_warn!("update check rejected: updates unsupported on this platform");
        return Err("当前系统尚未提供在线更新。".into());
    }
    let mut pending = state
        .pending
        .try_lock()
        .map_err(|error| {
            crate::log_warn!("update check rejected: another update task is running ({error})");
            "另一项更新任务正在进行。"
        })?;
    *pending = None;
    let endpoints = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|config| config["endpoints"].as_array())
        .ok_or_else(|| {
            crate::log_error!("update check aborted: updater endpoints missing in tauri config");
            "没有配置更新源。".to_string()
        })?;
    crate::log_info!("update check started: source_count={}", endpoints.len());
    let mut error = "没有可用的更新源。";
    for (index, endpoint) in endpoints
        .iter()
        .filter_map(serde_json::Value::as_str)
        .enumerate()
    {
        match check_source(&app, endpoint).await {
            Ok(None) => {
                crate::log_info!("update check finished: already up to date, source_index={index}");
                return Ok(None);
            }
            Ok(Some(update)) => {
                let info = Candidate {
                    version: update.version.clone(),
                    notes: update
                        .body
                        .as_deref()
                        .unwrap_or_default()
                        .chars()
                        .take(4000)
                        .collect(),
                };
                crate::log_info!(
                    "update available: version={}, source_index={index}",
                    update.version
                );
                *pending = Some(update);
                return Ok(Some(info));
            }
            Err(reason) => {
                crate::log_warn!("update source failed: source_index={index}, error={reason}");
                error = reason;
            }
        }
    }
    crate::log_warn!("update check failed: all sources exhausted, last_error={error}");
    Err(error.into())
}

/// 把插件错误映射为安全的用户提示，避免向界面泄漏路径、请求或签名内容。
fn installation_error(error: Error) -> String {
    match error {
        Error::SignedVersionMismatch { .. }
        | Error::MissingSignedVersion
        | Error::Minisign(_)
        | Error::Base64(_)
        | Error::SignatureUtf8(_) => "更新包签名或版本校验失败，已停止安装。请重新检查更新。",
        Error::Reqwest(_) | Error::Network(_) => "更新包下载失败，请检查网络后重试。",
        _ => "无法安装更新，请检查安装目录权限和磁盘空间，或手动安装。",
    }
    .into()
}

/// 消费用户已确认的候选，通过专属通道报告百分比，验签成功才交给系统安装。
///
/// `version` 必须匹配缓存。Windows 安装器接管进程，macOS 在成功替换应用后重启。
/// 下载结束回调发生在验签之前，因此 100 只表示下载完成。
///
/// # Errors
///
/// 非安装环境、版本失效、并发请求、网络错误或校验失败均停止本次操作。
#[tauri::command]
pub(crate) async fn install_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
    version: String,
    on_progress: Channel<u8>,
) -> Result<(), String> {
    crate::log_info!("update install requested: version={version}");
    if let Some(reason) = restriction() {
        crate::log_warn!("update install rejected: {reason}");
        return Err(reason.into());
    }
    let mut pending = state
        .pending
        .try_lock()
        .map_err(|error| {
            crate::log_warn!("update install rejected: another update task is running ({error})");
            "另一项更新任务正在进行。"
        })?;
    let mut update = pending
        .take()
        .filter(|item| item.version == version)
        .ok_or_else(|| {
            crate::log_warn!(
                "update install rejected: cached candidate missing or version mismatch, requested={version}"
            );
            "待安装版本已变更，请重新检查更新。".to_string()
        })?;
    update.timeout = Some(Duration::from_secs(180));
    let mut received = 0_u64;
    let mut last = 0;
    // 只在整百分比变化时通知，未知总大小时由界面保持不定进度状态。
    let progress = |length: usize, total: Option<u64>| {
        received = received.saturating_add(length as u64);
        if let Some(total) = total.filter(|size| *size > 0) {
            let percent = (received.saturating_mul(100) / total).min(99) as u8;
            if percent > last {
                last = percent;
                let _ = on_progress.send(percent);
            }
        }
    };
    let bytes = update
        .download(progress, || {
            let _ = on_progress.send(100);
        })
        .await
        .map_err(|error| {
            let message = installation_error(error);
            crate::log_error!("update download failed: version={version}, error={message}");
            message
        })?;
    crate::log_info!(
        "update package downloaded and verified: version={}, bytes={}",
        version,
        bytes.len()
    );
    // 文件替换和系统安装器可能阻塞，避免占用异步运行时线程。
    tauri::async_runtime::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|join_error| {
            crate::log_error!("update install task aborted: version={version}, error={join_error}");
            "安装任务异常退出，请检查应用版本。".to_string()
        })?
        .map_err(|error| {
            let message = installation_error(error);
            crate::log_error!("update install failed: version={version}, error={message}");
            message
        })?;
    crate::log_info!("update installed, restarting application: version={version}");
    app.restart()
}

#[cfg(test)]
mod tests {
    //! 本地策略测试不访问更新服务器，也不运行安装程序。
    use super::*;

    /// 检查桌面 IPC 字段、秒级时间与可空提交的约定，避免与更新清单版本混用。
    #[test]
    fn build_information_is_local_and_stable() {
        let info = UpdateInfo {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            build: BuildInfo::current(),
            restriction: None,
            supported: false,
        };
        let json = serde_json::to_value(info).unwrap();
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
        let build = &json["build"];
        assert_eq!(build, &serde_json::to_value(BuildInfo::current()).unwrap());
        assert!(matches!(
            build["profile"].as_str(),
            Some("debug" | "release")
        ));
        assert!(build["builtAt"].as_u64().is_some_and(|seconds| seconds > 0));
        if let Some(commit) = build["commit"].as_str() {
            assert!(matches!(commit.len(), 40 | 64));
            assert!(commit.bytes().all(|byte| byte.is_ascii_hexdigit()));
        } else {
            assert!(build["modified"].is_null());
        }
    }

    /// 只向用户提供更新的稳定版，比较次版本时按数值顺序处理。
    #[test]
    fn stable_upgrades_only() {
        let installed = Version::new(0, 9, 1);
        for version in ["0.9.0", "0.9.1", "0.9.1+build", "1.0.0-rc.1", "1.0.0+dev"] {
            assert!(!newer(&installed, &Version::parse(version).unwrap()));
        }
        assert!(newer(&installed, &Version::new(0, 10, 0)));
    }

    /// 双源都须匹配当前仓库、版本和平台，拒绝跨平台附件、旧标签与重定向参数。
    #[test]
    fn release_locations_are_exact() {
        for root in RELEASE_ROOTS {
            let mac = format!("{root}/v1.2.3/SpecPilot.app.tar.gz");
            let win = format!("{root}/v1.2.3/SpecPilot_1.2.3_x64-setup.exe");
            assert!(valid_asset(&mac, "1.2.3", "darwin"));
            assert!(valid_asset(&win, "1.2.3", "windows"));
            assert!(!valid_asset(&win, "1.2.3", "darwin"));
            assert!(!valid_asset(&mac, "1.2.4", "darwin"));
            assert!(!valid_asset(&format!("{mac}?url=other"), "1.2.3", "darwin"));
            assert!(!valid_asset(
                &mac.replace("spec-pilot", "other"),
                "1.2.3",
                "darwin"
            ));
        }
    }

    /// 用插件离线解析两种清单。错误平台、空签名或跨仓库附件均不得成为可安装候选。
    #[test]
    fn manifests_require_matching_assets_and_signatures() {
        let mut context = tauri::generate_context!();
        context.package_info_mut().version = Version::new(0, 1, 0);
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        let updater = app
            .updater_builder()
            .target("darwin")
            .version_comparator(select_release)
            .build()
            .unwrap();
        let asset = serde_json::json!({
            "url": format!("{}/v0.2.0/SpecPilot.app.tar.gz", RELEASE_ROOTS[0]),
            "signature": "test-only"
        });
        let mut manifest = serde_json::json!({"version": "0.2.0", "platforms": {"windows": asset}});
        assert!(matches!(
            updater.restore_update(manifest.clone()),
            Err(Error::TargetNotFound(_))
        ));
        manifest["platforms"]["darwin"] = asset;
        let mut update = updater.restore_update(manifest).unwrap().unwrap();
        assert!(validate_candidate(&update).is_ok());
        update.signature = "   ".into();
        assert!(validate_candidate(&update).is_err());
        update.signature = "test-only".into();
        update.download_url = "https://example.org/v0.2.0/SpecPilot.app.tar.gz"
            .parse()
            .unwrap();
        assert!(validate_candidate(&update).is_err());
    }
}
