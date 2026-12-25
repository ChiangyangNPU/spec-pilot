//! 用户主动发起的本机预检。只定位固定工具和验证本应用目录，绝不启动候选程序。
//! 找到的路径属于本次显示结果，不能拿来作为后续执行授权。

use serde::Serialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
};
use tauri::{AppHandle, Manager};

/// 窗口内的检查结果。每项独立判定，某个入口不可用不影响其他项目。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EnvironmentReport {
    /// Git 命令入口的展示路径，未找到时为空。
    git: Option<String>,
    /// Codex 命令入口。该值不代表已经认证或授权。
    codex: Option<String>,
    /// Docker 客户端入口，不能据此声明已建立沙箱。
    docker: Option<String>,
    /// 本次能否在配置目录创建并移除临时文件。
    storage_writable: bool,
}

/// 按本进程的搜索顺序收集目录。Finder 启动时可能没有终端设置的 Homebrew 路径。
fn search_directories() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs = env::split_paths(&path);
    #[cfg(target_os = "macos")]
    let dirs = dirs.chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    dirs.collect()
}

/// 只接受普通文件。在 Unix 上至少有一个执行位，实际执行权限仍需运行前复查。
fn is_entry(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    metadata.is_file()
}

/// 查找首个匹配入口，保留用户熟悉的软链接名。跳过可能解析到项目的相对路径。
/// `name` 由 Rust 固定，页面不能指定文件名或搜索目录。
fn locate(dirs: &[PathBuf], name: &str) -> Option<String> {
    #[cfg(windows)]
    let names = [
        format!("{name}.exe"),
        format!("{name}.cmd"),
        format!("{name}.bat"),
    ];
    #[cfg(not(windows))]
    let names = [name];
    for dir in dirs.iter().filter(|dir| dir.is_absolute()) {
        for file in &names {
            let path = dir.join(file);
            if is_entry(&path) {
                return Some(path.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// 用唯一临时文件实测目录写入。关闭即删除，只操作本次创建的临时文件。
///
/// # Errors
///
/// 目录不可用、创建或删除失败时返回系统错误，命令层仅展示失败状态。
fn probe_storage(directory: &Path) -> std::io::Result<()> {
    fs::create_dir_all(directory)?;
    tempfile::NamedTempFile::new_in(directory)?.close()
}

/// 从应用句柄确定唯一允许写入的目录，将文件系统访问移出窗口线程。
///
/// # Errors
///
/// 后台任务异常时返回重试提示。无法定位用户配置目录时仍返回工具检查结果。
#[tauri::command]
pub(crate) async fn inspect_environment(app: AppHandle) -> Result<EnvironmentReport, String> {
    let directory = app.path().app_config_dir().ok();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let dirs = search_directories();
        let report = EnvironmentReport {
            git: locate(&dirs, "git"),
            codex: locate(&dirs, "codex"),
            docker: locate(&dirs, "docker"),
            storage_writable: directory.is_some_and(|path| probe_storage(&path).is_ok()),
        };
        crate::log_info!(
            "environment inspected: git_found={}, codex_found={}, docker_found={}, storage_writable={}",
            report.git.is_some(),
            report.codex.is_some(),
            report.docker.is_some(),
            report.storage_writable
        );
        report
    })
    .await
    .map_err(|join_error| {
        crate::log_error!("environment inspect background task aborted: {join_error}");
        "环境检查未完成，请重试。".to_string()
    })?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    //! 使用临时目录，不依赖 CI 机器安装了哪些工具。
    use super::*;

    /// 搜索顺序由传入目录决定，目录、缺失文件与无执行位的普通文件不能充当程序。
    #[test]
    fn finds_first_eligible_entry_without_running_it() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("one");
        let second = dir.path().join("two");
        let name = if cfg!(windows) { "codex.cmd" } else { "codex" };
        fs::create_dir_all(first.join(name)).unwrap();
        fs::create_dir(&second).unwrap();
        let dirs = [PathBuf::from("."), first.clone(), second.clone()];
        assert!(locate(&dirs, "codex").is_none());
        let file = second.join(name);
        fs::write(&file, b"test fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(locate(&dirs, "codex").is_none());
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(locate(&dirs, "codex").unwrap(), file.to_string_lossy());
        fs::remove_dir(first.join(name)).unwrap();
        fs::copy(&file, first.join(name)).unwrap();
        assert_eq!(
            locate(&dirs, "codex").unwrap(),
            first.join(name).to_string_lossy()
        );
    }

    /// 首次检查能创建配置目录，已有配置原样保留，路径冲突不覆盖用户文件。
    #[test]
    fn storage_check_leaves_no_probe_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("config");
        probe_storage(&dir).unwrap();
        let original = dir.join("settings.json");
        fs::write(&original, b"original").unwrap();
        probe_storage(&dir).unwrap();
        assert!(probe_storage(&original).is_err());
        assert_eq!(fs::read(&original).unwrap(), b"original");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}
