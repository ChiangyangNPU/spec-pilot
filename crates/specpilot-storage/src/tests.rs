//! 使用独立的临时数据目录验证真实文件锁、数据库事务及多次打开后的恢复结果。

use super::*;

/// 构造仅用于断言的自检结果。诊断字段必须始终停留在内存中。
fn observation(code: i32) -> Execution {
    Execution {
        outcome: Outcome::Exited { code },
        elapsed_ms: 25,
        stderr: Some("此处正文不应保存".into()),
    }
}

/// 查询真实事件表，验证重开和失败路径没有多记或漏记事件。
fn event_count(store: &ProbeStore) -> i64 {
    store
        .db
        .query_row("SELECT count(*) FROM events", [], |row| row.get(0))
        .unwrap()
}

/// 多次重开中文目录，按编号展示最近五条，完整事件与原始诊断正文分离。
#[test]
fn saves_observations_and_bounds_display() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("中文 目录");
    assert!(ProbeStore::open(&root)
        .unwrap()
        .recent()
        .unwrap()
        .is_empty());
    for code in 0..7 {
        ProbeStore::open(&root)
            .unwrap()
            .start()
            .unwrap()
            .finish(&observation(code))
            .unwrap();
    }
    let store = ProbeStore::open(&root).unwrap();
    let recent = store.recent().unwrap();
    assert_eq!(recent.len(), 5);
    assert_eq!(recent[0].id, 7);
    assert_eq!(recent[0].elapsed_ms, Some(25));
    assert_eq!(recent[4].outcome, Some(Outcome::Exited { code: 2 }));
    assert_eq!(event_count(&store), 14);
    let bytes = fs::read(root.join("probes.sqlite3")).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("此处正文不应保存"));
}

/// 第二个实例无法接管活动任务。旧持有者消失后只生成一次中断事件，重试另记。
#[test]
fn recovers_once_after_lock_release() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let attempt = ProbeStore::open(root).unwrap().start().unwrap();
    assert!(matches!(ProbeStore::open(root), Err(StoreError::Busy)));
    assert_eq!(event_count(&attempt.store), 1);
    drop(attempt);
    for _ in 0..2 {
        let store = ProbeStore::open(root).unwrap();
        let records = store.recent().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].outcome, None);
        assert_eq!(records[0].elapsed_ms, None);
        assert_eq!(event_count(&store), 2);
    }
    ProbeStore::open(root)
        .unwrap()
        .start()
        .unwrap()
        .finish(&observation(2))
        .unwrap();
    let store = ProbeStore::open(root).unwrap();
    assert_eq!(event_count(&store), 4);
    assert_eq!(store.recent().unwrap()[1].outcome, None);
}

/// 人为令结束事件写入失败，确保状态更新一并回滚，恢复后不产生假退出码。
#[test]
fn rolls_back_state_when_event_insert_fails() {
    let temp = tempfile::tempdir().unwrap();
    let attempt = ProbeStore::open(temp.path()).unwrap().start().unwrap();
    attempt.store.db.execute_batch(
        "CREATE TEMP TRIGGER deny_event BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'fixture'); END;"
    ).unwrap();
    assert!(attempt.finish(&observation(0)).is_err());
    let store = ProbeStore::open(temp.path()).unwrap();
    assert_eq!(store.recent().unwrap()[0].outcome, None);
    assert_eq!(event_count(&store), 2);
}

/// 不覆盖损坏的文件、不接管其他应用的库，也不降级未来版本。
#[test]
fn preserves_damaged_foreign_and_future_files() {
    for fixture in ["damaged", "foreign", "future"] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("probes.sqlite3");
        match fixture {
            "damaged" => fs::write(&path, b"not a database").unwrap(),
            "foreign" => Connection::open(&path)
                .unwrap()
                .execute_batch("CREATE TABLE other(x);")
                .unwrap(),
            _ => ProbeStore::open(temp.path())
                .unwrap()
                .db
                .pragma_update(None, "user_version", 2)
                .unwrap(),
        }
        let before = fs::read(&path).unwrap();
        assert!(ProbeStore::open(temp.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

/// 无法识别的结果必须提示异常，避免显示为未知退出码或误判为中断。
#[test]
fn rejects_malformed_observations() {
    let temp = tempfile::tempdir().unwrap();
    ProbeStore::open(temp.path())
        .unwrap()
        .start()
        .unwrap()
        .finish(&observation(0))
        .unwrap();
    let store = ProbeStore::open(temp.path()).unwrap();
    store
        .db
        .execute("UPDATE runs SET outcome='{}'", [])
        .unwrap();
    assert_eq!(store.recent(), Err(StoreError::Unsupported));
}
