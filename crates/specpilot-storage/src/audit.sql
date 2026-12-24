-- 既有事件没有可信的行动者，迁移时只记录边界，绝不按中文摘要推断身份。
CREATE TABLE project_identity (
  id INTEGER PRIMARY KEY CHECK(id=1),
  project TEXT NOT NULL CHECK(length(project)=32),
  operator TEXT NOT NULL CHECK(length(operator)=32 AND operator<>project),
  legacy INTEGER NOT NULL CHECK(legacy>=0)
) STRICT;
INSERT INTO project_identity
SELECT 1, lower(hex(randomblob(16))), lower(hex(randomblob(16))), coalesce(max(seq),0) FROM workflow;
ALTER TABLE workflow ADD COLUMN audit TEXT;
