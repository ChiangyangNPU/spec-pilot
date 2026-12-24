//! 本地工作区的只读项目清单。
//!
//! 调用方负责获取用户选定的目录。预检仅查询元数据，独立的文档检查仅按白名单读取。
//! 文件存在不代表内容有效，也不构成运行、写入、审批或恢复历史状态的依据。

#![deny(missing_docs)]
mod cargo;
mod documents;
mod source;
mod vendor;
pub use documents::{artifact, documents, publish, publish_requirement, requirement, restore};
pub use source::Source;
pub use specpilot_contracts::{CaseResult, Change, Documents, Evidence, TraceRow, FILES};

use serde::Serialize;
use std::{fs, io, path::Path};

/// 沿用终端 Skill 的六份阶段文件名。保留编号顺序，供界面列出已发现与待补项。
const DOCUMENTS: [&str; 6] = [
    "01-srs.md",
    "02-design.md",
    "03-tasks.md",
    "04-test-cases.md",
    "05-dev-doc.md",
    "06-test-report.md",
];

/// 当前目录下的 Git 标记类型。未调用 Git，不宣称工作区干净。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GitMarker {
    /// 存在 .git 目录。
    Directory,
    /// 存在非空 .git 文件，可能为工作树或子模块指针，不跟随指针。
    File,
    /// 没有可识别的标记，可能位于仓库子目录。
    Absent,
}

/// 一次性预检快照。路径和文件名仅供展示，后续操作不可复用为授权。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectReport {
    /// 本次选择的根路径，不能表示为 UTF-8 的字符使用替代符。
    pub root: String,
    /// 根目录下的 Git 标记。
    pub git: GitMarker,
    /// 已发现的常见构建入口，不解析或执行内容。
    pub build_files: Vec<&'static str>,
    /// 项目约束、说明与复盘记录的相对路径。
    pub guidance: Vec<&'static str>,
    /// 已找到的非空阶段文档名称。
    pub documents: Vec<&'static str>,
    /// 未找到或不满足普通非空文件要求的阶段文件名称。
    pub missing: Vec<&'static str>,
    /// 是否存在普通的 docs/changes 目录。
    pub changes: bool,
    /// 因链接、异常类型、空文件或访问错误无法确认的相对路径。
    pub skipped: Vec<&'static str>,
}

/// 只区分预检实际需要的文件类型，空文件和异常项归为不可用。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// 可用于继续检查固定子项的目录。
    Directory,
    /// 非空普通文件。
    File,
    /// 确认不存在。
    Absent,
    /// 不能安全确认的入口。
    Skipped,
}

/// 查询末级路径自身。调用者先检查父目录，避免通过项目内的链接继续下探。
fn entry(path: &Path) -> Entry {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Entry::Absent,
        Err(_) => return Entry::Skipped,
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Windows 的目录联接等重解析点未必被识别为符号链接。
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Entry::Skipped;
        }
    }
    if metadata.is_dir() {
        Entry::Directory
    } else if metadata.is_file() && metadata.len() > 0 {
        Entry::File
    } else {
        Entry::Skipped
    }
}

/// 对固定相对路径进行类型匹配。缺失项保持缺失，异常项额外列入提示。
fn matches_entry(
    root: &Path,
    name: &'static str,
    expected: Entry,
    skipped: &mut Vec<&'static str>,
) -> bool {
    match entry(&root.join(name)) {
        value if value == expected => true,
        Entry::Absent => false,
        _ => {
            skipped.push(name);
            false
        }
    }
}

/// 在用户选择的目录中收集一次文件清单，不递归扫描、不读取文件正文或外部仓库。
///
/// # Errors
///
/// 根目录必须是绝对路径、可列举的普通目录。单个标记检查失败只影响该项。
pub fn inspect(root: &Path) -> io::Result<ProjectReport> {
    if !root.is_absolute() || entry(root) != Entry::Directory {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "请选择普通项目目录",
        ));
    }
    // 确认根目录可以列举，但不保存或遍历与本次检查无关的文件名。
    fs::read_dir(root)?;
    let mut skipped = Vec::new();
    let git = match entry(&root.join(".git")) {
        Entry::Directory => GitMarker::Directory,
        Entry::File => GitMarker::File,
        Entry::Absent => GitMarker::Absent,
        Entry::Skipped => {
            skipped.push(".git");
            GitMarker::Absent
        }
    };
    let mut build_files = Vec::new();
    for name in [
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "pom.xml",
        "build.gradle",
        "build.gradle.kts",
        "go.mod",
        "Makefile",
    ] {
        if matches_entry(root, name, Entry::File, &mut skipped) {
            build_files.push(name);
        }
    }
    let mut guidance = Vec::new();
    for name in ["AGENTS.md", "CLAUDE.md", "README.md"] {
        if matches_entry(root, name, Entry::File, &mut skipped) {
            guidance.push(name);
        }
    }
    let has_docs = matches_entry(root, "docs", Entry::Directory, &mut skipped);
    let mut documents = Vec::new();
    let mut missing = Vec::new();
    let docs = root.join("docs");
    for name in DOCUMENTS {
        if has_docs && matches_entry(&docs, name, Entry::File, &mut skipped) {
            documents.push(name);
        } else {
            missing.push(name);
        }
    }
    if has_docs {
        for name in ["docs/00-constitution.md", "docs/lessons.md"] {
            if matches_entry(root, name, Entry::File, &mut skipped) {
                guidance.push(name);
            }
        }
    }
    let changes = has_docs && matches_entry(root, "docs/changes", Entry::Directory, &mut skipped);
    Ok(ProjectReport {
        root: root.to_string_lossy().into_owned(),
        git,
        build_files,
        guidance,
        documents,
        missing,
        changes,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    //! 临时目录用例与终端样例共同约束路径和文件契约。
    use super::*;

    /// 现有终端项目可直接识别，且复盘与轻量级变更目录不计入六份阶段文件。
    #[test]
    fn recognizes_existing_terminal_example() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/todo-cli");
        let report = inspect(&root).unwrap();
        assert_eq!(report.documents, DOCUMENTS);
        assert!(report.missing.is_empty());
        assert!(report.changes);
        assert!(report.guidance.contains(&"docs/00-constitution.md"));
        assert!(report.guidance.contains(&"docs/lessons.md"));
    }

    /// 空项目不应被初始化，未选择、相对路径与普通文件均不可作为根目录。
    #[test]
    fn handles_new_and_invalid_roots_without_writing() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("新 项目");
        assert!(inspect(&root).is_err());
        assert!(inspect(Path::new(".")).is_err());
        fs::create_dir(&root).unwrap();
        let report = inspect(&root).unwrap();
        assert_eq!(report.missing, DOCUMENTS);
        assert_eq!(report.git, GitMarker::Absent);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        fs::write(root.join("file"), b"data").unwrap();
        assert!(inspect(&root.join("file")).is_err());
    }

    /// 工作树标记只按类型识别。空文档和同名目录不可冒充既有阶段材料。
    #[test]
    fn distinguishes_files_directories_and_empty_documents() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join(".git"), b"gitdir: ../external").unwrap();
        fs::write(root.join("Cargo.toml"), b"[package]").unwrap();
        fs::create_dir_all(root.join("docs/01-srs.md")).unwrap();
        fs::write(root.join("docs/02-design.md"), b"").unwrap();
        fs::write(root.join("docs/03-tasks.md"), b"tasks").unwrap();
        let report = inspect(root).unwrap();
        assert_eq!(report.git, GitMarker::File);
        assert_eq!(report.build_files, ["Cargo.toml"]);
        assert_eq!(report.documents, ["03-tasks.md"]);
        assert_eq!(report.skipped, ["01-srs.md", "02-design.md"]);
        assert_eq!(report.missing.len(), 5);
        fs::remove_file(root.join(".git")).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        assert_eq!(inspect(root).unwrap().git, GitMarker::Directory);
    }

    /// 链接到项目外的 docs 不可继续检查。根目录或单个入口为链接时同样拒绝。
    #[cfg(unix)]
    #[test]
    fn skips_linked_material() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let external = temp.path().join("other");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&external).unwrap();
        fs::write(external.join("01-srs.md"), b"foreign").unwrap();
        symlink(&external, root.join("docs")).unwrap();
        symlink(external.join("01-srs.md"), root.join("AGENTS.md")).unwrap();
        let report = inspect(&root).unwrap();
        assert!(report.documents.is_empty());
        assert!(report.guidance.is_empty());
        assert_eq!(report.skipped, ["AGENTS.md", "docs"]);
        assert!(inspect(&root.join("docs")).is_err());
    }
}
