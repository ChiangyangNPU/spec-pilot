//! 单文件 Rust CLI 验收夹具，仅读取第一个参数。
use std::process::ExitCode;

// specpilot: T1
/// 提取首个参数，缺参由入口决定退出码。
fn first(mut args: impl Iterator<Item = String>) -> Option<String> {
    args.next()
}

/// 回显参数并正常退出，缺参时无输出且返回 2。
fn main() -> ExitCode {
    if let Some(value) = first(std::env::args().skip(1)) {
        println!("{value}");
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

/// 确保缺参与显式空字符串可区分。
#[test]
fn missing_argument() {
    assert_eq!(first(std::iter::empty()), None);
    assert_eq!(first(std::iter::once(String::new())), Some(String::new()));
}
