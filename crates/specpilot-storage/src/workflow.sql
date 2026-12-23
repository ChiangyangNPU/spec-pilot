-- 研发事件拥有独立序号。创建事件的序号同时作为运行号。
CREATE TABLE workflow (
  seq INTEGER PRIMARY KEY CHECK(seq>0),
  command TEXT UNIQUE NOT NULL,
  fingerprint TEXT NOT NULL,
  at_ms INTEGER NOT NULL,
  state TEXT NOT NULL,
  detail TEXT NOT NULL
) STRICT;
