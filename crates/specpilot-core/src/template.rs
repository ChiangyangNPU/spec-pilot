//! 可移植的声明式模板包。仅以源图和目标上版号计算追加序列，无文件或项目库依赖。
use crate::recipe::{Library, Recipe};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 模板包的字节上限，与窗口可编辑的单个文件上限相同。
///
/// 导入的包会整份送入窗口预览全部引用版本，导出也由窗口发起，因此沿用窗口的上限。
/// 旧值 1 MiB 按短任务估的：节点任务、角色提示词和自定义节点模板放开后，一个带几段长
/// 提示的模板就会超出，既导不出也导不进。
pub const MAX_BYTES: usize = crate::limits::EDIT_LIMIT;

/// 图定义采用数组承载，防止重复版本在映射反序列化时被静默覆盖。
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateBundle {
    /// 只接受格式 1。
    format: u8,
    /// 明确选择的根版，不包含任何运行或项目状态。
    root: Recipe,
    /// 完整引用集合，重复调用共用一份定义。
    dependencies: Vec<Recipe>,
}

impl TemplateBundle {
    /// 由已发布的项目图和本地闭包构造可导出的模板包。
    ///
    /// # Errors
    /// 缺少依赖或存在多余版本时不能导出。
    pub fn from_project(root: Recipe, library: Library) -> Result<Self, String> {
        let bundle = Self {
            format: 1,
            root,
            dependencies: library.into_values().collect(),
        };
        bundle.ordered()?;
        Ok(bundle)
    }

    /// 严格解码并检查整包，未通过验证的内容不能进入预览。
    ///
    /// # Errors
    /// 文件超限、格式错误、未知字段或非法引用均拒绝。
    pub fn decode(input: &[u8]) -> Result<Self, String> {
        if input.len() > MAX_BYTES {
            return Err(format!("模板包不能超过 {} MiB。", MAX_BYTES / 1024 / 1024));
        }
        let bundle: Self =
            serde_json::from_slice(input).map_err(|_| "模板 JSON 无效或含不支持的字段。")?;
        bundle.ordered()?;
        Ok(bundle)
    }

    /// 输出可读的 UTF-8 JSON，并确认同一版本能够重新载入。
    ///
    /// # Errors
    /// 编码异常、超限或图不完整时拒绝写入。
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.ordered()?;
        let body = serde_json::to_vec_pretty(self).map_err(|_| "无法编码模板包。")?;
        if body.len() > MAX_BYTES {
            return Err(format!("模板包不能超过 {} MiB。", MAX_BYTES / 1024 / 1024));
        }
        Ok(body)
    }

    /// 仅接受根图实际可达的版本，按旧版号升序排列，确保所有子引用先于父图。
    ///
    /// 引用的版本数量不另设上限：随后解析引用闭包时按展开后的节点总量把关。
    ///
    /// # Errors
    /// 拒绝未发布、重复、隐藏图以及任何违反正常保存规则的配置。
    fn ordered(&self) -> Result<Library, String> {
        if self.format != 1 || self.root.version <= 0 {
            return Err("不支持的模板格式或根版号。".into());
        }
        let mut graphs = Library::new();
        for child in &self.dependencies {
            if child.version <= 0
                || child.version >= self.root.version
                || graphs.insert(child.version, child.clone()).is_some()
            {
                return Err("模板包包含重复或越界的依赖。".into());
            }
        }
        let used = self.root.resolve(|id| {
            graphs
                .get(&id)
                .cloned()
                .ok_or_else(|| format!("模板包缺少 v{id}。"))
        })?;
        if used.len() != graphs.len() {
            return Err("模板包包含未引用的版本。".into());
        }
        graphs.insert(self.root.version, self.root.clone());
        Ok(graphs)
    }

    /// 按目标项目的最新版本重新编号。返回依赖在前、根图在后的完整新图列表。
    ///
    /// # Errors
    /// 旧图不完整、版号溢出或映射失败时禁止任何部分写入。
    pub fn plan(&self, expected: i64) -> Result<Vec<Recipe>, String> {
        if expected < 0 {
            return Err("无效的目标版本。".into());
        }
        let mut next = expected;
        let mut map = BTreeMap::new();
        let mut result = Vec::new();
        for (old, mut graph) in self.ordered()? {
            next = next.checked_add(1).ok_or("目标项目版号超限。")?;
            graph.version = next;
            for step in &mut graph.steps {
                if let Some(v) = step.subflow {
                    step.subflow = Some(*map.get(&v).ok_or("无法映射子流程。")?);
                }
            }
            graph.validate()?;
            map.insert(old, next);
            result.push(graph);
        }
        Ok(result)
    }
}
