//! 只读历史清单及模板闭包的事务导入。所有读写均由项目独占锁保护。
use crate::project::ProjectStore;
use serde::Serialize;
use specpilot_core::{recipe::Recipe, template::TemplateBundle};

/// 列表只传名称和版本，正文按需读取。
#[derive(Serialize)]
pub struct TemplateEntry {
    /// 项目内递增的不可变版号。
    pub version: i64,
    /// 旧版本缺省为空，由窗口用版本号表示。
    pub name: String,
}

impl ProjectStore {
    /// 分批读取小于指定版号的历史。首批不传边界，每批最多 40 条。
    ///
    /// # Errors
    /// 损坏版本、非法图或数据库读取异常均明确失败。
    pub fn template_page(&self, before: Option<i64>) -> Result<Vec<TemplateEntry>, String> {
        let mut stmt=self.db.prepare("SELECT version,body FROM recipes WHERE (?1 IS NULL OR version<?1) ORDER BY version DESC LIMIT 40").map_err(|_|"无法读取模板列表。")?;
        let rows = stmt
            .query_map([before], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|_| "读取模板列表失败。")?;
        let mut result = Vec::new();
        for row in rows {
            let (version, body) = row.map_err(|_| "模板记录不可用。")?;
            let recipe: Recipe = serde_json::from_str(&body).map_err(|_| "模板记录损坏。")?;
            if recipe.version != version || version <= 0 {
                return Err("模板版号不匹配。".into());
            }
            recipe.validate()?;
            result.push(TemplateEntry {
                version,
                name: recipe.name,
            });
        }
        Ok(result)
    }

    /// 导出指定项目版本及其引用闭包。忽略未保存的窗口草稿。
    ///
    /// # Errors
    /// 缺少任一引用或非法版本时拒绝导出。
    pub fn template_bundle(&self, version: i64) -> Result<TemplateBundle, String> {
        let graph = self.recipe_version(version)?;
        let library = graph.resolve(|v| self.recipe_version(v))?;
        TemplateBundle::from_project(graph, library)
    }

    /// 只有预览时的项目版本仍有效才允许一次性追加全部依赖与根图。
    ///
    /// # Errors
    /// 过期请求、无效图、编码与事务错误均不产生部分版本。
    pub fn import_templates(
        &mut self,
        expected: i64,
        bundle: &TemplateBundle,
    ) -> Result<Recipe, String> {
        if self.latest_recipe().map_err(|_| "模板版本损坏。")?.version != expected {
            return Err("项目模板已变化，请重新加载并导入。".into());
        }
        let mut plan = bundle.plan(expected)?;
        let tx = self.db.transaction().map_err(|_| "无法开始导入。")?;
        for graph in &plan {
            let body = serde_json::to_string(graph).map_err(|_| "无法编码模板。")?;
            tx.execute(
                "INSERT INTO recipes(version,body) VALUES(?,?)",
                rusqlite::params![graph.version, body],
            )
            .map_err(|_| "无法保存模板包，已回滚。")?;
        }
        let root = plan.pop().ok_or("缺少根图。")?;
        tx.commit().map_err(|_| "无法提交模板包。")?;
        Ok(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use specpilot_core::template::MAX_BYTES;

    /// 声明两次引用同一版的图，验证导入不能按位置复制相同定义。
    fn graph() -> Recipe {
        serde_json::from_str(
            r#"{"version":1,"name":"复合","parallel":2,"steps":[
           {"kind":{"Subflow":1},"needs":[],"when":"Passed","subflow":1},
           {"kind":{"Subflow":2},"needs":[],"when":"Passed","subflow":1},
           {"kind":"Execute","needs":[{"Subflow":1},{"Subflow":2}],"when":"Passed"}
        ]}"#,
        )
        .unwrap()
    }

    /// 在两个真正独立的项目中验证相同版号不串用，旧记录缺少名称仍可读取。
    #[test]
    fn portable_history() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let mut source = ProjectStore::open(a.path(), a.path()).unwrap();
        source
            .recipe(a.path(), Some(Recipe::default()), true)
            .unwrap();
        let mut root = graph();
        root.reviews.push(specpilot_core::recipe::StageReview {
            stage: specpilot_core::Stage::Design,
            question: "是否兼容旧接口？".into(),
        });
        source.recipe(a.path(), Some(root), true).unwrap();
        let bytes = source.template_bundle(2).unwrap().encode().unwrap();
        let bundle = TemplateBundle::decode(&bytes).unwrap();
        assert!(bundle.plan(i64::MAX).is_err());
        let mut target = ProjectStore::open(b.path(), b.path()).unwrap();
        let original = Recipe {
            name: "本机".into(),
            ..Default::default()
        };
        target.recipe(b.path(), Some(original), true).unwrap();
        let preview = bundle.plan(1).unwrap();
        assert_eq!(preview.len(), 2);
        assert_eq!(preview[1].steps[0].subflow, Some(2));
        assert_eq!(preview[1].steps[1].subflow, Some(2));
        assert!(target.import_templates(0, &bundle).is_err());
        target.db.execute_batch("CREATE TRIGGER fail_last BEFORE INSERT ON recipes WHEN new.version=3 BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
        assert!(target.import_templates(1, &bundle).is_err());
        assert_eq!(target.template_page(None).unwrap().len(), 1);
        target.db.execute_batch("DROP TRIGGER fail_last").unwrap();
        assert_eq!(target.import_templates(1, &bundle).unwrap(), preview[1]);
        drop(target);
        let target = ProjectStore::open(b.path(), b.path()).unwrap();
        assert_eq!(target.recipe_version(1).unwrap().name, "本机");
        assert_eq!(target.recipe_version(2).unwrap().name, "");
        assert_eq!(target.recipe_version(3).unwrap().name, "复合");
        assert_eq!(
            target
                .recipe_version(3)
                .unwrap()
                .question(specpilot_core::Stage::Design),
            Some("是否兼容旧接口？")
        );
        assert_eq!(
            target.template_bundle(3).unwrap().plan(0).unwrap(),
            bundle.plan(0).unwrap()
        );
    }

    /// 重复、无关、越界、未知配置及缺失引用都应在写入之前拦截。
    #[test]
    fn reject_invalid_bundles() {
        use serde_json::json;
        let mut root = graph();
        root.version = 3;
        let child = Recipe {
            version: 1,
            ..Default::default()
        };
        let extra = Recipe {
            version: 2,
            ..Default::default()
        };
        for dependencies in [
            json!([]),
            json!([child, child]),
            json!([child, extra]),
            json!([root]),
        ] {
            let body = json!({"format":1,"root":root,"dependencies":dependencies});
            assert!(TemplateBundle::decode(body.to_string().as_bytes()).is_err());
        }
        let mut data = json!({"format":1,"root":root,"dependencies":[child]});
        assert!(TemplateBundle::decode(data.to_string().as_bytes()).is_ok());
        data["format"] = json!(2);
        assert!(TemplateBundle::decode(data.to_string().as_bytes()).is_err());
        data["format"] = json!(1);
        data["root"]["steps"][0]["shell"] = json!("unexpected");
        assert!(TemplateBundle::decode(data.to_string().as_bytes()).is_err());
        assert!(TemplateBundle::decode(&vec![b' '; MAX_BYTES + 1]).is_err());
        for name in ["行\n尾".to_string(), " 名称".into(), "长".repeat(81)] {
            root.name = name;
            assert!(root.validate().is_err());
        }
    }

    /// 清单以版号作游标。相同名称不合并，跨页没有重复记录。
    #[test]
    fn catalog_pages() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::open(dir.path(), dir.path()).unwrap();
        for version in 0..41 {
            store
                .recipe(
                    dir.path(),
                    Some(Recipe {
                        version,
                        name: "复用".into(),
                        ..Default::default()
                    }),
                    true,
                )
                .unwrap();
        }
        let rows = store.template_page(None).unwrap();
        assert_eq!(rows.len(), 40);
        assert_eq!(rows[0].version, 41);
        assert_eq!(
            store.template_page(Some(rows[39].version)).unwrap()[0].version,
            1
        );
    }
}
