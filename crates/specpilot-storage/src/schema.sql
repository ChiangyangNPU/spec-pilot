-- 仅在全新应用库中执行。节点协议和表结构版本分别演进。
CREATE TABLE runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    started_ms INTEGER NOT NULL CHECK (started_ms >= 0),
    node_version INTEGER NOT NULL CHECK (node_version = 1),
    state TEXT NOT NULL CHECK (state IN ('running', 'recorded', 'interrupted')),
    outcome TEXT,
    elapsed_ms INTEGER,
    CHECK (
        (state = 'recorded' AND outcome IS NOT NULL AND elapsed_ms IS NOT NULL AND elapsed_ms >= 0)
        OR (state <> 'recorded' AND outcome IS NULL AND elapsed_ms IS NULL)
    )
) STRICT;

-- 运行与其事件在同一事务中提交。每次尝试至多结算一次。
CREATE TABLE events (
    run_id INTEGER NOT NULL REFERENCES runs(id),
    seq INTEGER NOT NULL,
    kind TEXT NOT NULL,
    PRIMARY KEY (run_id, seq),
    CHECK ((seq = 1 AND kind = 'started') OR (seq = 2 AND kind IN ('recorded', 'interrupted')))
) STRICT;
CREATE UNIQUE INDEX one_active_run ON runs(state) WHERE state = 'running';
