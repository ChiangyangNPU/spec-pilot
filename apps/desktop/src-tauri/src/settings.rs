//! 桌面个人偏好的文件契约与读写协议。
//!
//! 目录由 Tauri 命令层解析，测试可传入临时目录。只允许读写八项个人偏好，
//! 不接收前端提供的路径。持锁比较旧值后才替换文件，避免旧窗口覆盖新数据。

use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use tempfile::NamedTempFile;

/// 文件格式独立于应用版本。调整字段或合法值时需考虑已有客户端。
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
    /// 旧版本在内存补齐新增字段，下一次主动保存再升级为当前版本。
    ///
    /// 迁移脉络：v1 补入默认关闭的启动检查选项 `autoCheck`；v3 及更早补入默认开启的
    /// 诊断日志开关 `logging`（v4 引入）。v2 保留原值。
    ///
    /// # Errors
    ///
    /// 未知版本、伪装成旧版本的新增字段、缺字段或错误类型均拒绝，保留原件。
    fn decode(bytes: &[u8]) -> Result<Preferences, String> {
        const INVALID: &str = "settings.json 格式不兼容或已损坏，请备份并检查原文件。";
        let mut doc: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        let version = match doc["version"].as_u64() {
            Some(version) => version,
            None => return Err(INVALID.into()),
        };
        match version {
            1 => {
                let fields = doc["settings"].as_object_mut().ok_or(INVALID)?;
                if fields.contains_key("autoCheck") {
                    return Err(INVALID.into());
                }
                fields.insert("autoCheck".into(), false.into());
            }
            2 | 3 => {}
            version if version == u64::from(VERSION) => {}
            _ => return Err("不支持此设置版本，请使用匹配版本的应用打开。".into()),
        }
        // logging 为 v4 新增；v1/v2/v3 缺省时按“默认开启”补齐，已显式配置则尊重原值。
        if (1..VERSION as u64).contains(&version) {
            let fields = doc["settings"].as_object_mut().ok_or(INVALID)?;
            if !fields.contains_key("logging") {
                fields.insert("logging".into(), true.into());
            }
        }
        let file: Self = serde_json::from_value(doc).map_err(|_| INVALID)?;
        // 旧版本色板必须是该版本已存在的枚举，避免“新版扩展枚举让原本损坏的旧档突然有效”。
        // v1/v2 只有松石/靛蓝/暖砂三色；v3 起加入简约白基础板（default）与 TMD 扩展色卡，
        // 因此 v3 文件中的 default 必须正常迁移（例如旧版手动选过简约白的用户）。
        if file.version < 3
            && !matches!(
                file.settings.palette,
                Palette::Pine | Palette::Indigo | Palette::Sand
            )
        {
            return Err(INVALID.into());
        }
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

    /// 读取旧版不写盘、不启动联网。用户明确保存时才生成当前版本文件。
    #[test]
    fn migrates_v1_only_on_explicit_save() {
        let root = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(root.path().into());
        let path = root.path().join("settings.json");
        // 真实 v1 文件只可能使用 v1 时代的松石色板；sample 默认已是 v3 引入的 default，
        // 这里显式钉回 Pine，保证迁移快照是合法 v1 形状。
        let old = Preferences {
            mode: Mode::Dark,
            palette: Palette::Pine,
            ..sample()
        };
        let mut doc = serde_json::json!({"version":1, "settings":old});
        assert!(SettingsFile::decode(doc.to_string().as_bytes()).is_err());
        // 真实 v1 文件既没有 autoCheck 也没有 logging，两个新增字段都由迁移补齐。
        doc["settings"].as_object_mut().unwrap().remove("autoCheck");
        doc["settings"].as_object_mut().unwrap().remove("logging");
        fs::write(&path, doc.to_string()).unwrap();
        assert_eq!(store.load().unwrap(), Some(old));
        assert_eq!(fs::read_to_string(&path).unwrap(), doc.to_string());
        let new = Preferences {
            auto_check: true,
            ..old
        };
        store.save(Some(old), new).unwrap();
        assert_eq!(store.load().unwrap(), Some(new));
    }

    /// v2 读取保留原件与现有偏好。每次主题变更通过同一比较基准写入，重开可还原。
    #[test]
    fn upgrades_v2_and_round_trips_all_themes() {
        let root = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(root.path().into());
        let path = root.path().join("settings.json");
        let mut previous = Preferences {
            mode: Mode::Dark,
            palette: Palette::Indigo,
            auto_check: true,
            ..sample()
        };
        let raw = serde_json::json!({"version": 2, "settings": previous}).to_string();
        fs::write(&path, &raw).unwrap();
        assert_eq!(store.load().unwrap(), Some(previous));
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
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

    /// v3 旧文件没有 logging 字段：读取时内存补默认开启且不改写原文件；
    /// 显式 `logging:false` 的旧文件必须被尊重，不能被迁移强制打开。
    #[test]
    fn migrates_v3_logging_without_rewrite() {
        let root = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(root.path().into());
        let path = root.path().join("settings.json");

        // 构造真实 v3 形状：从当前 sample 序列化后移除 logging，再把版本钉为 3。
        // sample 使用 default 简约白基础板，因此本用例同时锁定“v3 + default 不得被旧档色板守卫误拒”。
        let mut doc = serde_json::json!({"version": 3, "settings": sample()});
        doc["settings"].as_object_mut().unwrap().remove("logging");
        let raw = doc.to_string();
        fs::write(&path, &raw).unwrap();
        let migrated = store.load().unwrap().expect("v3 file should load");
        assert!(migrated.logging, "missing logging must default to enabled");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            raw,
            "load must not rewrite"
        );

        // 用户曾显式关闭日志：迁移不得覆盖该选择。
        let mut disabled = doc.clone();
        disabled["settings"]
            .as_object_mut()
            .unwrap()
            .insert("logging".into(), false.into());
        fs::write(&path, disabled.to_string()).unwrap();
        assert!(!store.load().unwrap().unwrap().logging);
    }

    /// 未知版本、损坏内容和过大文件都不能触发首次导入，也不能被修改操作覆盖。
    #[test]
    fn refuses_to_replace_unsupported_or_invalid_files() {
        let root = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(root.path().into());
        let path = root.path().join("settings.json");
        // 合法 v2 基底：v2 只接受松石/靛蓝/暖砂，故显式使用 Pine，与出厂默认无关。
        let valid = serde_json::json!({
            "version":2,
            "settings": Preferences { palette: Palette::Pine, ..sample() }
        })
        .to_string();
        // 当前版本的完整合法快照，用于构造“当前版本缺新字段”等变异。
        let current = serde_json::json!({"version":VERSION, "settings":sample()}).to_string();
        for raw in [
            "{".to_string(),
            "{}".to_string(),
            " ".repeat(MAX_BYTES as usize + 1),
            valid.replace("\"version\":2", "\"version\":99"),
            // v2 旧档出现 v3 才引入的简约白基础板或玻璃扩展色板，均按损坏拒绝。
            valid.replace("\"pine\"", "\"default\""),
            valid.replace("\"pine\"", "\"liquid\""),
            valid
                .replace("\"version\":2", "\"version\":3")
                .replace("\"pine\"", "\"custom.css\""),
            valid.replace("\"autoCheck\":false,", ""),
            valid.replace("\"system\"", "\"invalid\""),
            valid.replace("\"contrast\":false", "\"contrast\":0"),
            valid.replace("\"compact\":false,", ""),
            valid.replace("\"compact\":false", "\"extra\":0,\"compact\":false"),
            // 当前版本缺少 logging 不属于可迁移旧档，必须按缺字段拒绝。
            current.replace(",\"logging\":true", ""),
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
