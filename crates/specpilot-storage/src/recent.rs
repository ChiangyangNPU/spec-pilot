//! 应用级最近项目表。路径只由原生选择器写入，重新打开必须重新授权。
use crate::StoreError;
use rusqlite::{Connection, TransactionBehavior};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// 独立于运行库的文件标识。
const APP: i32 = 0x53505243;

/// 最近项目只保存规范路径，条目号随每次重新打开而更新。
#[derive(Serialize)]
pub struct Recent {
    /// 不可复用的选择号，旧按钮失效。
    pub id: i64,
    /// 在本机首页和原生确认框展示。
    pub path: String,
}

impl Recent {
    /// 短事务内读写最近列表，最多保留十项。调用方决定是否移除旧项或记住新目录。
    ///
    /// # Errors
    /// 拒绝未知格式、过期编号、不可编码路径与失败的事务。
    pub fn list(
        base: &Path,
        remember: Option<&Path>,
        remove: Option<i64>,
    ) -> Result<Vec<Self>, StoreError> {
        fs::create_dir_all(base).map_err(|_| StoreError::Unavailable)?;
        let mut db = Connection::open(base.join("recent.sqlite3"))?;
        db.pragma_update(None, "trusted_schema", false)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app: i32 = tx.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        match (app, version) {
            (0, 0)
                if tx.query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
                    r.get::<_, i64>(0)
                })? == 0 =>
            {
                tx.execute_batch("CREATE TABLE recent(id INTEGER PRIMARY KEY AUTOINCREMENT,path TEXT UNIQUE NOT NULL) STRICT;")?;
                tx.pragma_update(None, "application_id", APP)?;
                tx.pragma_update(None, "user_version", 1)?;
            }
            (APP, 1) => {}
            _ => return Err(StoreError::Unsupported),
        }
        if let Some(id) = remove {
            if tx.execute("DELETE FROM recent WHERE id=?", [id])? != 1 {
                return Err(StoreError::Busy);
            }
        }
        if let Some(root) = remember {
            let path = root
                .to_str()
                .filter(|p| {
                    root.is_absolute() && p.len() <= 32768 && !p.chars().any(char::is_control)
                })
                .ok_or(StoreError::Unsupported)?;
            tx.execute("INSERT OR REPLACE INTO recent(path) VALUES(?)", [path])?;
            tx.execute("DELETE FROM recent WHERE id NOT IN (SELECT id FROM recent ORDER BY id DESC LIMIT 10)",[])?;
        }
        let result = tx
            .prepare("SELECT id,path FROM recent ORDER BY id DESC LIMIT 10")?
            .query_map([], |r| {
                Ok(Self {
                    id: r.get(0)?,
                    path: r.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        tx.commit()?;
        Ok(result)
    }

    /// 原生确认后校验记录、绝对位置和目录类型，拒绝被链接替换的根。
    ///
    /// # Errors
    /// 目录消失、映射变化或记录已移除时必须重新选择。
    pub fn resolve(&self, base: &Path) -> Result<PathBuf, StoreError> {
        let path = PathBuf::from(&self.path);
        if !path.is_absolute()
            || self.path.chars().any(char::is_control)
            || !Self::list(base, None, None)?
                .iter()
                .any(|r| r.id == self.id && r.path == self.path)
            || path.canonicalize().ok().as_ref() != Some(&path)
            || !path.is_dir()
        {
            return Err(StoreError::Unavailable);
        }
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 验证列表上限、重新打开去重、旧序号、移除与未来版本保护。
    #[test]
    fn recent_lifecycle() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        for i in 0..12 {
            let p = base.join(i.to_string());
            fs::create_dir(&p).unwrap();
            Recent::list(&base, Some(&p), None).unwrap();
        }
        let rows = Recent::list(&base, None, None).unwrap();
        assert_eq!(rows.len(), 10);
        let p = rows[3].resolve(&base).unwrap();
        let next = Recent::list(&base, Some(&p), None).unwrap();
        assert_eq!(next.len(), 10);
        assert!(rows[3].resolve(&base).is_err());
        fs::remove_dir(&p).unwrap();
        assert!(next[0].resolve(&base).is_err());
        assert_eq!(
            Recent::list(&base, None, Some(next[0].id)).unwrap().len(),
            9
        );
        let db = Connection::open(base.join("recent.sqlite3")).unwrap();
        db.pragma_update(None, "user_version", 99).unwrap();
        assert!(Recent::list(&base, Some(&p), None).is_err());
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            99
        );
    }
}
