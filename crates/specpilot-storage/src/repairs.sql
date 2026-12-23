-- v2 只新增按运行编号追加的修复日志。关联运行必须先登记。
CREATE TABLE repairs (
    run INTEGER NOT NULL REFERENCES runs(id),
    version INTEGER NOT NULL CHECK(version > 0),
    command TEXT NOT NULL UNIQUE,
    payload TEXT NOT NULL CHECK(length(payload) BETWEEN 1 AND 1048576),
    PRIMARY KEY(run,version)
) STRICT;
CREATE TRIGGER preserve_repair_update BEFORE UPDATE ON repairs
BEGIN SELECT RAISE(ABORT,'immutable'); END;
CREATE TRIGGER preserve_repair_delete BEFORE DELETE ON repairs
BEGIN SELECT RAISE(ABORT,'immutable'); END;
