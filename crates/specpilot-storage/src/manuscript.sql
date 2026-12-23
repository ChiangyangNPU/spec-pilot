-- 本机项目草稿独立于运行，重置偏好不会删除正文。
CREATE TABLE draft (
  id INTEGER PRIMARY KEY CHECK(id=1),
  generation INTEGER NOT NULL,
  base TEXT NOT NULL,
  body TEXT
) STRICT;
INSERT INTO draft VALUES(1,0,'',NULL);
CREATE TABLE revisions (
  id INTEGER PRIMARY KEY,
  digest TEXT NOT NULL,
  body TEXT NOT NULL
) STRICT;
