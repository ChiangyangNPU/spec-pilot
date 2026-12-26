//! 仅为原生确认过的项目根提供固定 Git 动作。没有通用命令、任意目标目录或远端操作。
use crate::tree::Tree;
use serde::{Deserialize, Serialize};
use specpilot_core::limits::{ARGUMENT_LIMIT, EDIT_LIMIT, FILE_LIMIT, GIT_TIMEOUT, PROJECT_FILES};
use std::{
    env,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// 受限写入意图。已有文件和分支由后端根据快照序号选择。
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub enum Action {
    /// 暂存单一路径的当前版本。
    Stage(usize),
    /// 切换到已有本地分支。
    Switch(usize),
    /// 从 HEAD 新建并切换。
    Create(String),
    /// 在固定的新目录检出新分支。
    Worktree(String),
    /// 只提交已审阅的索引树。
    Commit(String),
}

/// 窗口可完整审阅的 Git 输出上限，与窗口可编辑的单份文件上限相同。
///
/// 差异和状态要整份送入窗口供用户审阅，提交前还要与审阅时逐字节比较，所以不能截断显示。
/// 旧值 1 MiB 按小型仓库估的：导入的数据表稍大，一次改动就超出，整个 Git 面板无法打开。
const VIEW_LIMIT: u64 = EDIT_LIMIT as u64;

/// 一次性快照。保留完整索引对象标识以发现相同摘要说明背后的二进制变化。
#[derive(Clone, Serialize, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// 当前完整对象号。
    pub head: String,
    /// 当前本地分支，分离状态拒绝写操作。
    pub branch: String,
    /// 可选本地分支。
    pub branches: Vec<String>,
    /// 分支引用目标与名称一起参与比较。
    #[serde(skip)]
    refs: String,
    /// 所有工作树的原生展示清单。
    pub worktrees: String,
    /// 状态码和原始路径。
    pub files: Vec<(String, String)>,
    /// 已暂存补丁。
    pub staged: String,
    /// 跟踪文件的未暂存补丁。
    pub unstaged: String,
}

/// 锁内解析的程序和仓库，命令始终使用同一对路径。
pub struct Repository {
    /// 原生授权显示的绝对程序路径。
    pub program: PathBuf,
    /// 已选择且复核的项目根。
    root: PathBuf,
}

/// 控制分支名与同级工作树目录名。额外的 Git 语法约束仍由 Git 拒绝。
fn valid(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
        && !name.contains("..")
        && name.split('/').all(|s| {
            !s.is_empty() && !s.starts_with('.') && !s.ends_with('.') && !s.ends_with(".lock")
        })
}

impl Repository {
    /// 只在绝对搜索目录定位原生程序，不运行脚本或使用相对路径。
    ///
    /// # Errors
    /// 缺少 Git 或目录自身没有仓库标记时拒绝。
    pub fn locate(root: &Path) -> Result<Self, String> {
        if !root.is_absolute() || !root.join(".git").exists() {
            return Err("请打开 Git 仓库根目录。".into());
        }
        let dirs = env::var_os("PATH").unwrap_or_default();
        let paths = env::split_paths(&dirs);
        #[cfg(target_os = "macos")]
        let paths = paths.chain([
            PathBuf::from("/usr/bin"),
            PathBuf::from("/opt/homebrew/bin"),
        ]);
        let name = if cfg!(windows) { "git.exe" } else { "git" };
        let program = paths
            .filter(|p| p.is_absolute())
            .map(|d| d.join(name))
            .find(|p| p.is_file())
            .ok_or("未找到 Git 原生程序。")?;
        Ok(Self {
            program,
            root: root.to_owned(),
        })
    }

    /// 固定参数、禁止交互并限制每次输出和等待时间，配置与钩子必须来自已确认的可信环境。
    ///
    /// # Errors
    /// 进程、退出状态、输出编码或资源预算不符合要求时返回脱敏提示。
    fn run(&self, args: &[&str], index: Option<&Path>) -> Result<String, String> {
        self.capture(args, index, VIEW_LIMIT)
    }

    /// 读取一条 Git 命令的完整标准输出。最多读入上限之外的一个字节，用来区分恰好达到
    /// 上限与超过上限；超过时不返回被截断的内容。
    ///
    /// # Errors
    /// 进程、退出状态、输出编码或超过 limit 时返回脱敏提示。
    fn capture(&self, args: &[&str], index: Option<&Path>, limit: u64) -> Result<String, String> {
        let mut cmd = Command::new(&self.program);
        cmd.env_clear()
            .current_dir(&self.root)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            // 禁止部分克隆按需取回缺失对象，避免在本机核对时触发远端访问。
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args([
                "--no-pager",
                "--literal-pathspecs",
                "-c",
                "color.ui=false",
                "-c",
                "core.quotePath=false",
                "-c",
                "core.fsmonitor=false",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "SystemRoot",
            "TEMP",
            "TMP",
            "TMPDIR",
            "APPDATA",
            "XDG_CONFIG_HOME",
        ] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        if let Some(file) = index {
            cmd.env("GIT_INDEX_FILE", file);
        }
        let mut tree = Tree::spawn(&mut cmd).map_err(|_| "无法启动 Git。")?;
        let mut output = tree
            .child
            .stdout
            .take()
            .ok_or("无法读取 Git。")?
            .take(limit + 1);
        // 独立读管道，防止大量差异阻塞退出轮询。
        let reader = thread::spawn(move || {
            let mut bytes = Vec::new();
            output.read_to_end(&mut bytes).map(|_| bytes)
        });
        let deadline = Instant::now() + GIT_TIMEOUT;
        let exit = loop {
            if let Some(code) = tree
                .child
                .try_wait()
                .map_err(|_| "无法核对 Git 退出状态。")?
            {
                break code;
            }
            if Instant::now() > deadline {
                return Err("Git 超时，请核对仓库实际状态。".into());
            }
            thread::sleep(Duration::from_millis(10));
        };
        tree.stop().map_err(|_| "无法确认 Git 已停止。")?;
        let bytes = reader
            .join()
            .ok()
            .and_then(Result::ok)
            .ok_or("Git 输出中断。")?;
        if bytes.len() as u64 > limit {
            return Err(format!(
                "Git 输出超过 {} MiB，窗口无法完整显示，请先用外部 Git 工具处理这部分变更。",
                limit / 1024 / 1024
            ));
        }
        if !exit.success() {
            return Err("Git 命令失败，请核对 HEAD、分支、冲突、身份和钩子。".into());
        }
        String::from_utf8(bytes).map_err(|_| "仅支持 UTF-8 文本差异和文件名。".into())
    }

    /// 在可信仓库核对指定提交内的固定文件。发布时传空取 HEAD，评审允许已取得的历史提交。
    ///
    /// # Errors
    /// 不接受缩写、标签、替换对象或过滤后的近似内容。无法取得原始对象时提示手工同步。
    pub fn requirement_commit(&self, expected: Option<&str>, text: &str) -> Result<String, String> {
        if expected.is_some_and(|id| !specpilot_core::team::commit_id(id)) {
            return Err("提交号无效。".into());
        }
        let unavailable = "本机缺少对应提交或需求，请先通过团队渠道同步 Git。";
        let id = self
            .run(
                &[
                    "--no-replace-objects",
                    "rev-parse",
                    "--verify",
                    &format!("{}^{{commit}}", expected.unwrap_or("HEAD")),
                ],
                None,
            )
            .map_err(|_| unavailable)?;
        let id = id.trim();
        if !specpilot_core::team::commit_id(id) || expected.is_some_and(|wanted| wanted != id) {
            return Err(unavailable.into());
        }
        // 正式需求可以达到单文件上限，按它读取；窗口的显示上限只约束差异和状态。
        let body = self
            .capture(
                &[
                    "--no-replace-objects",
                    "cat-file",
                    "blob",
                    &format!("{id}:docs/01-srs.md"),
                ],
                None,
                FILE_LIMIT,
            )
            .map_err(|_| unavailable)?;
        if body != text {
            return Err("正式需求与 Git 提交内容不同，请核对未提交修改和换行。".into());
        }
        Ok(id.to_owned())
    }

    /// 禁用外部差异和文本转换，完整对象号也参与确认后的二次比较。
    ///
    /// # Errors
    /// 差异无法完整读取时阻止提交。
    fn diff(&self, staged: bool, index: Option<&Path>) -> Result<String, String> {
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--full-index",
            "--no-renames",
            "--ignore-submodules=none",
        ];
        if staged {
            args.push("--cached");
        }
        args.push("--");
        self.run(&args, index)
    }

    /// 在当前根读取状态，文件名永远来自 Git 的零分隔协议。
    ///
    /// # Errors
    /// 非仓库根、分离 HEAD、无初始提交、合并冲突和异常输出不返回可写快照。
    pub fn inspect(&self) -> Result<Snapshot, String> {
        if !self
            .run(&["rev-parse", "--show-prefix"], None)?
            .trim()
            .is_empty()
        {
            return Err("需要打开仓库根目录。".into());
        }
        // 已解决冲突的合并仍有额外父提交，不能用普通单亲提交处理。
        let internal = self.run(&["rev-parse", "--absolute-git-dir"], None)?;
        let internal = Path::new(internal.trim_end_matches(['\r', '\n']));
        if [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
            "sequencer",
        ]
        .iter()
        .any(|marker| internal.join(marker).exists())
        {
            return Err("仓库有未结束的合并、变基或拣选，请先完成该操作。".into());
        }
        let branch = self
            .run(&["symbolic-ref", "--short", "HEAD"], None)?
            .trim()
            .to_owned();
        let head = self
            .run(&["rev-parse", "--verify", "HEAD"], None)?
            .trim()
            .to_owned();
        let refs = self.run(
            &[
                "for-each-ref",
                "--format=%(objectname) %(refname:strip=2)",
                "refs/heads/",
            ],
            None,
        )?;
        let branches = refs
            .lines()
            .filter_map(|line| line.split_once(' ').map(|(_, name)| name.to_owned()))
            .collect();
        let status = self.run(
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--no-renames",
                "--ignore-submodules=none",
            ],
            None,
        )?;
        let mut files = Vec::new();
        for record in status.split_terminator('\0') {
            let code = record.get(..2).ok_or("状态格式错误。")?;
            let name = record.get(3..).ok_or("无效路径。")?;
            if code.contains('U')
                || matches!(code, "AA" | "DD")
                || name.chars().any(char::is_control)
                || name.ends_with('/')
                || name.is_empty()
                || files.len() >= PROJECT_FILES
            {
                return Err(format!(
                    "存在冲突、嵌套仓库、特殊路径或超过 {PROJECT_FILES} 项变更，请先在 Git 处理。"
                ));
            }
            files.push((code.to_owned(), name.to_owned()));
        }
        Ok(Snapshot {
            head,
            branch,
            branches,
            refs,
            files,
            staged: self.diff(true, None)?,
            unstaged: self.diff(false, None)?,
            worktrees: self.run(&["worktree", "list", "--porcelain"], None)?,
        })
    }

    /// 同级目录名由后端生成。拒绝覆盖已有路径，包括失效链接。
    ///
    /// # Errors
    /// 路径冲突或无法完整传给 Git 时停止。
    fn destination(&self, name: &str) -> Result<String, String> {
        if !valid(name) {
            return Err("请使用简短的英文分支名，可包含数字、点、横线、下划线和斜线。".into());
        }
        let path = self
            .root
            .parent()
            .ok_or("没有可用上级目录。")?
            .join(format!("specpilot-{}", name.replace('/', "-")));
        if path.symlink_metadata().is_ok() {
            return Err("工作树目标已存在。".into());
        }
        path.into_os_string()
            .into_string()
            .map_err(|_| "目录编码无法识别。".into())
    }

    /// 从原生快照解析动作及授权说明，拒绝在脏目录上切换。
    ///
    /// # Errors
    /// 序号、输入范围、暂存内容或仓库状态不符时拒绝。
    pub fn describe(&self, s: &Snapshot, a: &Action) -> Result<String, String> {
        if matches!(a, Action::Create(_) | Action::Switch(_)) && !s.files.is_empty() {
            return Err("切换分支前请先处理工作区改动。".into());
        }
        match a {
            Action::Stage(i) => s
                .files
                .get(*i)
                .filter(|(code, _)| !code.ends_with(' '))
                .map(|(_, name)| format!("暂存当前磁盘版本 · {name}"))
                .ok_or("条目不存在或已暂存。".into()),
            Action::Switch(i) => s
                .branches
                .get(*i)
                .filter(|b| valid(b) && *b != &s.branch)
                .map(|b| format!("切换到本地分支 {b}"))
                .ok_or("请选择其他有效分支。".into()),
            Action::Create(name) if valid(name) => Ok(format!("创建并切换到 {name}")),
            Action::Worktree(name) => Ok(format!(
                "从当前 HEAD 创建分支 {name} 和独立工作树\n{}",
                self.destination(name)?
            )),
            // 提交说明经命令行传给 Git，受操作系统命令行长度约束；保持单行。
            // 清单进入原生授权框前会节选显示，长度不再另设上限，只由文件数约束。
            Action::Commit(text)
                if !text.trim().is_empty()
                    && text.len() <= ARGUMENT_LIMIT
                    && !text.chars().any(char::is_control)
                    && !s.staged.is_empty() =>
            {
                let files = s
                    .files
                    .iter()
                    .filter(|(code, _)| !code.starts_with([' ', '?']))
                    .map(|(_, name)| name.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                Ok(format!(
                    "提交已审阅的全部暂存内容，不推送\n{text}\n\n{files}"
                ))
            }
            _ => Err("请核对分支名、暂存区与单行提交说明。".into()),
        }
    }

    /// 确认后核对先前展示的状态。临时索引固定已审阅的树，避免提交未暂存文件。
    ///
    /// # Errors
    /// 漂移或命令失败不再派发后续动作，不自动回退 Git 已产生的副作用。
    pub fn apply(&self, s: &Snapshot, action: &Action) -> Result<String, String> {
        let detail = self.describe(s, action)?;
        if &self.inspect()? != s {
            return Err("仓库已变化，请重新检查。".into());
        }
        match action {
            Action::Stage(i) => self.run(&["add", "--", &s.files[*i].1], None)?,
            Action::Switch(i) => {
                self.run(&["switch", "--no-guess", "--", &s.branches[*i]], None)?
            }
            Action::Create(name) => self.run(&["switch", "-c", name, &s.head], None)?,
            Action::Worktree(name) => self.run(
                &[
                    "worktree",
                    "add",
                    "-b",
                    name,
                    "--",
                    &self.destination(name)?,
                    &s.head,
                ],
                None,
            )?,
            Action::Commit(text) => {
                let temp = tempfile::tempdir().map_err(|_| "无法建立临时索引。")?;
                let index = temp.path().join("index");
                let tree = self.run(&["write-tree"], None)?;
                self.run(&["read-tree", tree.trim()], Some(&index))?;
                if self.diff(true, Some(&index))? != s.staged || self.inspect()? != *s {
                    return Err("暂存内容已改变，请重新审阅。".into());
                }
                self.run(&["commit", "-m", text], Some(&index))?;
                let actual = self.run(&["rev-parse", "HEAD^{tree}", "HEAD^", "HEAD"], None)?;
                let facts: Vec<_> = actual.lines().collect();
                if facts.len() != 3 || facts[0] != tree.trim() || facts[1] != s.head {
                    return Err("提交已执行，但树或父提交与预期不同，请立即核对 Git 历史。".into());
                }
                return Ok(format!("已本地提交 {}", facts[2]));
            }
        };
        Ok(format!("已完成 · {detail}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    /// 仅在临时目录创建仓库。测试身份和行尾配置不影响开发仓库和全局配置。
    fn sample() -> (tempfile::TempDir, Repository) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("中文 工程");
        fs::create_dir(&root).unwrap();
        assert!(Command::new("git")
            .current_dir(&root)
            .args(["init", "-b", "trunk"])
            .status()
            .unwrap()
            .success());
        let repo = Repository::locate(&root).unwrap();
        for (k, v) in [
            ("user.name", "SpecPilot"),
            ("user.email", "test@example.invalid"),
            ("commit.gpgSign", "false"),
            ("core.autocrlf", "false"),
        ] {
            repo.run(&["config", "--local", k, v], None).unwrap();
        }
        fs::write(root.join("示例 file"), "one\n").unwrap();
        repo.run(&["add", "--", "示例 file"], None).unwrap();
        repo.run(&["commit", "-m", "init"], None).unwrap();
        (dir, repo)
    }
    /// 真实仓库可核对历史提交，未提交文本、短号和缺失对象均不能被当成同一份需求。
    #[test]
    fn committed_requirement() {
        let (_dir, repo) = sample();
        let file = repo.root.join("docs/01-srs.md");
        fs::create_dir(repo.root.join("docs")).unwrap();
        fs::write(&file, "需求\n").unwrap();
        assert!(repo.requirement_commit(None, "需求\n").is_err());
        repo.run(&["add", "docs/01-srs.md"], None).unwrap();
        repo.run(&["commit", "-m", "requirements"], None).unwrap();
        let id = repo.requirement_commit(None, "需求\n").unwrap();
        repo.run(&["commit", "--allow-empty", "-m", "next"], None)
            .unwrap();
        assert_ne!(repo.requirement_commit(None, "需求\n").unwrap(), id);
        assert_eq!(repo.requirement_commit(Some(&id), "需求\n").unwrap(), id);
        for invalid in ["HEAD", &id[..12], &"0".repeat(40), &"a".repeat(64)] {
            assert!(repo.requirement_commit(Some(invalid), "需求\n").is_err());
        }
        assert!(repo.requirement_commit(None, "需求\r\n").is_err());
    }

    /// 基于暂存冻结树提交，拒绝过期确认，保留同一文件未暂存差异。
    #[test]
    fn reviewed_commit() {
        let (_dir, repo) = sample();
        let path = repo.root.join("示例 file");
        fs::write(&path, "two\n").unwrap();
        let old = repo.inspect().unwrap();
        assert!(repo.apply(&old, &Action::Create("other".into())).is_err());
        repo.apply(&old, &Action::Stage(0)).unwrap();
        let staged = repo.inspect().unwrap();
        fs::write(&path, "three\n").unwrap();
        let commit = Action::Commit("本地提交".into());
        assert!(repo.apply(&staged, &commit).is_err());
        let now = repo.inspect().unwrap();
        assert!(now.unstaged.contains("+three") && now.staged.contains("+two"));
        let result = repo.apply(&now, &commit).unwrap();
        assert!(result.contains(&repo.inspect().unwrap().head));
        assert_eq!(
            repo.run(&["show", "HEAD:示例 file"], None).unwrap(),
            "two\n"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "three\n");
        assert!(repo.inspect().unwrap().staged.is_empty());
    }
    /// 正式需求可达单文件上限，三 MiB 的需求照常按提交号核对；窗口放不下的差异拒绝展示。
    /// 六百个变更文件照常检查和提交，提交说明按操作系统命令行的长度约束。
    #[test]
    fn large_requirement_and_diff() {
        let (_dir, repo) = sample();
        let file = repo.root.join("docs/01-srs.md");
        fs::create_dir(repo.root.join("docs")).unwrap();
        let text = format!("需求\n{}", "长".repeat(1024 * 1024));
        fs::write(&file, &text).unwrap();
        repo.run(&["add", "docs/01-srs.md"], None).unwrap();
        repo.run(&["commit", "-m", "requirements"], None).unwrap();
        repo.requirement_commit(None, &text).unwrap();
        // 改动一行三 MiB 的内容会产生六 MiB 差异：拒绝展示，不显示被截断的差异。
        fs::write(&file, format!("{text}追加\n")).unwrap();
        let error = repo.inspect().unwrap_err();
        assert!(error.contains("窗口无法完整显示"), "{error}");
        fs::write(&file, &text).unwrap();
        for i in 0..600 {
            fs::write(repo.root.join(format!("module-{i:04}-generated.rs")), "x").unwrap();
        }
        let snapshot = repo.inspect().unwrap();
        assert_eq!(snapshot.files.len(), 600);
        repo.run(&["add", "--", "."], None).unwrap();
        let staged = repo.inspect().unwrap();
        let long = "a".repeat(ARGUMENT_LIMIT + 1);
        assert!(repo.describe(&staged, &Action::Commit(long)).is_err());
        let message = "长".repeat(1000);
        repo.apply(&staged, &Action::Commit(message.clone()))
            .unwrap();
        let shown = repo
            .run(&["show", "-s", "--format=%B", "HEAD"], None)
            .unwrap();
        assert!(shown.contains(&message));
    }
    /// 切换分支后原工作树保持独立，特殊参数和既有路径不能作为新工作树。
    #[test]
    fn isolated_checkout() {
        let (dir, repo) = sample();
        let first = repo.inspect().unwrap();
        for bad in [
            "--help",
            "../outside",
            "a//b",
            "a.lock",
            "/tmp",
            "bad\nname",
        ] {
            assert!(repo
                .describe(&first, &Action::Worktree(bad.into()))
                .is_err())
        }
        repo.apply(&first, &Action::Create("topic/new".into()))
            .unwrap();
        let next = repo.inspect().unwrap();
        assert_eq!(next.branch, "topic/new");
        let marker = repo.root.join(".git/MERGE_HEAD");
        fs::write(&marker, &first.head).unwrap();
        assert!(repo.inspect().is_err());
        fs::remove_file(marker).unwrap();
        repo.apply(
            &next,
            &Action::Switch(next.branches.iter().position(|b| b == "trunk").unwrap()),
        )
        .unwrap();
        let action = Action::Worktree("topic/extra".into());
        repo.apply(&repo.inspect().unwrap(), &action).unwrap();
        let other = Repository::locate(&dir.path().join("specpilot-topic-extra")).unwrap();
        assert_eq!(other.inspect().unwrap().branch, "topic/extra");
        assert_eq!(repo.inspect().unwrap().branch, "trunk");
        assert!(repo.describe(&first, &action).is_err());
    }
}
