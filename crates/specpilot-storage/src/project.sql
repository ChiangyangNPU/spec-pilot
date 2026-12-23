-- 项目级运行。一次启动一个只读节点，重试追加尝试，事件只追加。
CREATE TABLE runs (
    id INTEGER PRIMARY KEY,
    node TEXT NOT NULL CHECK(node IN ('inventory','contracts'))
) STRICT;
CREATE TABLE attempts (
    id INTEGER PRIMARY KEY,
    run INTEGER NOT NULL REFERENCES runs(id),
    command TEXT NOT NULL UNIQUE,
    expected INTEGER NOT NULL,
    retry INTEGER NOT NULL CHECK(retry IN (0,1)),
    state TEXT NOT NULL CHECK(state IN ('running','finished','interrupted','failed','blocked'))
) STRICT;
CREATE UNIQUE INDEX one_running ON attempts(state) WHERE state='running';
CREATE TABLE events (
    seq INTEGER PRIMARY KEY,
    attempt INTEGER NOT NULL REFERENCES attempts(id),
    at_ms INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('running','finished','interrupted','failed','blocked')),
    detail TEXT NOT NULL,
    UNIQUE(attempt,kind)
) STRICT;
CREATE UNIQUE INDEX one_end ON events(attempt) WHERE kind!='running';
