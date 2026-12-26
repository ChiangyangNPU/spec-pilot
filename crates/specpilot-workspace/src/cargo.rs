//! 受限 Cargo 布局。解析显式成员和本地依赖，磁盘枚举与反序列化复核共用同一规则。
use crate::source::component;
use specpilot_core::limits::{FILE_LIMIT, MEMBER_LIMIT};
use std::collections::{BTreeMap, BTreeSet};

/// 按根目录相对路径保存所有包，不包含虚拟根本身。
pub(super) struct CargoLayout {
    /// 空串代表根包，其余目录已经过逐段语法核验。
    pub(super) packages: BTreeSet<String>,
}

/// 将已校验的成员目录和固定入口映射为快照键，统一使用正斜杠。
pub(super) fn relative(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// 从路径提取标准源码目录及其所属包。成员名不能使用 src、tests 等保留片段。
pub(super) fn split_source(path: &str) -> Option<(&str, &str)> {
    let mut start: usize = 0;
    for part in path.split('/') {
        if matches!(part, "src" | "tests") {
            return Some((&path[..start.saturating_sub(1)], &path[start..]));
        }
        start += part.len() + 1;
    }
    None
}

/// 解析单份清单，错误消息不返回项目正文。
///
/// # Errors
/// 非法 TOML 或不支持的顶层能力均拒绝。
fn parse(text: &str) -> Result<toml::Table, String> {
    let table = text
        .parse::<toml::Table>()
        .map_err(|_| "Cargo.toml 解析失败。")?;
    if table.keys().any(|key| {
        !matches!(
            key.as_str(),
            "package" | "workspace" | "dependencies" | "dev-dependencies"
        )
    }) {
        return Err("清单只支持标准包、显式工作区和本地依赖。".into());
    }
    Ok(table)
}

/// 校验标准库或 CLI 的包元数据，拒绝脚本、非标准目标及版次继承。
///
/// # Errors
/// 缺少明确版次、包名无效或声明其他能力时拒绝。
fn package_name(table: &toml::Table) -> Result<String, String> {
    let package = table
        .get("package")
        .and_then(toml::Value::as_table)
        .ok_or("成员缺少包定义。")?;
    if package.keys().any(|k| {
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
    }) || package.values().any(toml::Value::is_table)
        || !matches!(
            package.get("edition").and_then(toml::Value::as_str),
            Some("2021" | "2024")
        )
    {
        return Err("仅支持 Rust 2021 / 2024 标准包。".into());
    }
    package
        .get("name")
        .and_then(toml::Value::as_str)
        .filter(|n| component(n) && !n.starts_with('-'))
        .map(str::to_owned)
        .ok_or("Cargo 包名无效。".into())
}

impl CargoLayout {
    /// 在读取任何成员文件前取得有限目录集合，禁止保留名与大小写冲突。
    ///
    /// # Errors
    /// 缺少包和成员、路径越界、嵌套成员、通配符或非显式配置时拒绝。
    pub(super) fn members(text: &str) -> Result<Self, String> {
        let table = parse(text)?;
        let mut packages = BTreeSet::new();
        if table.contains_key("package") {
            packages.insert(String::new());
        } else if table.len() != 1 || !table.contains_key("workspace") {
            return Err("虚拟工作区只允许 workspace 表。".into());
        }
        if let Some(value) = table.get("workspace") {
            let workspace = value.as_table().ok_or("工作区定义无效。")?;
            if workspace
                .keys()
                .any(|k| !matches!(k.as_str(), "members" | "resolver"))
                || workspace
                    .get("resolver")
                    .is_some_and(|v| !matches!(v.as_str(), Some("2" | "3")))
            {
                return Err("工作区只支持显式成员和 resolver 2 / 3。".into());
            }
            let members = workspace
                .get("members")
                .and_then(toml::Value::as_array)
                .filter(|v| (1..=MEMBER_LIMIT).contains(&v.len()))
                .ok_or_else(|| format!("请显式列出 1 至 {MEMBER_LIMIT} 个工作区成员。"))?;
            let mut seen = BTreeSet::<String>::new();
            for item in members {
                let dir = item.as_str().ok_or("成员必须是相对目录。")?;
                let lower = dir.to_ascii_lowercase();
                if dir.split('/').count() > 4
                    || dir.split('/').any(|v| {
                        !component(v)
                            || matches!(
                                v.to_ascii_lowercase().as_str(),
                                "src" | "tests" | "target" | "cargo-home" | "examples" | "benches"
                            )
                    })
                    || seen.iter().any(|old| {
                        old.starts_with(&format!("{lower}/"))
                            || lower.starts_with(&format!("{old}/"))
                    })
                    || !seen.insert(lower)
                {
                    return Err("成员目录无效、重复或存在包含关系。".into());
                }
                packages.insert(dir.to_owned());
            }
        }
        Ok(Self { packages })
    }

    /// 将本地依赖限制为已枚举的包。只允许前导父目录跳转，不访问文件系统。
    ///
    /// # Errors
    /// 版本依赖、外部路径、未列举的目录或其他依赖配置一律拒绝。
    fn dependency(&self, dir: &str, value: &toml::Value) -> Result<String, String> {
        let path = value
            .as_table()
            .filter(|t| t.len() == 1)
            .and_then(|t| t.get("path"))
            .and_then(toml::Value::as_str)
            .ok_or("依赖只支持工作区内的 path。")?;
        let mut parts = dir.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>();
        let mut entered = false;
        for part in path.split('/') {
            match part {
                ".." if !entered => {
                    parts.pop().ok_or("依赖越出工作区。")?;
                }
                "." if !entered => {}
                name if component(name) => {
                    entered = true;
                    parts.push(name);
                }
                _ => return Err("依赖路径无效。".into()),
            }
        }
        let target = parts.join("/");
        if target == dir || !self.packages.contains(&target) {
            return Err("依赖必须指向其他已列举成员。".into());
        }
        Ok(target)
    }

    /// 校验每个包、依赖名和源文件集合，返回唯一 CLI 的包名。
    ///
    /// # Errors
    /// 缺少清单、越界快照、重复包、依赖目标不符或主入口不唯一均拒绝。
    pub(super) fn verify(&self, files: &BTreeMap<String, String>) -> Result<String, String> {
        let vendor = crate::vendor::Vendor::parse(files.get("Cargo.toml").ok_or("缺少清单。")?)?;
        let dependencies = vendor.verify(files)?;
        let mut names = BTreeSet::new();
        let mut cli = None;
        let mut manifests = BTreeSet::from(["Cargo.toml".to_owned()]);
        let mut deps = Vec::new();
        let mut libs = BTreeMap::new();
        for dir in &self.packages {
            let key = relative(dir, "Cargo.toml");
            let table = parse(files.get(&key).ok_or("缺少成员清单。")?)?;
            manifests.insert(key);
            let name = package_name(&table)?;
            if (!dir.is_empty() && table.contains_key("workspace"))
                || !names.insert(name.to_ascii_lowercase())
            {
                return Err("包名重复或存在嵌套工作区。".into());
            }
            let library = files.contains_key(&relative(dir, "src/lib.rs"));
            if library {
                libs.insert(dir.clone(), name.clone());
            }
            if files.contains_key(&relative(dir, "src/main.rs")) {
                if cli.replace(name).is_some() {
                    return Err("仅支持一个 CLI 入口。".into());
                }
            } else if !library {
                return Err("每个成员应有 src/lib.rs 或 src/main.rs。".into());
            }
            for kind in ["dependencies", "dev-dependencies"] {
                if let Some(values) = table.get(kind) {
                    for (dep, value) in values.as_table().ok_or("依赖表无效。")? {
                        if kind == "dependencies" && dir.is_empty() && vendor.contains(dep) {
                            continue;
                        }
                        deps.push((dep.clone(), self.dependency(dir, value)?));
                    }
                }
            }
        }
        if deps.iter().any(|(name, path)| libs.get(path) != Some(name)) {
            return Err("本地依赖需指向同名库成员。".into());
        }
        let mut seen = BTreeSet::new();
        for (path, body) in files {
            if !seen.insert(path.to_ascii_lowercase())
                || body.is_empty()
                || body.len() > FILE_LIMIT as usize
            {
                return Err("快照文件重复、为空或超限。".into());
            }
            if manifests.contains(path) || dependencies.contains(path) {
                continue;
            }
            let (owner, src) = split_source(path).ok_or("无效源码路径。")?;
            let (parent, file) = src.rsplit_once('/').ok_or("无效源码名称。")?;
            if !self.packages.contains(owner)
                || !parent.split('/').all(component)
                || parent.split('/').count() > 8
                || src.to_ascii_lowercase().starts_with("src/bin/")
                || !file.strip_suffix(".rs").is_some_and(component)
            {
                return Err("源码不在受控成员内。".into());
            }
        }
        cli.ok_or("需要唯一的 src/main.rs。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Source;
    use std::fs;

    /// 非虚拟工作区允许根包依赖显式本地库，越界、隐式目标和第二个主入口均拒绝。
    #[test]
    fn local_packages_only() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("crates/util/src")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("crates/util/src/lib.rs"), "pub fn run() {}").unwrap();
        let member = "[package]\nname='util'\nedition='2021'";
        fs::write(root.join("crates/util/Cargo.toml"), member).unwrap();
        let manifest="[package]\nname='cli'\nedition='2021'\n[workspace]\nmembers=['crates/util']\n[dependencies]\nutil={path='crates/util'}";
        fs::write(root.join("Cargo.toml"), manifest).unwrap();
        assert_eq!(
            Source::load(root).unwrap().package().unwrap().unwrap(),
            "cli"
        );
        for invalid in [
            manifest.replace("path='crates/util'", "path='../util'"),
            manifest.replace("path='crates/util'", "path='/tmp/util'"),
            manifest.replace("path='crates/util'", "version='1'"),
            manifest.replace("path='crates/util'", "path='crates/other'"),
            manifest.replace("members=['crates/util']", "members=['crates/*']"),
            manifest.replace("util={", "alias={"),
        ] {
            fs::write(root.join("Cargo.toml"), invalid).unwrap();
            assert!(Source::load(root).is_err())
        }
        fs::write(root.join("Cargo.toml"), manifest).unwrap();
        for path in ["crates/util/build.rs", "crates/util/src/main.rs"] {
            fs::write(root.join(path), "fn main() {}").unwrap();
            assert!(Source::load(root).is_err());
            fs::remove_file(root.join(path)).unwrap();
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("crates"), root.join("alias")).unwrap();
            fs::write(
                root.join("Cargo.toml"),
                manifest.replace("crates/", "alias/"),
            )
            .unwrap();
            assert!(Source::load(root).is_err());
        }
    }

    /// 即使直接构造归档内容也必须验证所有源文件均归属清单列出的包。
    #[test]
    fn reject_unlisted_file() {
        let files = BTreeMap::from([
            (
                "Cargo.toml".into(),
                "[package]\nname='tool'\nedition='2021'".into(),
            ),
            ("src/main.rs".into(), "fn main(){}".into()),
            ("other/src/lib.rs".into(), "pub fn run(){}".into()),
        ]);
        assert!(Source::Cargo { cargo_v1: files }.package().is_err())
    }
}
