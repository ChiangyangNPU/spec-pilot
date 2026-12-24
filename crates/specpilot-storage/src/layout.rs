//! 编辑器布局只属于本机项目库，不进入执行计划、审批、导出和历史事件。
use crate::{manuscript::digest, project::ProjectStore};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use specpilot_core::recipe::{Kind, Recipe};
use std::collections::BTreeSet;

/// 未缩放的节点原点。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    /// 左侧距离，单位为像素。
    x: u16,
    /// 顶部距离，单位为像素。
    y: u16,
}

/// 组名只供展示，成员仍由执行图中的稳定身份引用。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cluster {
    /// 同一图内唯一的短名称。
    name: String,
    /// 至少两个互不重复的成员。
    members: Vec<Kind>,
}

/// 可随模板另存的本机视图，未指定位置的节点自动排布。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// 仅保存手动放置的坐标。
    positions: Vec<(Kind, Position)>,
    /// 成员互斥的视觉分组。
    groups: Vec<Cluster>,
    /// 百分比，十的整数倍。
    zoom: u16,
    /// 水平滚动的显示像素数。
    left: u16,
    /// 垂直滚动的显示像素数。
    top: u16,
}

/// 读取与写入回执，空布局对应尚未写入的零修订。
#[derive(Serialize, Default)]
pub struct State {
    /// 仅随本版本布局写入递增。
    revision: i64,
    /// 缺省时由界面生成默认视图。
    layout: Option<Layout>,
}

/// 读取异常时保留数据库原值，不尝试静默修复。
const FAILURE: &str = "布局不可用，请检查项目库或恢复备份。";
/// 过期时需显式重新加载再编辑。
const STALE: &str = "布局或模板已更新，请重新加载。";

impl Layout {
    /// 对照已经验证的模板限制尺寸、名称和节点引用。
    fn valid(&self, graph: &Recipe) -> bool {
        let keys: BTreeSet<_> = graph.steps.iter().map(|s| s.kind).collect();
        let mut pinned = BTreeSet::new();
        let mut grouped = BTreeSet::new();
        let mut names = BTreeSet::new();
        (50..=200).contains(&self.zoom)
            && self.zoom.is_multiple_of(10)
            && self.left <= 32768
            && self.top <= 32768
            && self.positions.iter().all(|(key, p)| {
                keys.contains(key)
                    && pinned.insert(*key)
                    && (8..=16000).contains(&p.x)
                    && (8..=16000).contains(&p.y)
            })
            && self.groups.iter().all(|g| {
                g.members.len() >= 2
                    && !g.name.is_empty()
                    && g.name.trim() == g.name
                    && !g.name.chars().any(char::is_control)
                    && g.name.chars().count() <= 20
                    && names.insert(&g.name)
                    && g.members
                        .iter()
                        .all(|k| keys.contains(k) && grouped.insert(*k))
            })
    }
}

/// 将已核对过旧修订的视图写入调用方持有的事务。
///
/// # Errors
/// 范围或节点不匹配、修订溢出、插入冲突或数据库写入失败时中止。
pub(crate) fn write(
    db: &Connection,
    graph: &Recipe,
    expected: i64,
    layout: &Layout,
) -> Result<i64, String> {
    if !layout.valid(graph) {
        return Err("布局范围、节点或分组不正确。".into());
    }
    let revision = expected.checked_add(1).ok_or(FAILURE)?;
    let version = graph.version;
    let body = serde_json::to_string(layout).map_err(|_| FAILURE)?;
    let checksum = digest(&format!("{version}:{revision}:{body}"));
    let sql = if expected == 0 {
        "INSERT INTO layouts(revision,body,checksum,version) VALUES(?,?,?,?)"
    } else {
        "UPDATE layouts SET revision=?1,body=?2,checksum=?3 WHERE version=?4 AND revision=?1-1"
    };
    if db
        .execute(sql, params![revision, body, checksum, version])
        .map_err(|_| FAILURE)?
        != 1
    {
        return Err(STALE.into());
    }
    Ok(revision)
}

impl ProjectStore {
    /// 读取模板的视图并核对身份、修订及原文摘要。旧项目缺省使用自动布局。
    ///
    /// # Errors
    /// 数据异常或与传入图不匹配时拒绝返回可写修订。
    pub fn layout(&self, graph: &Recipe) -> Result<State, String> {
        let version = graph.version;
        let row: Option<(i64, String, String)> = self
            .db
            .query_row(
                "SELECT revision,body,checksum FROM layouts WHERE version=?",
                [version],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|_| FAILURE)?;
        let Some((revision, body, checksum)) = row else {
            return Ok(State::default());
        };
        let value: Layout = serde_json::from_str(&body).map_err(|_| FAILURE)?;
        if revision <= 0
            || digest(&format!("{version}:{revision}:{body}")) != checksum
            || !value.valid(graph)
        {
            return Err(FAILURE.into());
        }
        Ok(State {
            revision,
            layout: Some(value),
        })
    }

    /// 持有项目锁时只允许修改当前版本的视图，成功返回新修订。
    ///
    /// # Errors
    /// 版本变化、旧记录损坏、并发冲突及越界值均不写入。
    pub fn save_layout(
        &mut self,
        version: i64,
        expected: i64,
        layout: &Layout,
    ) -> Result<i64, String> {
        let graph = self.latest_recipe().map_err(|_| FAILURE)?;
        if graph.version != version || self.layout(&graph)?.revision != expected {
            return Err(STALE.into());
        }
        write(&self.db, &graph, expected, layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 默认图的两点分组，可用于验证节点与位置的联合约束。
    fn sample() -> Layout {
        Layout {
            positions: vec![(Kind::Source, Position { x: 47, y: 42 })],
            groups: vec![Cluster {
                name: "入口".into(),
                members: vec![Kind::Source, Kind::Execute],
            }],
            zoom: 150,
            left: 10,
            top: 0,
        }
    }

    /// 升级、重开、跨项目与跨版隔离，纯布局不产生新模板。
    #[test]
    fn migrate_and_reopen() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let db = ProjectStore::open(path, path).unwrap();
        db.db
            .execute_batch("DROP TABLE bookmarks; DROP TABLE project_identity; ALTER TABLE workflow DROP COLUMN audit; DROP TABLE blueprints; DROP TABLE layouts; PRAGMA user_version=13;")
            .unwrap();
        drop(db);
        let mut db = ProjectStore::open(path, path).unwrap();
        let graph = Recipe::default();
        assert_eq!(db.layout(&graph).unwrap().revision, 0);
        assert_eq!(db.save_layout(0, 0, &sample()).unwrap(), 1);
        drop(db);
        let mut db = ProjectStore::open(path, path).unwrap();
        assert_eq!(db.latest_recipe().unwrap(), graph);
        let restored = db.layout(&graph).unwrap().layout.unwrap();
        assert_eq!(
            (restored.zoom, restored.left, restored.positions[0].1.x),
            (150, 10, 47)
        );
        assert_eq!(restored.groups[0].name, "入口");
        assert!(db.save_layout(0, 0, &sample()).is_err());
        assert_eq!(db.save_layout(0, 1, &sample()).unwrap(), 2);
        let second = tempfile::tempdir().unwrap();
        assert_eq!(
            ProjectStore::open(path, second.path())
                .unwrap()
                .layout(&graph)
                .unwrap()
                .revision,
            0
        );
        let (new, _) = db
            .recipe_with_layout(path, Some(graph.clone()), true, Some(sample()))
            .unwrap();
        assert_eq!(db.layout(&new).unwrap().revision, 1);
        assert_eq!(db.layout(&graph).unwrap().revision, 2);
        assert!(db.save_layout(0, 2, &sample()).is_err());
    }

    /// 非法视图回滚新模板，损坏记录不影响图读取，也不自动覆盖。
    #[test]
    fn reject_invalid_and_corrupt() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let mut db = ProjectStore::open(path, path).unwrap();
        let mut bad = sample();
        bad.zoom = 210;
        assert!(db
            .recipe_with_layout(path, Some(Recipe::default()), true, Some(bad))
            .is_err());
        assert_eq!(db.latest_recipe().unwrap().version, 0);
        let mut bad = sample();
        bad.groups[0].members.push(Kind::Docs);
        assert!(db.save_layout(0, 0, &bad).is_err());
        bad.groups[0].members[2] = Kind::Source;
        assert!(db.save_layout(0, 0, &bad).is_err());
        db.save_layout(0, 0, &sample()).unwrap();
        db.db
            .execute("UPDATE layouts SET checksum='bad'", [])
            .unwrap();
        assert!(db.save_layout(0, 1, &sample()).is_err());
        assert_eq!(db.latest_recipe().unwrap().version, 0);
    }
}
