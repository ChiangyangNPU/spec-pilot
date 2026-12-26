//! 项目自定义节点的纯数据契约。仅对参数执行一次字面替换，回复正文由运行宿主按绑定提供。
use crate::{
    limits::TASK_LIMIT,
    node::{AgentSpec, Material, Provider, Role},
    recipe::{Kind, Step, When},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// 参数值在表单与 JSON 中统一保存为文本，编译时按声明验证。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParameterType {
    /// 非空文本。
    Text,
    /// 有符号十进制整数。
    Integer,
    /// 小写 true 或 false。
    Boolean,
}

/// 声明一个必须被任务使用的占位符。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    /// 不带双花括号的标识。
    name: String,
    /// 解释用户输入时使用的规则。
    kind: ParameterType,
    /// 缺省时要求实例显式填写。
    fallback: Option<String>,
}

/// 项目内可独立复制的模板。没有本机权限、密钥或 CLI 参数。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blueprint {
    /// 单行名称。
    pub name: String,
    /// 已有受控 Agent 协议。
    provider: Provider,
    /// 固定的业务角色。
    role: Role,
    /// 仅允许双花括号参数引用。
    template: String,
    /// 有序的表单字段。
    parameters: Vec<Parameter>,
    /// 运行时材料 JSON 中的必填字段。
    inputs: Vec<String>,
    /// 完整文本回复对下游公开的端口名。
    output: String,
}

/// 一个本地输入和同图上游文本输出的连接。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    /// 下游材料中的键。
    pub input: String,
    /// 同图 Agent 的稳定编号，不能提供任意运行路径。
    pub slot: u8,
    /// 预期的上游输出端口。
    output: String,
}

/// 图中独立冻结的配置，删除或修改目录条目不改变已发布内容。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    /// 完整定义快照，跨项目导入无需恢复目录。
    blueprint: Blueprint,
    /// 显式提供的参数，无值时使用定义默认值。
    values: BTreeMap<String, String>,
    /// 有序映射，与派发时生成的来源路径一一对应。
    pub bindings: Vec<Binding>,
}

/// 限制用于占位符与材料字段的标识，排除特殊对象属性。
fn identifier(name: &str) -> bool {
    name.len() <= 32
        && name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(name, "constructor" | "prototype")
}

impl Parameter {
    /// 默认值和实参共用同一规则，避免保存无法在实例中使用的默认值。
    fn accepts(&self, value: &str) -> bool {
        !value.trim().is_empty()
            && value.len() <= TASK_LIMIT
            && !value.contains('\0')
            && match self.kind {
                ParameterType::Text => true,
                ParameterType::Integer => value.parse::<i64>().is_ok(),
                ParameterType::Boolean => matches!(value, "true" | "false"),
            }
    }
}

impl Blueprint {
    /// 核对定义的预算、声明、名称空间与模板引用，不要求提供实例实参。
    ///
    /// # Errors
    /// 非法名称、重复声明、无效默认值或占位符与声明不符时拒绝入库。
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim() != self.name
            || self.name.is_empty()
            || self.name.chars().count() > 40
            || self.name.chars().any(char::is_control)
        {
            return Err("节点名称须为 1 到 40 个字符的单行文本。".into());
        }
        if self.template.trim().is_empty()
            || self.template.len() > TASK_LIMIT
            || self.template.contains('\0')
        {
            return Err("任务模板不能为空或超过 256 KiB。".into());
        }
        let mut names = BTreeSet::new();
        if self.parameters.len() > 8 || self.inputs.len() > 7 || !identifier(&self.output) {
            return Err("最多 8 个参数和 7 个输入，请核对输出名称。".into());
        }
        for p in &self.parameters {
            if !identifier(&p.name)
                || !names.insert(&p.name)
                || p.fallback.as_ref().is_some_and(|v| !p.accepts(v))
            {
                return Err("参数名无效、重复或默认值与类型不符。".into());
            }
        }
        if self
            .inputs
            .iter()
            .any(|s| !identifier(s) || !names.insert(s))
        {
            return Err("输入名称无效或与已有参数、输入重名。".into());
        }
        self.render(None)?;
        Ok(())
    }

    /// 仅遍历模板原文，替换结果中的双花括号保持字面值。
    ///
    /// # Errors
    /// 未闭合、未知或未使用的占位符以及缺少合法实参时返回字段级提示。
    fn render(&self, values: Option<&BTreeMap<String, String>>) -> Result<String, String> {
        let mut rest = self.template.as_str();
        let mut result = String::new();
        let mut used = BTreeSet::new();
        while let Some((before, tail)) = rest.split_once("{{") {
            if before.contains("}}") {
                return Err("任务模板括号不匹配。".into());
            }
            let (key, after) = tail.split_once("}}").ok_or("任务模板缺少结束括号。")?;
            let p = self
                .parameters
                .iter()
                .find(|p| p.name == key)
                .ok_or("任务模板引用了未声明的参数。")?;
            used.insert(key);
            result.push_str(before);
            if let Some(values) = values {
                let value = values
                    .get(key)
                    .or(p.fallback.as_ref())
                    .filter(|v| p.accepts(v))
                    .ok_or_else(|| format!("请检查参数 {key} 的类型和必填值。"))?;
                if result.len() + value.len() > TASK_LIMIT {
                    return Err("替换后的任务超过 256 KiB。".into());
                }
                result.push_str(value);
            }
            rest = after;
        }
        if rest.contains("}}") || used.len() != self.parameters.len() {
            return Err("请核对双花括号并在任务模板中使用每个参数。".into());
        }
        result.push_str(rest);
        if result.len() > TASK_LIMIT {
            return Err("替换后的任务超过 256 KiB。".into());
        }
        Ok(result)
    }
}

impl Instance {
    /// 根据类型和绑定编译为已注册 Agent 配置。输入正文只能在派发时产生。
    ///
    /// # Errors
    /// 未知参数、端口不齐、重复来源、越界编号或材料配置不合法时拒绝编译。
    pub fn compile(&self) -> Result<AgentSpec, String> {
        let def = &self.blueprint;
        def.validate()?;
        if self
            .values
            .keys()
            .any(|k| !def.parameters.iter().any(|p| p.name == *k))
        {
            return Err("实例包含未声明的参数。".into());
        }
        let mut slots = BTreeSet::new();
        if self.bindings.len() != def.inputs.len() {
            return Err("请为每个输入选择一个输出。".into());
        }
        for (binding, name) in self.bindings.iter().zip(&def.inputs) {
            if binding.input != *name
                || !identifier(&binding.output)
                || !slots.insert(binding.slot)
                || crate::registry::lookup(Kind::Agent(binding.slot)).is_err()
            {
                return Err("输入映射须按声明顺序绑定不同的上游 Agent。".into());
            }
        }
        Ok(AgentSpec {
            provider: def.provider,
            role: def.role,
            task: def.render(Some(&self.values))?,
            material: if slots.is_empty() {
                Material::Task
            } else {
                Material::Upstream
            },
            custom: Some(Box::new(self.clone())),
        })
    }

    /// 对比冻结配置与重编译结果，再检查图中每个端口的实际生产者。
    ///
    /// # Errors
    /// 任务被改写、缺边、悬空端口、引用自身或非全部通过分支时拒绝整图。
    pub(crate) fn verify(&self, step: &Step, steps: &[Step]) -> Result<(), String> {
        if step.agent.as_ref() != Some(&self.compile()?) {
            return Err("自定义节点与参数生成的任务不一致。".into());
        }
        for binding in &self.bindings {
            let key = Kind::Agent(binding.slot);
            let agent = steps
                .iter()
                .find(|s| s.kind == key)
                .and_then(|s| s.agent.as_ref())
                .ok_or("映射的上游 Agent 不存在。")?;
            let output = agent
                .custom
                .as_ref()
                .map_or("reply", |i| i.blueprint.output.as_str());
            if binding.output != output
                || key == step.kind
                || !step.needs.contains(&key)
                || step.when != When::Passed
            {
                return Err("请核对上游输出、直接依赖与全部通过条件。".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{recipe::Recipe, template::TemplateBundle};
    use serde_json::json;

    /// 默认布尔值、整数和含双括号的表单文本不能触发二次替换。
    fn sample() -> Instance {
        serde_json::from_value(json!({
            "blueprint":{"name":"复核","provider":"Claude","role":"Tester","template":"检查 {{text}} / {{limit}} / {{enabled}}",
            "parameters":[{"name":"text","kind":"Text"},{"name":"limit","kind":"Integer","fallback":"3"},{"name":"enabled","kind":"Boolean","fallback":"false"}],
            "inputs":["source"],"output":"report"},
            "values":{"text":"{{limit}}"},"bindings":[{"input":"source","slot":1,"output":"reply"}]
        })).unwrap()
    }

    /// 非法模板、未声明参数和伪造的执行能力都不能生成可运行配置。
    #[test]
    fn single_pass_parameters() {
        let config = sample().compile().unwrap();
        assert_eq!(config.task, "检查 {{limit}} / 3 / false");
        for (key, value) in [
            ("enabled", "on"),
            ("limit", "1.2"),
            ("extra", "X"),
            ("text", " "),
        ] {
            let mut item = sample();
            item.values.insert(key.into(), value.into());
            assert!(item.compile().is_err())
        }
        for template in ["{{partial", "{{unknown}}", "漏掉所有参数", "}}"] {
            let mut item = sample();
            item.blueprint.template = template.into();
            assert!(item.compile().is_err())
        }
        let mut item = sample();
        item.values.clear();
        assert!(item.compile().is_err());
        let mut data = serde_json::to_value(sample()).unwrap();
        data["blueprint"]["shell"] = json!("tool");
        assert!(serde_json::from_value::<Instance>(data).is_err());
    }

    /// 绑定必须按顺序使用不同的有效源，不能伪造输出端口或篡改模板包任务。
    #[test]
    fn validate_mapping_and_import() {
        let mut item = sample();
        item.blueprint.inputs.push("another".into());
        item.bindings.push(Binding {
            input: "another".into(),
            slot: 1,
            output: "reply".into(),
        });
        assert!(item.compile().is_err());
        item.bindings[1].slot = 9;
        assert!(item.compile().is_err());
        let graph:Recipe=serde_json::from_value(json!({"version":1,"steps":[
            {"kind":{"Agent":1},"needs":[],"when":"Passed","agent":{"provider":"Gemini","role":"General","task":"分析","material":"Task"}},
            {"kind":{"Agent":2},"needs":[{"Agent":1}],"when":"Passed","agent":sample().compile().unwrap()},
            {"kind":"Execute","needs":[{"Agent":2}],"when":"Passed"}
        ]})).unwrap();
        let bytes = TemplateBundle::from_project(graph.clone(), Default::default())
            .unwrap()
            .encode()
            .unwrap();
        let plan = TemplateBundle::decode(&bytes).unwrap().plan(2).unwrap();
        assert_eq!(plan[0].steps, graph.steps);
        let mut data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        data["root"]["steps"][1]["agent"]["task"] = json!("篡改");
        assert!(TemplateBundle::decode(&serde_json::to_vec(&data).unwrap()).is_err());
        for (slot, output) in [(1, "wrong"), (2, "report"), (3, "reply")] {
            let mut broken = graph.clone();
            let mut bad = sample();
            bad.bindings[0].slot = slot;
            bad.bindings[0].output = output.into();
            broken.steps[1].agent = Some(bad.compile().unwrap());
            assert!(broken.validate().is_err())
        }
        let mut broken = graph.clone();
        broken.steps[1].when = When::Finished;
        assert!(broken.validate().is_err());
        broken.steps[1].needs.clear();
        broken.steps[1].when = When::Passed;
        assert!(broken.validate().is_err());
    }
}
