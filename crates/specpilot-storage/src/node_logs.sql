-- 一行对应一次尝试中的一个计划任务。只写一次终态，空终态表示缺少可信结论。
CREATE TABLE node_logs(
    id INTEGER PRIMARY KEY,
    run INTEGER NOT NULL REFERENCES workflow(seq),
    attempt INTEGER NOT NULL REFERENCES workflow(seq),
    path TEXT NOT NULL,
    body TEXT NOT NULL CHECK(json_valid(body)),
    UNIQUE(attempt, path)
) STRICT;
CREATE INDEX node_logs_run ON node_logs(run, id);
