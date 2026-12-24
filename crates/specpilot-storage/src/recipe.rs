//! 项目模板的版本写入、只读预演和执行前复核，三者使用同一个领域图。
use crate::{
    pipeline::{cases, load},
    project::ProjectStore,
    StoreError,
};
use rusqlite::OptionalExtension;
use specpilot_core::recipe::{Diagnosis, Kind, Library, Recipe, Route};
use specpilot_workspace::{Documents, Source};
use std::path::Path;

/// 使用与正式执行相同的文件集合、用例解析和源码标注约束。
///
/// # Errors
/// 损坏图不能用于预演或真实执行。
pub(crate) fn evaluate(
    recipe: &Recipe,
    library: &Library,
    docs: &Documents,
    source: &Source,
) -> Result<Route, String> {
    let entries = source.project_entries();
    recipe.expand(library, |kind| match kind {
        Kind::Source => entries
            .first()
            .is_some_and(|(_, body)| !body.trim().is_empty()),
        Kind::Cases => cases(docs).is_ok(),
        Kind::Docs => [5, 7].iter().all(|i| !docs.0[*i].trim().is_empty()),
        Kind::Cargo => matches!(source, Source::Cargo { .. }),
        Kind::Trace => docs.trace_complete(&entries),
        Kind::Subflow(_)
        | Kind::Agent(_)
        | Kind::Command(_)
        | Kind::Approval(_)
        | Kind::Execute
        | Kind::Block => false,
    })
}

impl ProjectStore {
    /// 从仅追加的模板表取当前有效版本，空表兼容旧项目。
    ///
    /// # Errors
    /// 版本断档、损坏或图无效时阻止新运行。
    pub(crate) fn latest_recipe(&self) -> Result<Recipe, StoreError> {
        let row:Option<(i64,String,i64)>=self.db.query_row("SELECT version,body,(SELECT count(*) FROM recipes) FROM recipes ORDER BY version DESC LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let Some((v, text, count)) = row else {
            return Ok(Recipe::default());
        };
        let graph: Recipe = serde_json::from_str(&text).map_err(|_| StoreError::Unsupported)?;
        if v != count || graph.version != v || graph.validate().is_err() {
            return Err(StoreError::Unsupported);
        }
        Ok(graph)
    }
    /// 只查当前项目已保存的确切版本。编辑器可只读查看定义，不能提交子图正文。
    ///
    /// # Errors
    /// 版本不存在、编码损坏、版号不符或图无效时拒绝返回。
    pub fn recipe_version(&self, version: i64) -> Result<Recipe, String> {
        let text: String = self
            .db
            .query_row(
                "SELECT body FROM recipes WHERE version=? AND version>0",
                [version],
                |r| r.get(0),
            )
            .map_err(|_| format!("无法读取本项目模板 v{version}。"))?;
        let graph: Recipe = serde_json::from_str(&text).map_err(|_| "历史模板损坏。")?;
        if graph.version != version {
            return Err("历史模板版号不符。".into());
        }
        graph.validate()?;
        Ok(graph)
    }

    /// 在同一项目锁内读取、预演草稿或保存新版本。保存不需要项目已经完成。
    ///
    /// # Errors
    /// 拒绝过期保存、无效图、异常文件和存储故障，预演绝不写入。
    pub fn recipe(
        &mut self,
        root: &Path,
        draft: Option<Recipe>,
        save: bool,
    ) -> Result<(Recipe, Option<Route>), String> {
        self.recipe_with_layout(root, draft, save, None)
    }

    /// 草稿携带比较版本。诊断、预演和保存均按将要生成的新版本检查子流程引用。
    ///
    /// # Errors
    /// 版本已变化或超出数据库整数范围时拒绝替换。
    fn prepare_draft(graph: &mut Recipe, version: i64) -> Result<(), String> {
        if version != graph.version {
            return Err("模板已在其他窗口修改，请重新加载。".into());
        }
        graph.version = version.checked_add(1).ok_or("版本号超限。")?;
        Ok(())
    }

    /// 仅访问模板历史，不读取正式需求、源码或布局，允许项目尚未创建任何运行。
    ///
    /// # Errors
    /// 版本不可用时保留窗口原稿。结构问题以报告返回。
    pub fn diagnose_recipe(&self, mut draft: Recipe) -> Result<Diagnosis, String> {
        let old = self.latest_recipe().map_err(|_| "模板版本损坏。")?;
        Self::prepare_draft(&mut draft, old.version)?;
        Ok(draft.diagnose(|v| self.recipe_version(v)))
    }

    /// 同时提交新模板与可选的初始视图，原模板的布局不随新版本变化。
    ///
    /// # Errors
    /// 预演夹带布局、模板校验或任一写入失败时均不发布。
    pub fn recipe_with_layout(
        &mut self,
        root: &Path,
        draft: Option<Recipe>,
        save: bool,
        layout: Option<crate::layout::Layout>,
    ) -> Result<(Recipe, Option<Route>), String> {
        if layout.is_some() && (!save || draft.is_none()) {
            return Err("仅新版本可以初始化布局。".into());
        }
        let old = self.latest_recipe().map_err(|_| "模板版本损坏。")?;
        let Some(mut graph) = draft else {
            return Ok((old, None));
        };
        Self::prepare_draft(&mut graph, old.version)?;
        let library = graph.resolve(|v| self.recipe_version(v))?;
        if !save {
            let (docs, source) = load(root)?;
            let route = evaluate(&graph, &library, &docs, &source)?;
            graph.version = old.version;
            return Ok((graph, Some(route)));
        }
        let body = serde_json::to_string(&graph).map_err(|_| "无法编码模板。")?;
        let tx = self.db.transaction().map_err(|_| "无法开始保存。")?;
        tx.execute(
            "INSERT INTO recipes(version,body) VALUES(?,?)",
            rusqlite::params![graph.version, body],
        )
        .map_err(|_| "模板保存失败。")?;
        if let Some(layout) = layout {
            crate::layout::write(&tx, &graph, 0, &layout)?;
        }
        tx.commit().map_err(|_| "模板保存失败。")?;
        Ok((graph, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 空项目无需材料即可诊断。草稿按下一版引用已保存子图，且不会写入模板、运行或布局。
    #[test]
    fn diagnostics_preserve_versions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut store = ProjectStore::open(root, root).unwrap();
        let base = Recipe::default();
        let before = store.head().unwrap();
        let report = store.diagnose_recipe(base.clone()).unwrap();
        assert_eq!(report.scenarios.iter().filter(|s| s.allowed).count(), 16);
        assert_eq!(store.latest_recipe().unwrap(), base);
        let (saved, _) = store.recipe(root, Some(base.clone()), true).unwrap();
        assert!(store.diagnose_recipe(base).is_err());
        let mut draft = saved.clone();
        draft.steps.push(specpilot_core::recipe::Step {
            kind: Kind::Subflow(1),
            subflow: Some(1),
            ..draft.steps[0].clone()
        });
        draft.steps[1].needs.push(Kind::Subflow(1));
        let layout = serde_json::to_value(store.layout(&saved).unwrap()).unwrap();
        assert_eq!(store.diagnose_recipe(draft).unwrap().scenarios.len(), 32);
        assert_eq!(store.latest_recipe().unwrap(), saved);
        assert_eq!(store.head().unwrap(), before);
        assert_eq!(
            serde_json::to_value(store.layout(&saved).unwrap()).unwrap(),
            layout
        );
    }
}
