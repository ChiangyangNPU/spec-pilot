//! 只读契约材料。只按编译时白名单读取，拒绝链接、特殊文件和过大输入。
use crate::{entry, Entry};
use specpilot_contracts::{Documents, FILES};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

/// 单文件预算 1 MiB，读到第一个超额字节即丢弃整份正文。
const LIMIT: u64 = 1024 * 1024;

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
fn read(root: &Path, name: &str) -> io::Result<String> {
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
        fs::write(root.join(FILES[3]), vec![1; LIMIT as usize + 1]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join(FILES[1]), root.join(FILES[4])).unwrap();
        let d = documents(root);
        assert_eq!(d.0[1], "需求");
        assert!(d.0[2..].iter().all(String::is_empty));
    }
}
