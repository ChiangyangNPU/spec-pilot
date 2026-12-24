-- 项目内连续编号。初版序号作为永久条目号，每次修订独占前一版。
CREATE TABLE knowledge (
  seq INTEGER PRIMARY KEY CHECK(seq>0),
  item INTEGER NOT NULL CHECK(item BETWEEN 1 AND seq),
  previous INTEGER UNIQUE REFERENCES knowledge(seq),
  enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
  material TEXT NOT NULL,
  hash TEXT NOT NULL,
  CHECK ((previous IS NULL AND item=seq) OR (previous IS NOT NULL AND previous<seq))
) STRICT;
CREATE INDEX knowledge_history ON knowledge(item,seq);
