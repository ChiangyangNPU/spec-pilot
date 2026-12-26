//! 仅执行已授权、人工审阅的 Rust CLI。禁止从用例指定程序、Shell、环境或目录。
//! 工作副本与进程回收不提供系统级隔离。受信程序仍能访问当前用户的系统资源。
use crate::{
    tree::Tree,
    workspace::{Permission, Plan, Workspace},
};
use serde::Deserialize;
use specpilot_core::limits::{CASE_GRACE, COMPILE_TIMEOUT, OUTPUT_LIMIT, TEST_TIMEOUT};
use specpilot_workspace::Source;
use std::{
    collections::BTreeMap,
    env, fs,
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

/// 精确的外部行为判据。未声明的字段视为不支持，避免悄悄丢失断言。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expectation {
    /// UTF-8 标准输出，包含预期换行。
    pub stdout: String,
    /// 可为非零的预期进程退出码。
    pub exit: i32,
    /// 包括启动开销在内的上限，单位毫秒，至多 [`specpilot_core::limits::CASE_LIMIT`]。
    /// 运行器的硬超时跟随此值并留出余量。
    pub ms: u64,
}

/// 核对过的单个冻结用例。
pub struct Case {
    /// 用例编号。
    pub id: String,
    /// 直接送给程序的独立参数。
    pub args: Vec<String>,
    /// 不由被测程序计算的判据。
    pub expected: Expectation,
}

/// 真实程序的可复核观察值。
pub struct Reading {
    /// 由操作系统返回，异常终止不能伪造退出码。
    pub code: i32,
    /// 从启动到退出被观测的毫秒数。
    pub ms: u64,
    /// 标准输出完整字节。
    pub output: Vec<u8>,
}
/// 编译和逐条用例结果。无通过标志，由上层结合冻结范围判断。
#[derive(Default)]
pub struct Verification {
    /// 构建、编译单测、运行单测的真实退出码。
    pub commands: BTreeMap<String, i32>,
    /// 各用例的观测与精确比较结果。
    pub results: BTreeMap<String, (Reading, bool)>,
}

/// 仅从本机绝对工具目录查找 rustc，保留 rustup 代理的入口名称。
///
/// # Errors
/// 找不到可用编译器时阻塞。
pub fn compiler() -> Result<PathBuf, String> {
    let name = format!("rustc{}", env::consts::EXE_SUFFIX);
    let home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|h| h.join(".cargo")));
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .chain(home.map(|h| h.join("bin")))
        .filter(|p| p.is_absolute())
        .map(|p| p.join(&name))
        .find(|p| p.is_file())
        .ok_or_else(|| "未找到 rustc，请先安装 Rust 工具链。".into())
}

/// 持续读取至多 [`OUTPUT_LIMIT`] 加一字节的输出，防止管道反压。多读的一字节用于识别溢出。
///
/// 旧上限是 64 KiB：稍大工程的 cargo 诊断就会触顶，整个节点只报“输出超限”，反而看不到
/// 真正的编译错误。仍须有界，被测程序可能死循环打印。
fn capture(stream: impl Read + Send + 'static) -> thread::JoinHandle<std::io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        stream
            .take(OUTPUT_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

/// 行为用例的硬超时，单位秒：用例声明的预算加上固定余量。
///
/// 旧实现固定 10 秒，与声明值无关，一条需要等待外部资源的用例无从声明更长的预算。
/// 进程超过声明预算即判失败，余量只保证它有机会自行退出并留下诊断。
fn case_timeout(declared_ms: u64) -> u64 {
    declared_ms / 1000 + CASE_GRACE.as_secs()
}

/// 轮询真实退出状态，每次调用只拥有本次进程树。诊断不写入项目记录。
///
/// # Errors
/// 取消、超时、管道超限、信号退出和回收失败都不会形成通过证据。
fn observe(
    cmd: &mut Command,
    cancel: &AtomicBool,
    seconds: u64,
    log: &mut impl FnMut(&str),
) -> Result<Reading, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("已取消。".into());
    }
    let start = Instant::now();
    let mut tree = Tree::spawn(
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .map_err(|_| "无法启动编译器或被测程序。")?;
    let out = capture(tree.child.stdout.take().ok_or("没有输出通道。")?);
    let err = capture(tree.child.stderr.take().ok_or("没有诊断通道。")?);
    let code = loop {
        if cancel.load(Ordering::Acquire) {
            return Err("已取消。".into());
        }
        if start.elapsed() > Duration::from_secs(seconds) {
            return Err("命令超时，执行未完成。".into());
        }
        if let Some(status) = tree.child.try_wait().map_err(|_| "无法读取进程状态。")? {
            break status.code().ok_or("程序异常终止。")?;
        }
        thread::sleep(Duration::from_millis(5));
    };
    let ms = start.elapsed().as_millis() as u64;
    tree.stop().map_err(|_| "无法确认进程树退出。")?;
    let mut streams = Vec::new();
    for handle in [err, out] {
        let deadline = Instant::now() + Duration::from_secs(1);
        while !handle.is_finished() {
            if Instant::now() > deadline {
                return Err("输出通道未关闭。".into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        // 溢出必须拒绝比较截断结果，读取失败同样不形成证据。
        let data = handle
            .join()
            .ok()
            .and_then(Result::ok)
            .filter(|v| v.len() <= OUTPUT_LIMIT)
            .ok_or_else(|| format!("单个输出通道超过 {} KiB 或读取失败。", OUTPUT_LIMIT / 1024))?;
        if !data.is_empty() {
            log(&String::from_utf8_lossy(&data))
        }
        streams.push(data)
    }
    log(&format!("退出 {code} · {ms} ms"));
    Ok(Reading {
        code,
        ms,
        output: streams.pop().ok_or("缺少标准输出。")?,
    })
}

/// 固定编译选项，保留编译器代理及链接工具所需路径。被测程序不会继承这些变量。
fn build(work: &Workspace, compiler: &std::path::Path) -> Command {
    let mut cmd = Command::new(compiler);
    work.configure(&mut cmd);
    for key in [
        "PATH",
        "RUSTUP_HOME",
        "RUSTUP_TOOLCHAIN",
        "SDKROOT",
        "LIB",
        "INCLUDE",
        "SystemRoot",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    // rustup 和 MSVC 会从系统安装目录发现编译工具，单测及被测程序仍单独创建命令。
    #[cfg(windows)]
    for key in [
        "SystemDrive",
        "windir",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "CommonProgramFiles",
        "CommonProgramFiles(x86)",
        "CommonProgramW6432",
        "ProgramData",
        "VSINSTALLDIR",
        "VCINSTALLDIR",
        "VCToolsInstallDir",
        "WindowsSdkDir",
        "WindowsSDKVersion",
        "UniversalCRTSdkDir",
        "UCRTVersion",
        "LIBPATH",
        "PATHEXT",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    if env::var_os("RUSTUP_HOME").is_none() {
        if let Some(home) = env::home_dir() {
            cmd.env("RUSTUP_HOME", home.join(".rustup"));
        }
    }
    cmd
}

/// 固定主入口与单测编译参数，避免用户提供编译选项。
fn single_build(work: &Workspace, compiler: &std::path::Path, test: bool) -> Command {
    let mut cmd = build(work, compiler);
    cmd.args(["--edition=2021", "-Dwarnings", "main.rs", "-o"]);
    cmd.arg(format!(
        "{}{}",
        if test { "unit" } else { "program" },
        env::consts::EXE_SUFFIX
    ));
    if test {
        cmd.arg("--test");
    }
    cmd
}

/// 将受限工程拷贝到新目录。只使用 Cargo 报告的当前目标程序，不从用户输入解析可执行路径。
///
/// # Errors
/// 缺少工具、写入失败、命令失败、输出异常或路径越界均阻止后续执行。
fn cargo_targets(
    source: &Source,
    work: &Workspace,
    compiler: &std::path::Path,
    cancel: &AtomicBool,
    log: &mut impl FnMut(&str),
    result: &mut Verification,
    codes: &mut Vec<(String, i32)>,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let package = source.package()?.ok_or("缺少 Cargo 清单。")?;
    let cargo = compiler.with_file_name(format!("cargo{}", env::consts::EXE_SUFFIX));
    if !cargo.is_file() {
        return Err("请将 cargo 与 rustc 安装到同一工具目录。".into());
    }
    let root = work.root.path();
    copy_cargo(source, work)?;
    let mut program = None;
    let mut units = Vec::new();
    for (step, action) in [("build", "build"), ("compile-tests", "test")] {
        let mut cmd = build(work, &cargo);
        cmd.env("CARGO_HOME", root.join("cargo-home"))
            .env("RUSTC", compiler)
            .env("RUSTFLAGS", "-Dwarnings")
            .args([
                action,
                "--offline",
                "--message-format=json-render-diagnostics",
                "--target-dir",
                "target",
            ]);
        if action == "build" {
            if source.vendored() {
                cmd.arg("--locked");
            }
            cmd.args(["--package", &package, "--bin", &package]);
        } else {
            cmd.args(["--workspace", "--locked", "--no-run"]);
        }
        let scope = if action == "build" {
            package.as_str()
        } else {
            "全部工作区成员"
        };
        log(&format!("cargo {action} · {scope} · 离线"));
        // Cargo 元数据只用于定位产物，向用户展示 stderr 诊断与命令状态。
        let reading = observe(&mut cmd, cancel, COMPILE_TIMEOUT.as_secs(), &mut |line| {
            if !line.starts_with("{\"reason\":") {
                log(line)
            }
        })?;
        codes.push((step.into(), reading.code));
        if reading.code != 0 {
            return Err(format!("cargo {action} 失败，退出码 {}", reading.code));
        }
        result.commands.insert(step.into(), reading.code);
        let target = root
            .join("target")
            .canonicalize()
            .map_err(|_| "构建目录不可用。")?;
        for line in reading
            .output
            .split(|c| *c == b'\n')
            .filter(|b| !b.is_empty())
        {
            let message: serde_json::Value =
                serde_json::from_slice(line).map_err(|_| "Cargo 产物清单无效。")?;
            if message["reason"] != "compiler-artifact" {
                continue;
            }
            let Some(path) = message["executable"].as_str() else {
                continue;
            };
            let path = PathBuf::from(path)
                .canonicalize()
                .map_err(|_| "找不到 Cargo 产物。")?;
            if !path.starts_with(&target) || !path.is_file() {
                return Err("Cargo 产物超出范围。".into());
            }
            if action == "build"
                && message["target"]["name"] == package
                && message["target"]["kind"][0] == "bin"
            {
                program = Some(path);
            } else if action == "test" && message["profile"]["test"] == true {
                units.push(path);
            }
        }
    }
    Ok((program.ok_or("未构建 CLI 入口。")?, units))
}

/// 按已校验的清单和相对路径复制受限工程，禁止调用者附加文件。
///
/// # Errors
/// 准备目录或写入任一文件失败时终止本次构建。
fn copy_cargo(source: &Source, work: &Workspace) -> Result<(), String> {
    let root = work.root.path();
    for (name, body) in source.entries() {
        let file = root.join(name);
        fs::create_dir_all(file.parent().ok_or("缺少目录。")?)
            .and_then(|_| fs::write(file, body))
            .map_err(|_| "无法准备工程副本。")?;
    }
    // 仅固定的目录源能够替换 crates.io。绝不读取或复制项目自身的 .cargo 配置。
    if source.vendored() {
        let config = "[source.crates-io]\nreplace-with='specpilot'\n[source.specpilot]\ndirectory='vendor'\n";
        fs::create_dir(root.join(".cargo"))
            .and_then(|_| fs::write(root.join(".cargo/config.toml"), config))
            .map_err(|_| "无法准备受控目录源。")?;
    }
    Ok(())
}

/// 统一准备一次性本机工作目录。
///
/// # Errors
/// 无法创建独立目录时拒绝回退到源码树。
fn compilation_dir() -> Result<Workspace, String> {
    let work = Plan {
        id: 1,
        required: Permission::Local,
        isolated: false,
        inputs: vec![],
    }
    .authorize(Permission::Local)
    .and_then(|g| g.prepare())
    .map_err(|_| "无法准备编译目录。")?;
    Ok(work)
}

/// 界面可选的预检模式。真实阶段验证始终独立执行。
pub enum CommandMode {
    /// 只做编译检查。
    Check,
    /// 编译正式目标。
    Build,
    /// 编译并执行单测。
    Test,
}

/// 两种 Rust 运行器只在临时副本构建。
pub struct RustRunner;
impl RustRunner {
    /// 使用固定参数在临时副本预检，返回真实命令退出码。只读诊断通过回调发送。
    ///
    /// # Errors
    /// 工具缺失、异常退出、警告、测试失败、超时、取消或输出溢出时不放行。
    pub fn preflight(
        source: &Source,
        mode: CommandMode,
        cancel: &AtomicBool,
        log: impl FnMut(&str),
    ) -> Result<BTreeMap<String, i32>, String> {
        Self::preflight_observed(source, mode, cancel, log, &mut Vec::new())
    }

    /// 预检时将进程返回的真实退出码依次追加到 codes，失败时也保留已观测的值。
    ///
    /// # Errors
    /// 沿用预检的失败条件，未正常退出的命令不会补造退出码。
    pub fn preflight_observed(
        source: &Source,
        mode: CommandMode,
        cancel: &AtomicBool,
        mut log: impl FnMut(&str),
        codes: &mut Vec<(String, i32)>,
    ) -> Result<BTreeMap<String, i32>, String> {
        if matches!(mode, CommandMode::Test) {
            return Ok(Self::verify_observed(source, &[], cancel, log, codes)?.commands);
        }
        let check = matches!(mode, CommandMode::Check);
        let action = if check { "check" } else { "build" };
        let compiler = compiler()?;
        let work = compilation_dir()?;
        let root = work.root.path();
        let mut cmd = match source {
            Source::Single(body) => {
                fs::write(root.join("main.rs"), body).map_err(|_| "无法准备代码副本。")?;
                let mut cmd = single_build(&work, &compiler, false);
                if check {
                    cmd.arg("--emit=metadata");
                }
                cmd
            }
            Source::Cargo { .. } => {
                source.package()?;
                copy_cargo(source, &work)?;
                let cargo = compiler.with_file_name(format!("cargo{}", env::consts::EXE_SUFFIX));
                if !cargo.is_file() {
                    return Err("未找到同目录 cargo。".into());
                }
                let mut cmd = build(&work, &cargo);
                cmd.env("CARGO_HOME", root.join("cargo-home"))
                    .env("RUSTC", &compiler)
                    .env("RUSTFLAGS", "-Dwarnings")
                    .args([action, "--offline", "--workspace", "--target-dir", "target"]);
                if source.vendored() {
                    cmd.arg("--locked");
                }
                if check {
                    cmd.arg("--all-targets");
                }
                cmd
            }
        };
        let reading = observe(&mut cmd, cancel, COMPILE_TIMEOUT.as_secs(), &mut log)?;
        codes.push((action.into(), reading.code));
        if reading.code != 0 {
            return Err(format!("{action} 失败，退出码 {}", reading.code));
        }
        Ok(BTreeMap::from([(action.into(), reading.code)]))
    }

    /// 编译、执行单元测试并按需逐例比较。空计划只用于阶段间的构建检查。
    ///
    /// # Errors
    /// 构建失败、零单测、忽略测试、取消或环境异常阻塞。行为不符保留为真实失败项。
    pub fn verify(
        source: &Source,
        cases: &[Case],
        cancel: &AtomicBool,
        log: impl FnMut(&str),
    ) -> Result<Verification, String> {
        Self::verify_observed(source, cases, cancel, log, &mut Vec::new())
    }

    /// 逐项记录构建、测试与行为程序的真实退出码。行为用例只写序号，避免泄漏参数。
    ///
    /// # Errors
    /// 验证失败保留此前完整观测，诊断文本不参与退出码计算。
    pub fn verify_observed(
        source: &Source,
        cases: &[Case],
        cancel: &AtomicBool,
        mut log: impl FnMut(&str),
        codes: &mut Vec<(String, i32)>,
    ) -> Result<Verification, String> {
        let compiler = compiler()?;
        let work = compilation_dir()?;
        let root = work.root.path();
        let mut result = Verification::default();
        let (program, units) = match source {
            Source::Single(body) => {
                fs::write(root.join("main.rs"), body).map_err(|_| "无法准备代码副本。")?;
                for (name, test) in [("build", false), ("compile-tests", true)] {
                    log(name);
                    let reading = observe(
                        &mut single_build(&work, &compiler, test),
                        cancel,
                        COMPILE_TIMEOUT.as_secs(),
                        &mut log,
                    )?;
                    codes.push((name.into(), reading.code));
                    if reading.code != 0 {
                        return Err(format!("{name} 失败，退出码 {}", reading.code));
                    }
                    result.commands.insert(name.into(), reading.code);
                }
                (
                    root.join(format!("program{}", env::consts::EXE_SUFFIX)),
                    vec![root.join(format!("unit{}", env::consts::EXE_SUFFIX))],
                )
            }
            Source::Cargo { .. } => cargo_targets(
                source,
                &work,
                &compiler,
                cancel,
                &mut log,
                &mut result,
                codes,
            )?,
        };
        let mut tested = false;
        for (index, path) in units.iter().enumerate() {
            log(&format!("测试程序 #{}", index + 1));
            let mut cmd = Command::new(path);
            work.configure(&mut cmd);
            let tests = observe(&mut cmd, cancel, TEST_TIMEOUT.as_secs(), &mut log)?;
            codes.push((format!("unit-{}", index + 1), tests.code));
            let output = String::from_utf8_lossy(&tests.output);
            let summary = output
                .lines()
                .rev()
                .find(|s| s.starts_with("test result:"))
                .unwrap_or("");
            if tests.code != 0
                || !summary.starts_with("test result: ok. ")
                || !summary.contains("; 0 ignored;")
            {
                return Err(format!("单测没有全部执行通过，退出码 {}。", tests.code));
            }
            result.commands.insert("unit".into(), tests.code);
            tested |= !summary.starts_with("test result: ok. 0 passed");
        }
        if !tested {
            return Err("至少需要一条已通过的测试。".into());
        }

        for (index, case) in cases.iter().enumerate() {
            log(&case.id);
            let mut cmd = Command::new(&program);
            work.configure(&mut cmd);
            let r = observe(
                cmd.args(&case.args),
                cancel,
                case_timeout(case.expected.ms),
                &mut log,
            )?;
            codes.push((format!("case-{}", index + 1), r.code));
            let expected = &case.expected;
            let passed = r.code == expected.exit
                && r.output == expected.stdout.as_bytes()
                && r.ms <= expected.ms;
            log(if passed {
                "断言通过"
            } else {
                "断言失败"
            });
            result.results.insert(case.id.clone(), (r, passed));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 硬超时跟随用例声明的预算：不足一秒的用例只留余量，满额用例也留同样的余量。
    #[test]
    fn case_timeout_follows_the_declared_budget() {
        use specpilot_core::limits::CASE_LIMIT;
        assert_eq!(case_timeout(500), CASE_GRACE.as_secs());
        assert_eq!(case_timeout(2_000), 2 + CASE_GRACE.as_secs());
        assert_eq!(
            case_timeout(CASE_LIMIT),
            CASE_LIMIT / 1000 + CASE_GRACE.as_secs()
        );
    }
}
