//! 已锁定的单包 crates.io 库。只读取校验表列出的普通文件，归档还原也须通过相同内容核对。
use crate::{
    documents::read,
    entry,
    source::{component, over_budget},
    Entry,
};
use sha2::{Digest, Sha256};
use specpilot_core::limits::{DEPENDENCY_LIMIT, PROJECT_FILES};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Cargo 生成的校验清单。包摘要核对锁文件，文件摘要核对实际复制的原始字节。
#[derive(serde::Deserialize)]
struct Checksums {
    /// crates.io 包摘要。
    package: String,
    /// 相对于库根的各项内容摘要。
    files: BTreeMap<String, String>,
}

/// 根包已固定的直接依赖。空集合沿用原本无依赖或工作区内依赖模式。
pub(super) struct Vendor {
    /// 精确包名与版本，不解析任何外部来源。
    packages: BTreeMap<String, String>,
}

/// 仅允许跨平台可复制的相对路径，拒绝设备名、空路径和目录逃逸。
fn safe(name: &str) -> bool {
    name.len() <= 180
        && name.split('/').count() <= 10
        && name.split('/').all(|part| {
            let stem = part.split('.').next().unwrap_or_default();
            part.len() <= 80
                && !matches!(part, "." | ".." | "")
                && !part.ends_with('.')
                && (stem.is_empty() || component(stem))
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
        })
}

/// 只解析固定目录内的校验表。自行构造的归档也不能引入额外路径。
///
/// # Errors
/// 危险路径、空清单、超量和非法 JSON 均拒绝。
fn manifest(text: &str) -> Result<Checksums, String> {
    let checks: Checksums = serde_json::from_str(text).map_err(|_| "vendor 校验表无效。")?;
    if checks.files.len() > PROJECT_FILES
        || !checks.files.contains_key("Cargo.toml")
        || !checks.files.contains_key("src/lib.rs")
        || checks.files.keys().any(|key| {
            !safe(key) || key == ".cargo-checksum.json" || key.eq_ignore_ascii_case("build.rs")
        })
    {
        return Err("vendor 仅支持标准库入口和有界的普通相对文件，不支持构建脚本。".into());
    }
    Ok(checks)
}

/// 拒绝任何构建脚本、过程宏、非标准入口和显式编译依赖。开发目标不会作为工作区成员执行。
///
/// # Errors
/// 锁定包与清单身份不同，或声明了超出当前受控范围的构建能力时拒绝。
fn library(text: &str, name: &str, version: &str) -> Result<(), String> {
    let table = text
        .parse::<toml::Table>()
        .map_err(|_| "vendor 库清单无法解析。")?;
    let package = table
        .get("package")
        .and_then(|v| v.as_table())
        .ok_or("缺少库包元数据。")?;
    let lib = table.get("lib").and_then(|v| v.as_table());
    let invalid = package.get("name").and_then(|v| v.as_str()) != Some(name)
        || package.get("version").and_then(|v| v.as_str()) != Some(version)
        || package
            .get("build")
            .is_some_and(|v| v.as_bool() != Some(false))
        || package.contains_key("links")
        || package.contains_key("workspace")
        || lib.is_some_and(|t| {
            t.get("path")
                .is_some_and(|v| v.as_str() != Some("src/lib.rs"))
                || t.keys().any(|key| {
                    !matches!(
                        key.as_str(),
                        "name" | "path" | "doc" | "doctest" | "test" | "bench"
                    )
                })
        })
        || table.keys().any(|key| {
            !matches!(
                key.as_str(),
                "package"
                    | "lib"
                    | "test"
                    | "bench"
                    | "example"
                    | "features"
                    | "dependencies"
                    | "dev-dependencies"
                    | "target"
                    | "lints"
                    | "badges"
            )
        })
        || table.get("dependencies").is_some_and(|v| {
            v.as_table().is_none_or(|deps| {
                deps.values().any(|dep| {
                    dep.get("optional").and_then(|v| v.as_bool()) != Some(true)
                        || dep.get("path").is_some()
                        || dep.get("git").is_some()
                })
            })
        })
        || table.get("target").is_some_and(|v| {
            v.as_table().is_none_or(|targets| {
                targets.values().any(|target| {
                    target
                        .as_table()
                        .is_none_or(|t| t.keys().any(|key| key != "dev-dependencies"))
                })
            })
        });
    if invalid {
        return Err(
            "vendor 库须为同名同版本的普通 Rust 库，不支持构建脚本、过程宏或传递依赖。".into(),
        );
    }
    Ok(())
}

/// 读取前逐级检查父目录，再沿用正式工程的普通文件与长度校验。
///
/// # Errors
/// 材料缺失、链接、非 UTF-8、超过清单数量或工程字节预算时中止。
fn include(
    root: &Path,
    path: &str,
    files: &mut BTreeMap<String, String>,
    remaining: &mut usize,
) -> Result<(), String> {
    let mut parent = root.to_owned();
    if let Some((directory, _)) = path.rsplit_once('/') {
        for part in directory.split('/') {
            parent.push(part);
            if entry(&parent) != Entry::Directory {
                return Err(
                    "缺少普通 vendor 目录，请在可信环境执行 cargo vendor --locked vendor。".into(),
                );
            }
        }
    }
    let raw=read(root,path).map_err(|_|format!("缺少或无法读取 {path}，请先准备 Cargo.lock 并在可信环境执行 cargo vendor --locked vendor。"))?;
    *remaining = remaining.checked_sub(raw.len()).ok_or_else(over_budget)?;
    if files.len() >= PROJECT_FILES || files.insert(path.into(), raw).is_some() {
        return Err(format!(
            "含依赖的工程超过 {PROJECT_FILES} 个文件，或路径重复。"
        ));
    }
    Ok(())
}

impl Vendor {
    /// 从单包清单识别精确版本的独立库。其他声明继续交由原有本地依赖规则验证。
    ///
    /// # Errors
    /// 版本范围、保留名称、过多依赖或混用工作区时拒绝。
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let table = text
            .parse::<toml::Table>()
            .map_err(|_| "Cargo.toml 解析失败。")?;
        let mut packages = BTreeMap::new();
        if let Some(deps) = table.get("dependencies").and_then(|v| v.as_table()) {
            for (name, value) in deps {
                let Some(spec) = value.as_str() else { continue };
                let version = spec
                    .strip_prefix('=')
                    .and_then(|v| semver::Version::parse(v).ok())
                    .filter(|v| v.build.is_empty() && v.pre.is_empty())
                    .ok_or("外部库请使用精确版本，例如 itoa = \"=1.0.18\"。")?;
                if !component(name)
                    || name.starts_with('-')
                    || table.contains_key("workspace")
                    || packages.len() >= DEPENDENCY_LIMIT
                {
                    return Err(format!(
                        "外部库目前限单包，至多 {DEPENDENCY_LIMIT} 个直接依赖。"
                    ));
                }
                packages.insert(name.clone(), version.to_string());
            }
        }
        Ok(Self { packages })
    }

    /// 判断清单中的依赖是否由锁文件和目录源负责。
    pub(super) fn contains(&self, name: &str) -> bool {
        self.packages.contains_key(name)
    }

    /// 在现有快照中加入锁文件和逐项核对所需的全部材料。忽略校验表以外的文件。
    ///
    /// # Errors
    /// 任何读取失败均丢弃整个快照，不从机器缓存补齐。
    pub(super) fn load(
        &self,
        root: &Path,
        files: &mut BTreeMap<String, String>,
        remaining: &mut usize,
    ) -> Result<(), String> {
        if self.packages.is_empty() {
            return Ok(());
        }
        include(root, "Cargo.lock", files, remaining)?;
        for name in self.packages.keys() {
            let key = format!("vendor/{name}/.cargo-checksum.json");
            include(root, &key, files, remaining)?;
            for path in manifest(&files[&key])?.files.keys() {
                include(root, &format!("vendor/{name}/{path}"), files, remaining)?;
            }
        }
        Ok(())
    }

    /// 返回严格匹配的锁和依赖路径集合，剩余条目必须继续通过工程源码路径校验。
    ///
    /// # Errors
    /// 锁图有传递依赖、摘要不符、漏文件或库能力越界时阻止编译和复用。
    pub(super) fn verify(
        &self,
        files: &BTreeMap<String, String>,
    ) -> Result<BTreeSet<String>, String> {
        let mut paths = BTreeSet::new();
        if self.packages.is_empty() {
            return Ok(paths);
        }
        let lock = files
            .get("Cargo.lock")
            .ok_or("需要已审核的 Cargo.lock。")?
            .parse::<toml::Table>()
            .map_err(|_| "Cargo.lock 无效。")?;
        if !matches!(
            lock.get("version").and_then(|v| v.as_integer()),
            Some(3 | 4)
        ) {
            return Err("仅支持 Cargo.lock v3 或 v4。".into());
        }
        let locked = lock
            .get("package")
            .and_then(|v| v.as_array())
            .filter(|p| p.len() == self.packages.len() + 1)
            .ok_or("锁文件需仅包含根包和直接依赖。")?;
        paths.insert("Cargo.lock".into());
        for (name, version) in &self.packages {
            let key = format!("vendor/{name}/.cargo-checksum.json");
            let checks = manifest(files.get(&key).ok_or("缺少 vendor 校验表。")?)?;
            paths.insert(key);
            if checks.package.len() != 64
                || !checks.package.bytes().all(|c| c.is_ascii_hexdigit())
                || !locked.iter().any(|pkg| {
                    pkg.get("name").and_then(|v| v.as_str()) == Some(name)
                        && pkg.get("version").and_then(|v| v.as_str()) == Some(version)
                        && pkg.get("source").and_then(|v| v.as_str())
                            == Some("registry+https://github.com/rust-lang/crates.io-index")
                        && pkg.get("checksum").and_then(|v| v.as_str()) == Some(&checks.package)
                        && pkg.get("dependencies").is_none()
                })
            {
                return Err("库的来源、版本、包摘要或依赖范围与 Cargo.lock 不一致。".into());
            }
            for (path, hash) in checks.files {
                let key = format!("vendor/{name}/{path}");
                let raw = files.get(&key).ok_or("缺少已登记的依赖文件。")?;
                if format!("{:x}", Sha256::digest(raw.as_bytes())) != hash {
                    return Err(format!("{key} 与 vendor 摘要不符，请重新核对来源。"));
                }
                if path == "Cargo.toml" {
                    library(raw, name, version)?
                }
                paths.insert(key);
            }
        }
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 清单即使来自历史归档，也不允许越界目录、保留设备、脚本和非标准库入口。
    #[test]
    fn strict_vendor_paths_and_library() {
        for path in [
            "../file",
            "/private",
            "a//b",
            "src\\lib.rs",
            "NUL.txt",
            "aux",
            "file.",
            "a:stream",
        ] {
            assert!(!safe(path), "{path}");
        }
        for path in [
            "src/lib.rs",
            ".github/workflows/ci.yml",
            ".cargo_vcs_info.json",
            "LICENSE-APACHE",
        ] {
            assert!(safe(path), "{path}");
        }
        let meta = "[package]\nname='example'\nversion='1.0.0'\n";
        assert!(library(meta, "example", "1.0.0").is_ok());
        for extra in [
            "build='tool.rs'",
            "[lib]\nproc-macro=true",
            "[lib]\npath='../lib.rs'",
            "[build-dependencies]\nhelper='1'",
            "[dependencies]\nhelper='1'",
        ] {
            assert!(library(&format!("{meta}{extra}"), "example", "1.0.0").is_err());
        }
        let data = serde_json::json!({"package":"abc","files":{"src/lib.rs":"x","Cargo.toml":"y","build.rs":"z"}});
        assert!(manifest(&data.to_string()).is_err());
    }
}
