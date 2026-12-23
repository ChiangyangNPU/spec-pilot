//! 本地发包校验。使用与桌面应用相同的公钥、插件和清单解析器，离线验证每个附件。
//! 不访问网络、不读取私钥。macOS 在临时目录验证应用替换，Windows 不启动安装器。

use serde_json::Value;
use std::{error::Error, fs, path::PathBuf};
use tauri::test::mock_builder;
use tauri_plugin_updater::UpdaterExt;

/// 模拟早期版本读取待发布清单，检查文件、签名、版本是否一致，并验证损坏包被拒绝。
///
/// # Errors
///
/// 参数、版本、附件、插件配置或签名有误均以非零状态退出，阻止生成可发布的目录。
fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(args.next().ok_or("缺少清单路径")?);
    let manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let dir = path.parent().ok_or("清单没有父目录")?;
    let mut context = tauri::generate_context!();
    if manifest["version"] != context.package_info().version.to_string() {
        return Err("清单与工作区版本不符".into());
    }
    // 同版本不会出现升级候选。只在模拟运行时降低本机版本，不修改源文件或签名。
    context.package_info_mut().version = semver::Version::new(0, 0, 0);
    let app = mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)?;
    let targets = manifest["platforms"].as_object().ok_or("清单缺少平台")?;
    if targets.is_empty() {
        return Err("清单没有可安装的平台".into());
    }
    for platform in targets.keys() {
        // 为每次校验分配独立的虚拟应用路径，绝不让安装逻辑接触开发目录或真实应用。
        let sandbox = tempfile::tempdir()?;
        let bundle = sandbox.path().join("SpecPilot.app");
        let binary = bundle.join("Contents/MacOS/specpilot-desktop");
        fs::create_dir_all(bundle.join("Contents/MacOS"))?;
        fs::write(&binary, b"previous version")?;
        let update = app
            .updater_builder()
            .executable_path(&binary)
            .target(platform)
            .build()?
            .restore_update(manifest.clone())?
            .ok_or("不能解析更新候选")?;
        let name = match platform.as_str() {
            "darwin-aarch64" => "SpecPilot.app.tar.gz".to_owned(),
            "windows-x86_64" => format!("SpecPilot_{}_x64-setup.exe", update.version),
            _ => return Err("未知的更新平台".into()),
        };
        if !update
            .download_url
            .path()
            .ends_with(&format!("/v{}/{name}", update.version))
        {
            return Err("包名与版本或平台不匹配".into());
        }
        let mut data = fs::read(dir.join(name))?;
        update.verify(&data)?;
        #[cfg(target_os = "macos")]
        if platform == "darwin-aarch64" {
            update.install(&data)?;
            let verified = std::process::Command::new("codesign")
                .args(["--verify", "--deep", "--strict"])
                .arg(&bundle)
                .status()?;
            if !verified.success() || fs::metadata(&binary)?.len() <= 16 {
                return Err("临时应用替换或资源验签失败".into());
            }
            println!("macOS 临时目录应用替换及 codesign 校验通过");
        }
        // 只改内存副本。验签器必须拒绝损坏的内容及与签名不匹配的版本号。
        let mut wrong = update.clone();
        wrong.version = "0.0.0".into();
        if wrong.verify(&data).is_ok() {
            return Err("未能拒绝错误版本".into());
        }
        data.push(0);
        if update.verify(&data).is_ok() {
            return Err("未能拒绝损坏包".into());
        }
        println!(
            "{platform} v{} 签名、版本、损坏包拒绝检查通过",
            update.version
        );
    }
    Ok(())
}
