//! 桌面个人偏好的文件契约与读写协议。
//!
//! 目录由 Tauri 命令层解析，测试可传入临时目录。只允许读写八项个人偏好，
//! 不接收前端提供的路径。持锁比较旧值后才替换文件，避免旧窗口覆盖新数据。

use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use tempfile::NamedTempFile;

/// 设置文件格式版本，独立于应用版本。
///
/// 尚处开发期、没有外部发布用户，[`SettingsFile::decode`] 只接受当前版本：
/// 调整字段或合法值时直接递增本常量，旧文件按“版本不受支持”拒绝并保留原件。
/// 正式发布、需要兼容真实用户配置后，再在解码层恢复按版本迁移的逻辑与测试。
const VERSION: u32 = 4;
/// 常规快照不足 1 KiB，限制异常文件的读取量，避免启动时占用过多内存。
const MAX_BYTES: u64 = 64 * 1024;

/// 用户选择的明暗模式，跟随系统时不固化当前系统的实际颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    /// 将主题控制权交还给系统。
    System,
    /// 强制浅色。
    Light,
    /// 强制深色。
    Dark,
}

/// 内置主题。仅接受随桌面程序一起交付的配色，禁止外部样式和任意路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Palette {
    /// 松石。
    Pine,
    /// 靛蓝。
    Indigo,
    /// 暖砂。
    Sand,
    /// 简约白和深色共用基础色板，明暗由 Mode 决定。
    Default,
    /// 护眼米黄。
    Sepia,
    /// 护眼绿。
    Green,
    /// 带彩光背景和磨砂表面的液态玻璃。
    Glass,
    /// 带浮层折射与多向高光的液态玻璃 Pro。
    Liquid,
}

/// 文档预览字号档位，具体像素值由样式表管理。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum TextSize {
    /// 小号正文。
    Small,
    /// 标准正文。
    Normal,
    /// 大号正文。
    Large,
}

/// 桌面文件和 IPC 共用的策略标识，领域层不需要知道这些短名称。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum StrategyChoice {
    /// 自动流。
    Auto,
    /// 逐阶段审批。
    Review,
    /// 手动单步。
    Step,
}

/// 界面提交的完整快照。缺字段、额外字段和非法枚举均在反序列化时拒绝。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preferences {
    /// 用户选择的模式，与实际渲染出的明暗分开。
    mode: Mode,
    /// 明暗模式共用的内置主题。
    palette: Palette,
    /// 是否增强文字和控件边界对比度。
    contrast: bool,
    /// 文档和代码预览的字号档位。
    size: TextSize,
    /// 是否减小行距和区块边距。
    compact: bool,
    /// 新运行的默认策略，不能改变已经确认的运行或审批。
    strategy: StrategyChoice,
    /// 是否在下次启动后检查更新。仅本机用户明确开启时才联网。
    #[serde(rename = "autoCheck")]
    auto_check: bool,
    /// 是否在本机写入诊断日志（`logs/specpilot-YYYY-MM-DD.log`）。默认开启，可随时关闭。
    /// 命令层保存后据此同步日志器开关，因此对 crate 内可见。
    pub(crate) logging: bool,
}

impl Preferences {
    /// 生成单行、不含路径与密钥的偏好摘要，专供设置加载/保存日志使用。
    ///
    /// 枚举以 `Debug` 名称输出（如 `Dark`/`Review`），布尔值原样输出；
    /// 不暴露任何用户文件内容。
    pub(crate) fn log_summary(&self) -> String {
        format!(
            "mode={:?}, palette={:?}, contrast={}, compact={}, size={:?}, strategy={:?}, auto_check={}, logging={}",
            self.mode,
            self.palette,
            self.contrast,
            self.compact,
            self.size,
            self.strategy,
            self.auto_check,
            self.logging
        )
    }
}

/// 磁盘专用的版本外层，界面不能指定写入版本。
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SettingsFile {
    /// 由 Rust 维护的文件协议版本。
    version: u32,
    /// 本次完整提交的八项偏好。
    settings: Preferences,
}

impl SettingsFile {
    /// 解码当前版本的完整偏好快照。
    ///
    /// 开发阶段没有外部用户，不保留 v1～v3 的内存补字段与旧色板分级：版本不是
    /// [`VERSION`] 即拒绝并保留原件；字段缺失、多余字段或非法枚举由 serde 反序列化拒绝。
    /// 正式发布需要兼容旧配置时，再在此按版本补齐字段并安排“下一次显式保存才升级”。
    ///
    /// # Errors
    ///
    /// 文件不是合法 JSON、缺少版本号、版本不是当前版本或偏好结构不合法时返回固定提示。
    fn decode(bytes: &[u8]) -> Result<Preferences, String> {
        const INVALID: &str = "settings.json 格式不兼容或已损坏，请备份并检查原文件。";
        // 先单独识别版本，使旧版本得到“请使用匹配版本”的准确提示，而不是字段缺失提示。
        let doc: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        let version = doc
            .get("version")
            .and_then(|value| value.as_u64())
            .ok_or(INVALID)?;
        if version != u64::from(VERSION) {
            return Err("不支持此设置版本，请使用匹配版本的应用打开。".into());
        }
        let file: Self = serde_json::from_value(doc).map_err(|_| INVALID)?;
        Ok(file.settings)
    }
}

/// 只持有目录，不缓存文件内容，确保能检测其他进程的修改。
pub(crate) struct SettingsStore {
    /// 系统为当前应用分配的配置目录。
    directory: PathBuf,
}

impl SettingsStore {
    /// 绑定可信的应用配置目录。首次只读启动不创建任何文件。
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// 读取一份已校验的快照。只有文件不存在时返回 `Ok(None)`，允许旧键迁移。
    ///
    /// # Errors
    ///
    /// 文件不可读、异常大小、格式损坏或版本不兼容时保留原件并报告原因。
    pub(crate) fn load(&self) -> Result<Option<Preferences>, String> {
        let path = self.directory.join("settings.json");
        // 单独检查路径，避免把悬空链接或目录误认成首次安装。
        match fs::symlink_metadata(&path) {
            // 部分平台把“父路径已被文件占用”也报告成未找到，不能误触发迁移。
            Err(e) if e.kind() == ErrorKind::NotFound && !self.directory.is_file() => {
                return Ok(None);
            }
            Ok(meta) if meta.is_file() => (),
            _ => return Err("无法访问 settings.json，请检查文件类型和目录权限。".into()),
        }
        let mut bytes = Vec::new();
        let file = File::open(path).map_err(|_| "无法打开 settings.json，请检查读取权限。")?;
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "无法读取 settings.json，请检查文件。")?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("settings.json 过大，请备份并检查原文件。".into());
        }
        SettingsFile::decode(&bytes).map(Some)
    }

    /// 仅当磁盘仍等于上次确认的 `expected` 时，提交新快照 `settings`。
    ///
    /// 首次写入传 `None`。单独锁住固定文件，避免替换目标后其他进程锁到不同对象。
    /// 返回成功代表同步和替换均已完成，调用方这时才可推进比较基准。
    ///
    /// # Errors
    ///
    /// 锁忙、快照过期、原件无效或任何写入步骤失败均返回错误，不截断原文件。
    pub(crate) fn save(
        &self,
        expected: Option<Preferences>,
        settings: Preferences,
    ) -> Result<(), String> {
        fs::create_dir_all(&self.directory).map_err(|_| "无法创建设置目录，请检查权限。")?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.directory.join("settings.lock"))
            .map_err(|_| "无法打开设置锁，请检查目录权限。")?;
        lock.try_lock()
            .map_err(|_| "设置暂时无法锁定，请稍后重试。")?;
        if self.load()? != expected {
            return Err("设置已被其他窗口修改，请重新打开应用后再调整。".into());
        }

        let path = self.directory.join("settings.json");
        // 在可写目录中，重命名可能替换掉只读文件。尊重用户显式设置的只读标志。
        if expected.is_some() {
            let metadata = fs::metadata(&path).map_err(|_| "无法检查设置文件权限。")?;
            if metadata.permissions().readonly() {
                return Err("settings.json 为只读，请检查文件权限。".into());
            }
        }

        // 在目标目录创建临时文件，避免跨文件系统移动。错误路径由临时文件自动清理。
        let mut temp = NamedTempFile::new_in(&self.directory)
            .map_err(|_| "无法创建临时设置文件，请检查目录权限。")?;
        let file = SettingsFile {
            version: VERSION,
            settings,
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|_| "无法编码设置文件。")?;
        temp.write_all(&bytes)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|_| "无法写入设置文件，请检查磁盘空间。")?;
        temp.persist(path)
            .map_err(|_| "无法替换 settings.json，请检查写入权限。")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! 每个测试使用独立临时目录，避免触碰真实用户配置。
    use super::*;

    /// 构造与前端默认值相同的合法输入，供各异常场景局部修改。
    ///
    /// 前端出厂默认为跟随系统 + 简约白基础色板（`System` + `Default`）。
    fn sample() -> Preferences {
        Preferences {
            mode: Mode::System,
            palette: Palette::Default,
            contrast: false,
            size: TextSize::Normal,
            compact: false,
            strategy: StrategyChoice::Auto,
            auto_check: false,
            logging: true,
        }
    }

    /// 首次启动无副作用。新建后更换全部字段，重建存储对象仍能读到最新快照。
    #[test]
    fn survives_restart_and_replacement() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("配置");
        let store = SettingsStore::new(dir.clone());
        assert_eq!(store.load().unwrap(), None);
        assert!(!dir.exists());
        store.save(None, sample()).unwrap();
        let changed = Preferences {
            mode: Mode::Dark,
            palette: Palette::Sand,
            contrast: true,
            size: TextSize::Large,
            compact: true,
            strategy: StrategyChoice::Review,
            auto_check: true,
            logging: false,
        };
        store.save(Some(sample()), changed).unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("settings.json")).unwrap()).unwrap();
        assert_eq!(raw["version"], VERSION);
        assert_eq!(
            raw["settings"],
            serde_json::json!({
                "mode":"dark", "palette":"sand", "contrast":true,
                "size":"large", "compact":true, "strategy":"review", "autoCheck":true,
                "logging":false
            })
        );
        assert_eq!(SettingsStore::new(dir).load().unwrap(), Some(changed));
    }

    /// 当前版本下逐张切换全部八张色卡：每次保存后重开都能还原，文件版本始终为 VERSION。
    #[test]
    fn round_trips_all_palettes() {
        let root = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(root.path().into());
        let path = root.path().join("settings.json");
        let mut previous = Preferences {
            mode: Mode::Dark,
            palette: Palette::Indigo,
            auto_check: true,
            ..sample()
        };
        store.save(None, previous).unwrap();
        for name in [
            "default", "sepia", "green", "glass", "liquid", "sand", "pine", "indigo",
        ] {
            let palette = serde_json::from_value(serde_json::json!(name)).unwrap();
            let next = Preferences {
                palette,
                ..previous
            };
            store.save(Some(previous), next).unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved["version"], VERSION);
            assert_eq!(saved["settings"]["palette"], name);
            assert_eq!(
                SettingsStore::new(root.path().into()).load().unwrap(),
                Some(next)
            );
            previous = next;
        }
    }

    /// 旧版本、未知版本、损坏内容和过大文件都不能触发首次导入，也不能被修改操作覆盖。
    #[test]
    fn refuses_to_replace_unsupported_or_invalid_files() {
        let root = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(root.path().into());
        let path = root.path().join("settings.json");
        // 当前版本的完整合法快照，作为各类损坏变异的基底。
        let valid = serde_json::json!({"version": VERSION, "settings": sample()}).to_string();
        // 把当前版本号替换成指定旧版或未知版本；开发期不做迁移，必须一律拒绝。
        let with_version = |version: u32| {
            valid.replace(
                &format!("\"version\":{VERSION}"),
                &format!("\"version\":{version}"),
            )
        };
        for raw in [
            "{".to_string(),
            "{}".to_string(),
            " ".repeat(MAX_BYTES as usize + 1),
            with_version(1),
            with_version(2),
            with_version(3),
            with_version(99),
            // 非法枚举、类型错误、缺字段和未知字段在当前版本下按损坏拒绝。
            // json! 输出按键名字母序排列，autoCheck 是首个键，删字段需匹配尾逗号。
            valid.replace("\"system\"", "\"invalid\""),
            valid.replace("\"default\"", "\"custom.css\""),
            valid.replace("\"contrast\":false", "\"contrast\":0"),
            valid.replace("\"autoCheck\":false,", ""),
            valid.replace(",\"compact\":false", ""),
            valid.replace("\"compact\":false", "\"extra\":0,\"compact\":false"),
            valid.replace(",\"logging\":true", ""),
        ] {
            fs::write(&path, &raw).unwrap();
            assert!(store.load().is_err());
            assert!(store.save(None, sample()).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
    }

    /// 两个实例读到相同内容后，旧实例不能覆盖另一个实例先提交的结果。
    #[test]
    fn rejects_stale_and_busy_writers() {
        let root = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(root.path().into());
        store.save(None, sample()).unwrap();
        let changed = Preferences {
            mode: Mode::Light,
            ..sample()
        };
        assert!(store.save(None, changed).is_err());
        let lock = File::options()
            .write(true)
            .open(root.path().join("settings.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        assert!(store.save(Some(sample()), changed).is_err());
        drop(lock);
        store.save(Some(sample()), changed).unwrap();
        assert!(store.save(Some(sample()), sample()).is_err());
        assert_eq!(store.load().unwrap(), Some(changed));
    }

    /// 即使目录可写，也不能通过替换文件绕过用户设置的只读标志。
    #[test]
    fn respects_read_only_settings() {
        let root = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(root.path().into());
        store.save(None, sample()).unwrap();
        let path = root.path().join("settings.json");
        let original = fs::metadata(&path).unwrap().permissions();
        let mut read_only = original.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&path, read_only).unwrap();
        let changed = Preferences {
            compact: true,
            ..sample()
        };
        let result = store.save(Some(sample()), changed);
        // 先复原权限，确保 Windows 也能清理测试目录。
        fs::set_permissions(&path, original).unwrap();
        assert!(result.unwrap_err().contains("只读"));
        assert_eq!(store.load().unwrap(), Some(sample()));
    }

    /// 当配置目录已被普通文件占用，失败必须可见且原文件内容保持不变。
    #[test]
    fn does_not_truncate_a_file_blocking_the_directory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("occupied");
        fs::write(&path, b"keep").unwrap();
        let store = SettingsStore::new(path.clone());
        assert!(store.load().is_err());
        assert!(store.save(None, sample()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"keep");
    }
}
