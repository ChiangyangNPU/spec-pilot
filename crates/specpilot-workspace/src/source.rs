//! 在已选目录枚举可复制的 Rust 输入。调用者只能按当前快照编号发布。
use crate::{
    artifact,
    cargo::{relative, split_source, CargoLayout},
    documents::{read, replace},
    entry, Entry,
};
use serde::{Deserialize, Serialize};
use specpilot_core::limits::{PROJECT_FILES, PROJECT_LIMIT};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

/// 正文总预算超限的原因，数字与 [`PROJECT_LIMIT`] 的取值保持一致。
///
/// 返回 String 而不是 &'static str，因为上限集中在核心常量里定义，不在本处重复字面量。
pub(super) fn over_budget() -> String {
    format!("工程超过 {} MiB。", PROJECT_LIMIT / 1024 / 1024)
}

/// 单文件兼容旧交付 JSON，Cargo 使用显式版本键保存排序后的项目相对路径。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Source {
    /// 主入口原文，空串表示尚未建立。
    Single(String),
    /// 可复核的 Cargo 标准布局。
    Cargo {
        /// 键始终用正斜杠，值为 UTF-8 原文。
        cargo_v1: BTreeMap<String, String>,
    },
}

/// 仅接受可直接作为单个文件或目录名的跨平台片段。
pub(super) fn component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        && !matches!(
            name.to_ascii_lowercase().as_str(),
            "aux" | "nul" | "prn" | "con" | "conin" | "conout"
        )
        && !(name.len() == 4
            && ["COM", "LPT"]
                .iter()
                .any(|s| name.to_ascii_uppercase().starts_with(s))
            && name.as_bytes()[3].is_ascii_digit())
}

/// 从父目录向下枚举，读取前阻止重解析目录。空目录同样计入遍历预算。
///
/// 文件数与正文总量沿用 [`PROJECT_FILES`] 与 [`PROJECT_LIMIT`]，清单、源码和 vendor
/// 目录源共用同一份预算。
///
/// # Errors
/// 对超预算、特殊文件或路径歧义立即停止，不产生部分快照。
fn scan(
    root: &Path,
    dir: &str,
    files: &mut BTreeMap<String, String>,
    budget: &mut usize,
    remaining: &mut usize,
) -> Result<(), String> {
    if split_source(dir).is_none_or(|(_, path)| path.split('/').count() > 8)
        || entry(&root.join(dir)) != Entry::Directory
    {
        return Err("源码目录无效或层数超限。".into());
    }
    let mut seen = BTreeSet::new();
    for item in fs::read_dir(root.join(dir)).map_err(|_| "无法读取源码目录。")? {
        *budget = budget
            .checked_sub(1)
            .ok_or_else(|| format!("源码目录项超过 {}。", 2 * PROJECT_FILES))?;
        let child = item
            .map_err(|_| "无法读取源码项。")?
            .file_name()
            .into_string()
            .map_err(|_| "源码文件名无效。")?;
        if !seen.insert(child.to_ascii_lowercase()) {
            return Err("存在仅大小写不同的源码路径。".into());
        }
        let name = format!("{dir}/{child}");
        match entry(&root.join(&name)) {
            Entry::Directory
                if component(&child)
                    && !split_source(&name)
                        .is_some_and(|(_, path)| path.eq_ignore_ascii_case("src/bin")) =>
            {
                scan(root, &name, files, budget, remaining)?
            }
            Entry::File if child.strip_suffix(".rs").is_some_and(component) => {
                if files.len() >= PROJECT_FILES {
                    return Err(format!("工程超过 {PROJECT_FILES} 个文件。"));
                }
                let text = read(root, &name).map_err(|_| format!("无法安全读取 {name}。"))?;
                *remaining = remaining.checked_sub(text.len()).ok_or_else(over_budget)?;
                files.insert(name, text);
            }
            _ => return Err("源码目录仅支持普通 .rs 文件和模块目录，不支持 src/bin。".into()),
        }
    }
    Ok(())
}

impl Source {
    /// 从绝对根目录加载，清单存在时不允许回退到单文件。
    ///
    /// # Errors
    /// 路径不可信、清单不受支持、输入超限或缺少主入口均拒绝。
    pub fn load(root: &Path) -> Result<Self, String> {
        if !root.is_absolute() || entry(root) != Entry::Directory {
            return Err("工程目录无效。".into());
        }
        if entry(&root.join("Cargo.toml")) == Entry::Absent {
            return artifact(root, 8)
                .map(Self::Single)
                .map_err(|_| "无法安全读取 src/main.rs。".into());
        }
        let text = read(root, "Cargo.toml").map_err(|_| "无法安全读取 Cargo.toml。")?;
        let layout = CargoLayout::members(&text)?;
        let vendor = crate::vendor::Vendor::parse(&text)?;
        let mut remaining = PROJECT_LIMIT - text.len();
        let mut files = BTreeMap::from([("Cargo.toml".into(), text)]);
        let mut budget = 2 * PROJECT_FILES;
        for dir in &layout.packages {
            // 先检查中间目录，再读取成员清单。避免通过链接扩大根目录的读取范围。
            if !dir.is_empty() {
                let mut parent = root.to_owned();
                for part in dir.split('/') {
                    parent.push(part);
                    if entry(&parent) != Entry::Directory {
                        return Err("工作区成员目录无效。".into());
                    }
                }
                let key = relative(dir, "Cargo.toml");
                let body = read(root, &key).map_err(|_| format!("无法读取 {key}。"))?;
                remaining = remaining.checked_sub(body.len()).ok_or_else(over_budget)?;
                files.insert(key, body);
            }
            if ["build.rs", "examples", "benches"]
                .iter()
                .any(|name| entry(&root.join(relative(dir, name))) != Entry::Absent)
            {
                return Err("当前模板不支持 build.rs、examples 或 benches。".into());
            }
            for child in ["src", "tests"] {
                let path = relative(dir, child);
                if entry(&root.join(&path)) != Entry::Absent {
                    scan(root, &path, &mut files, &mut budget, &mut remaining)?
                }
            }
        }
        vendor.load(root, &mut files, &mut remaining)?;
        let source = Self::Cargo { cargo_v1: files };
        source.package()?;
        Ok(source)
    }

    /// 主入口始终排第一，其余路径有序，供展示、审批和摘要共用。
    pub fn entries(&self) -> Vec<(&str, &str)> {
        match self {
            Self::Single(body) => vec![("src/main.rs", body)],
            Self::Cargo { cargo_v1 } => {
                let mut entries: Vec<_> = cargo_v1
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                entries.sort_by_key(|(path, _)| {
                    !split_source(path).is_some_and(|(_, key)| key == "src/main.rs")
                });
                entries
            }
        }
    }

    /// 写入临时副本前重新校验反序列化快照，返回可用的 Cargo 包名或单文件标记。
    ///
    /// # Errors
    /// 无主入口、清单越界、含绝对路径或非模块路径均阻断。
    pub fn package(&self) -> Result<Option<String>, String> {
        let Self::Cargo { cargo_v1: files } = self else {
            return Ok(None);
        };
        if files.len() > PROJECT_FILES
            || files.values().map(String::len).sum::<usize>() > PROJECT_LIMIT
        {
            return Err(format!(
                "清单及源码超过 {PROJECT_FILES} 个文件或 {} MiB。",
                PROJECT_LIMIT / 1024 / 1024
            ));
        }
        CargoLayout::members(files.get("Cargo.toml").ok_or("缺少清单。")?)?
            .verify(files)
            .map(Some)
    }

    /// 已校验的快照只有在锁定外部依赖时才携带根锁文件。旧工作区可以合法使用 vendor 作为成员目录。
    pub fn vendored(&self) -> bool {
        matches!(self,Self::Cargo{cargo_v1} if cargo_v1.contains_key("Cargo.lock"))
    }

    /// 可编辑集合只包括本工程源码，依赖库和锁文件即使通过编号访问也为只读。
    pub fn editable(&self, name: &str) -> bool {
        name.ends_with(".rs") && !(self.vendored() && name.starts_with("vendor/"))
    }

    /// 仅对自有代码解析任务标注，第三方文件仍参与字节级版本及归档。
    pub fn project_entries(&self) -> Vec<(&str, &str)> {
        self.entries()
            .into_iter()
            .filter(|(name, _)| self.editable(name))
            .collect()
    }

    /// 按编号替换已发现的模块，不信任界面传入的路径。
    ///
    /// # Errors
    /// 目标为清单、输入漂移或落盘失败均不返回成功。
    pub fn publish(&self, root: &Path, index: usize, body: &str) -> Result<(), String> {
        self.package()?;
        let (name, old) = self
            .entries()
            .get(index)
            .copied()
            .filter(|(name, _)| self.editable(name))
            .ok_or("当前项目文件不可编辑。")?;
        replace(root, name, old, body).map_err(|_| "源码写入失败，请重新核对。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 成员数、文件数和目录项都超过旧上限的虚拟工作区照常加载：二十个成员、三百余个文件。
    #[test]
    fn large_workspace_is_loaded() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let members = (0..19)
            .map(|i| format!("\"crates/lib{i}\""))
            .collect::<Vec<_>>()
            .join(",");
        fs::create_dir_all(root.join("crates/app/src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            format!("[workspace]\nmembers = [\"crates/app\",{members}]\nresolver = \"2\"\n"),
        )
        .unwrap();
        fs::write(
            root.join("crates/app/Cargo.toml"),
            "[package]\nname='app'\nversion='0.1.0'\nedition='2021'\n\n[dependencies]\nlib0 = { path = \"../lib0\" }\n",
        )
        .unwrap();
        fs::write(root.join("crates/app/src/main.rs"), "fn main() {}").unwrap();
        for i in 0..19 {
            let dir = root.join(format!("crates/lib{i}/src"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                root.join(format!("crates/lib{i}/Cargo.toml")),
                format!("[package]\nname='lib{i}'\nversion='0.1.0'\nedition='2021'\n"),
            )
            .unwrap();
            let mut library = String::new();
            for m in 0..14 {
                library.push_str(&format!("pub mod m{m};\n"));
                fs::write(
                    dir.join(format!("m{m}.rs")),
                    "pub fn value() -> usize { 0 }",
                )
                .unwrap();
            }
            fs::write(dir.join("lib.rs"), library).unwrap();
        }
        let snapshot = Source::load(root).unwrap();
        assert_eq!(snapshot.package().unwrap().as_deref(), Some("app"));
        let Source::Cargo { cargo_v1 } = &snapshot else {
            panic!("应当加载为 Cargo 工作区");
        };
        assert!(cargo_v1.len() > 256, "{}", cargo_v1.len());
    }

    /// 超过旧 1 MiB 上限的模块照常载入，并按编号发布后读回；单文件与工程总预算共用 64 MiB。
    #[test]
    fn large_module_is_loaded_and_published() {
        const MIB: usize = 1024 * 1024;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname='big'\nversion='0.1.0'\nedition='2021'\n",
        )
        .unwrap();
        fs::write(root.join("src/main.rs"), "mod table;\nfn main() {}\n").unwrap();
        let table = format!("pub static TABLE: &str = \"{}\";\n", "x".repeat(2 * MIB));
        fs::write(root.join("src/table.rs"), &table).unwrap();
        let snapshot = Source::load(root).unwrap();
        let Source::Cargo { cargo_v1 } = &snapshot else {
            panic!("应当加载为 Cargo 工作区");
        };
        assert_eq!(cargo_v1.get("src/table.rs"), Some(&table));
        // 主入口排第一，其余路径有序，发布只认快照里的编号。
        let index = snapshot
            .entries()
            .iter()
            .position(|(name, _)| *name == "src/table.rs")
            .unwrap();
        let grown = format!("{table}// 追加\n");
        snapshot.publish(root, index, &grown).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("src/table.rs")).unwrap(),
            grown
        );
        // 单个文件仍受工程总预算约束：超出的文件按长度拒绝，不读入。稀疏文件免去写 64 MiB。
        fs::OpenOptions::new()
            .write(true)
            .open(root.join("src/table.rs"))
            .unwrap()
            .set_len(PROJECT_LIMIT as u64 + 1)
            .unwrap();
        assert!(Source::load(root).is_err());
    }

    /// 防止链接、任意依赖以及清单失效时悄悄走单文件模式。
    #[test]
    fn reject_incomplete_scope() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let config = "[package]\nname='echo'\nversion='0.1.0'\nedition='2021'\n";
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        for item in [
            "[dependencies]\nother='1'",
            "[workspace]",
            "build='setup.rs'",
            "[[bin]]\nname='bad'",
        ] {
            fs::write(root.join("Cargo.toml"), format!("{config}{item}")).unwrap();
            assert!(Source::load(root).is_err());
        }
        fs::write(root.join("Cargo.toml"), config).unwrap();
        let snapshot = Source::load(root).unwrap();
        assert!(snapshot.publish(root, 1, "覆盖清单").is_err());
        fs::write(root.join("build.rs"), "fn main() {}").unwrap();
        assert!(Source::load(root).is_err());
        #[cfg(unix)]
        {
            fs::remove_file(root.join("build.rs")).unwrap();
            std::os::unix::fs::symlink(root, root.join("src/linked")).unwrap();
            assert!(Source::load(root).is_err());
        }
    }
}
