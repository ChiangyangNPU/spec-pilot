//! 读写白名单内的契约材料。只按编译时白名单读取，拒绝链接、特殊文件和过大输入。
use crate::{entry, Entry};
use specpilot_contracts::{Documents, FILES};
// 单文件预算与工程总预算共用同一常量：读到第一个超额字节即丢弃整份正文。
use specpilot_core::limits::FILE_LIMIT as LIMIT;
use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

/// 从已选普通目录取得固定名称的快照。空缺或无法安全读取时按缺失材料处理。
pub fn documents(root: &Path) -> Documents {
    if !root.is_absolute() || entry(root) != Entry::Directory {
        return Documents::default();
    }
    Documents(FILES.map(|name| read(root, name).unwrap_or_default()))
}

/// 读取前后核对路径和长度，一份文件不完整时不能认可局部内容。
///
/// # Errors
/// 非普通路径、重解析点、大小超限、文件变化和非法 UTF-8 均拒绝。
pub(super) fn read(root: &Path, name: &str) -> io::Result<String> {
    let path = root.join(name);
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if entry(dir) != Entry::Directory
        || entry(&path) != Entry::File
        || !path.canonicalize()?.starts_with(root.canonicalize()?)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT 防止末级路径在检查后变成链接。
        options.custom_flags(0x00200000);
    }
    let file = options.open(&path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    let after = fs::symlink_metadata(&path)?;
    if text.len() as u64 != meta.len()
        || after.len() != meta.len()
        || after.modified()? != meta.modified()?
        || entry(dir) != Entry::Directory
        || entry(&path) != Entry::File
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text)
}

/// 读取需求基线。尚未建立时返回空串，其他失败不能当作新文件。
///
/// # Errors
/// 非本地普通目录、链接、不可读和异常文件拒绝作为编辑基线。
pub fn requirement(root: &Path) -> io::Result<String> {
    artifact(root, 1)
}

/// 只按白名单编号解析文件。8 表示主源码，其他编号对应文档契约。
///
/// # Errors
/// 未知编号、危险入口或不完整文件一律拒绝。
pub fn artifact(root: &Path, index: usize) -> io::Result<String> {
    let name = artifact_name(index)?;
    if !root.is_absolute() || entry(root) != Entry::Directory {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    match entry(
        root.join(name)
            .parent()
            .ok_or(io::ErrorKind::InvalidInput)?,
    ) {
        Entry::Absent => Ok(String::new()),
        Entry::Directory if entry(&root.join(name)) == Entry::Absent => Ok(String::new()),
        Entry::Directory => read(root, name),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// 只发布指定的需求文件。首次创建禁止覆盖，替换已有文件前再次比较完整基线。
///
/// # Errors
/// 目录异常、原文变化、输入过大、同步和原子替换失败均返回错误。
pub fn publish_requirement(root: &Path, previous: &str, body: &str) -> io::Result<()> {
    publish(root, 1, previous, body)
}

/// 编译时固定的文件映射，不解析前端路径。
///
/// # Errors
/// 不在模板内的编号没有可写目标。
fn artifact_name(index: usize) -> io::Result<&'static str> {
    if index == 8 {
        return Ok("src/main.rs");
    }
    FILES
        .get(index)
        .copied()
        .ok_or(io::ErrorKind::InvalidInput.into())
}

/// 将指定编号的文本发布到受控的项目入口，用户意图在上层按阶段检查。
///
/// # Errors
/// 原文变化、权限、目录或原子替换失败均拒绝。
pub fn publish(root: &Path, index: usize, previous: &str, body: &str) -> io::Result<()> {
    let name = artifact_name(index)?;
    replace(root, name, previous, body)
}

/// 只对宿主已核准的路径写入，逐层检查父目录，复核完整基线。
///
/// # Errors
/// 链接、目录失效、内容变化或写盘失败均退出。
pub(super) fn replace(root: &Path, name: &str, previous: &str, body: &str) -> io::Result<()> {
    if body.trim().is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    install(root, name, previous, body)
}

/// 仅在已核对的普通文件上恢复旧内容，首次创建时撤销新增文件。
///
/// # Errors
/// 恢复目标不在固定白名单、正文不符或文件系统失败时保留现场。
pub fn restore(
    root: &Path,
    source: &crate::Source,
    index: usize,
    current: &str,
    original: &str,
) -> io::Result<()> {
    let name = if index < 8 {
        artifact_name(index)?
    } else {
        source.package().map_err(|_| io::ErrorKind::InvalidData)?;
        source
            .entries()
            .get(index - 8)
            .copied()
            .filter(|(name, _)| source.editable(name))
            .ok_or(io::ErrorKind::InvalidInput)?
            .0
    };
    if original.is_empty() {
        if index > 8
            || (index == 8 && !matches!(source, crate::Source::Single(_)))
            || current.is_empty()
            || read(root, name)? != current
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        return fs::remove_file(root.join(name));
    }
    install(root, name, current, original)
}

/// 复核旧值并同步临时文件。允许恢复历史上只有空白字符的原文。
///
/// # Errors
/// 目标异常、正文超限、外部漂移或持久化失败时拒绝替换。
fn install(root: &Path, name: &str, previous: &str, body: &str) -> io::Result<()> {
    use std::io::Write;
    // 已有模块从快照取名，不允许重建丢失的父目录。
    let baseline = || -> io::Result<String> {
        let path = root.join(name);
        if !root.is_absolute() || entry(root) != Entry::Directory {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        for parent in path.ancestors().skip(1).take_while(|p| *p != root) {
            if entry(parent) != Entry::Directory
                && !(previous.is_empty() && entry(parent) == Entry::Absent)
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        if entry(&path) == Entry::Absent {
            Ok(String::new())
        } else {
            read(root, name)
        }
    };
    if body.is_empty() || body.len() as u64 > LIMIT || baseline()? != previous {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let path = root.join(name);
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if entry(dir) == Entry::Absent {
        fs::create_dir(dir)?
    }
    if entry(dir) != Entry::Directory {
        return Err(io::ErrorKind::InvalidData.into());
    }

    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(body.as_bytes())?;
    if !previous.is_empty() {
        let permissions = fs::symlink_metadata(&path)?.permissions();
        if permissions.readonly() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        file.as_file().set_permissions(permissions)?;
    }
    file.as_file().sync_all()?;
    if baseline()? != previous {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    if previous.is_empty() {
        file.persist_noclobber(path)?;
    } else {
        file.persist(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 超限、无效 UTF-8、链接与缺项不产生可用契约正文。
    #[test]
    fn bound_material() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("docs")).unwrap();
        fs::write(root.join(FILES[1]), "需求").unwrap();
        fs::write(root.join(FILES[2]), [255]).unwrap();
        // 超过单文件上限的文件只按长度拒绝，无需读入：用稀疏文件表示，不真的写 64 MiB。
        fs::File::create(root.join(FILES[3]))
            .unwrap()
            .set_len(LIMIT + 1)
            .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join(FILES[1]), root.join(FILES[4])).unwrap();
        let d = documents(root);
        assert_eq!(d.0[1], "需求");
        assert!(d.0[2..].iter().all(String::is_empty));
    }

    /// 单文件上限与工程总预算一致。旧的 1 MiB 会把三 MiB 的文档和主入口当作缺失，现在
    /// 整份读回并按编号发布；超过上限的正文在写盘前被拒。
    #[test]
    fn large_file_is_read_and_published() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("docs")).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        let body = "长".repeat(1024 * 1024);
        let main = format!("fn main() {{ /*{body}*/ }}");
        fs::write(root.join(FILES[5]), &body).unwrap();
        fs::write(root.join("src/main.rs"), &main).unwrap();
        assert_eq!(artifact(root, 5).unwrap(), body);
        assert_eq!(artifact(root, 8).unwrap(), main);
        publish(root, 5, &body, &format!("{body}尾")).unwrap();
        assert_eq!(
            fs::read_to_string(root.join(FILES[5])).unwrap(),
            format!("{body}尾")
        );
        publish(root, 8, &main, "fn main() {}").unwrap();
        assert!(publish(root, 6, "", &"a".repeat(LIMIT as usize + 1)).is_err());
        assert!(!root.join(FILES[6]).exists());
    }
}
