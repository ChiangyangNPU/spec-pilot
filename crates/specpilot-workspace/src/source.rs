//! 在已选目录枚举可复制的 Rust 输入。调用者只能按当前快照编号发布。
use crate::{
    artifact,
    documents::{read, replace},
    entry, Entry,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

/// 一个快照最多包含清单和 127 个源码文件，正文总量限制为 4 MiB。
const MAX_BYTES: usize = 4 * 1024 * 1024;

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
fn component(name: &str) -> bool {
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

/// 检查清单能力边界。Cargo 自行验证版本、包名保留词等语义。
///
/// # Errors
/// 拒绝非标准目标、构建脚本、依赖、工作区和不支持的版次。
fn manifest(text: &str) -> Result<String, String> {
    let table = text
        .parse::<toml::Table>()
        .map_err(|_| "Cargo.toml 解析失败。")?;
    let package = table
        .get("package")
        .and_then(toml::Value::as_table)
        .ok_or("仅支持单包 CLI。")?;
    if table.iter().any(|(k, v)| {
        k != "package"
            && !(matches!(k.as_str(), "dependencies" | "dev-dependencies")
                && v.as_table().is_some_and(|t| t.is_empty()))
    }) || package.keys().any(|k| {
        !matches!(
            k.as_str(),
            "name"
                | "version"
                | "edition"
                | "authors"
                | "description"
                | "license"
                | "publish"
                | "rust-version"
                | "repository"
                | "keywords"
                | "categories"
                | "homepage"
                | "documentation"
        )
    }) || !matches!(
        package.get("edition").and_then(toml::Value::as_str),
        Some("2021" | "2024")
    ) {
        return Err("仅支持 Rust 2021 / 2024 无依赖、标准目标的 Cargo CLI，请检查清单。".into());
    }
    package
        .get("name")
        .and_then(toml::Value::as_str)
        .filter(|n| component(n) && !n.starts_with('-'))
        .map(str::to_owned)
        .ok_or("Cargo 包名无效。".into())
}

/// 从父目录向下枚举，读取前阻止重解析目录。空目录同样计入遍历预算。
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
    if dir.split('/').count() > 8 || entry(&root.join(dir)) != Entry::Directory {
        return Err("源码目录无效或层数超限。".into());
    }
    let mut seen = BTreeSet::new();
    for item in fs::read_dir(root.join(dir)).map_err(|_| "无法读取源码目录。")? {
        *budget = budget.checked_sub(1).ok_or("源码目录项超过 256。")?;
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
            Entry::Directory if component(&child) && !name.eq_ignore_ascii_case("src/bin") => {
                scan(root, &name, files, budget, remaining)?
            }
            Entry::File
                if child.strip_suffix(".rs").is_some_and(component) && files.len() < 128 =>
            {
                let text = read(root, &name).map_err(|_| format!("无法安全读取 {name}。"))?;
                *remaining = remaining
                    .checked_sub(text.len())
                    .ok_or("工程超过 4 MiB。")?;
                files.insert(name, text);
            }
            _ => {
                return Err(
                    "源码目录仅支持普通 .rs 文件和模块目录，最多 127 个文件，不支持 src/bin。"
                        .into(),
                )
            }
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
        if ["build.rs", "examples", "benches"]
            .iter()
            .any(|n| entry(&root.join(n)) != Entry::Absent)
        {
            return Err("当前模板不支持 build.rs、examples 或 benches。".into());
        }
        let text = read(root, "Cargo.toml").map_err(|_| "无法安全读取 Cargo.toml。")?;
        manifest(&text)?;
        let mut remaining = MAX_BYTES - text.len();
        let mut files = BTreeMap::from([("Cargo.toml".into(), text)]);
        let mut budget = 256;
        for dir in ["src", "tests"] {
            if entry(&root.join(dir)) != Entry::Absent {
                scan(root, dir, &mut files, &mut budget, &mut remaining)?
            }
        }
        if !files.contains_key("src/main.rs") {
            return Err("Cargo CLI 需要现有 src/main.rs。".into());
        }
        Ok(Self::Cargo { cargo_v1: files })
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
                entries.sort_by_key(|(path, _)| *path != "src/main.rs");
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
        if !files.contains_key("src/main.rs")
            || files.keys().any(|path| {
                if path == "Cargo.toml" {
                    return false;
                }
                let Some((dir, file)) = path.rsplit_once('/') else {
                    return true;
                };
                !matches!(dir.split('/').next(), Some("src" | "tests"))
                    || !dir.split('/').all(component)
                    || !file.strip_suffix(".rs").is_some_and(component)
            })
        {
            return Err("项目源码路径无效。".into());
        }
        manifest(files.get("Cargo.toml").ok_or("缺少清单。")?).map(Some)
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
            .filter(|(name, _)| name.ends_with(".rs"))
            .ok_or("当前项目文件不可编辑。")?;
        replace(root, name, old, body).map_err(|_| "源码写入失败，请重新核对。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
