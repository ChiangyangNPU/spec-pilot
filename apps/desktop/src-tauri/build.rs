//! 桌面构建入口。只在编译时读取 SpecPilot 自身的版本来源，应用运行时无需 Git。

use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// 相对仓库根目录的构建输入。改动检测与 Cargo 监听共用列表，避免监视生成目录。
const INPUTS: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "crates",
    "apps/desktop/ui",
    "apps/desktop/scripts",
    "apps/desktop/src-tauri/Cargo.toml",
    "apps/desktop/src-tauri/build.rs",
    "apps/desktop/src-tauri/icons",
    "apps/desktop/src-tauri/src",
    "apps/desktop/src-tauri/tauri.conf.json",
    "apps/desktop/src-tauri/tauri.local-mac.json",
];

/// 在源码根目录执行只读 Git 查询。命令缺失、失败或输出无法解码时返回空值。
/// 禁用可选的索引刷新，避免构建脚本改写自己的监听目标。
fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(root)
        .arg("--no-optional-locks")
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

/// 监听普通仓库和关联工作树的引用，写入经过校验的提交号和可选改动标记。
/// 源码包缺少自己的 Git 元数据时直接跳过，避免误用外层项目的版本。
fn record_revision(root: &Path) {
    if !root.join(".git").exists() {
        return;
    }
    // 同一分支的新提交只更新引用，HEAD 文件本身可能不变。
    for name in ["HEAD", "refs/heads", "packed-refs", "index"] {
        if let Some(relative) = git(root, &["rev-parse", "--git-path", name]) {
            let path = root.join(relative);
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    let Some(commit) = git(root, &["rev-parse", "--verify", "HEAD"]) else {
        return;
    };
    if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return;
    }
    println!("cargo:rustc-env=SPECPILOT_COMMIT={commit}");
    let mut args = vec!["status", "--porcelain=v1", "--untracked-files=normal", "--"];
    args.extend_from_slice(INPUTS);
    if let Some(changes) = git(root, &args) {
        println!("cargo:rustc-env=SPECPILOT_MODIFIED={}", !changes.is_empty());
    }
}

/// 记录当前 Cargo 构建的时间和配置，再由 Tauri 生成资源。时钟异常仅省略时间。
///
/// # Panics
///
/// Cargo 未提供构建配置或 Tauri 无法生成平台资源时终止本次构建。
fn main() {
    let root = Path::new("../../..");
    for input in INPUTS {
        println!("cargo:rerun-if-changed={}", root.join(input).display());
    }
    println!("cargo:rerun-if-env-changed=SPECPILOT_PACKAGE_RUN");
    record_revision(root);
    if let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH) {
        println!("cargo:rustc-env=SPECPILOT_BUILT_AT={}", elapsed.as_secs());
    }
    let profile = std::env::var("PROFILE").expect("缺少 Cargo 构建配置");
    println!("cargo:rustc-env=SPECPILOT_PROFILE={profile}");
    tauri_build::build();
}
