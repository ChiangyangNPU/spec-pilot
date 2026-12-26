# 通用 Agent 节点

## 接入范围

在运行中心的流程图加入一个或多个 Agent，配置执行器、角色、任务和材料。用于编译前的分析、建议和交叉检查。适用第 21 节的 Rust CLI 模板。每次执行重新审阅，任务文本属于项目模板，请勿填写密钥。普通 Agent 面板的作者、评审和修订会话与这里的节点互不覆盖。

```mermaid
flowchart LR
  UI[模板编辑器] --> V[Rust 校验与预演]
  V --> DB[(项目模板与运行快照)]
  DB --> G[审批范围与本机执行授权]
  G --> P[按依赖准备任务]
  P --> T[Tauri 逐节点原生确认]
  T --> C[独立 CLI 会话]
  C -->|文本增量| W[当前窗口]
  C -->|完整终态| H[校验输出并记录摘要]
  H -->|下一节点| P
  H -->|全部成功再核对输入| R[RustRunner]
  R --> DB
```

```mermaid
classDiagram
  Recipe *-- Step
  Step o-- AgentSpec
  AgentSpec --> Role
  AgentSpec --> Provider
  AgentSpec --> Material
  Route *-- Job
  Job --> AgentSpec
  Job --> Assignment
  NodeHost <|.. DesktopNodes
  DesktopNodes --> Installation
  class NodeHost {
    +authorize()
    +run()
  }
  class Assignment {
    +prompt()
  }
```

```mermaid
sequenceDiagram
  participant W as 窗口
  participant S as 持锁的项目服务
  participant T as 原生授权
  participant C as CLI
  W->>S: 运行号对应的事件版本、摘要、人工审阅
  S->>S: 复核门禁，按冻结图生成计划
  loop 每个命中节点
    S->>T: CLI 路径、角色、完整提示和费用提示
    alt 拒绝或已取消
      S-->>W: 停止且不创建证明
    else 明确授权
      T->>C: 已核对的完整提示
      C-->>W: 带节点标识的文本
      C-->>S: 协议结果和进程状态
    end
  end
  alt 全部成功且工作区一致
    S->>S: 真实编译、单测及适用的行为断言
  else 失败或输入变化
    S-->>W: 记录终止原因，不能签收
  end
```

## 数据与边界

- 每图最多 8 个独立 Agent 编号。Step.agent 仅在 Agent 节点必需，任务为 1 字节至 256 KiB 的非空文本。默认 Codex、通用助手、仅任务。可改 Claude Code、Gemini CLI 或 DeepSeek Harness，五种角色与单轮会话共享。输入可额外选正式需求、设计或直接依赖的 Agent 回复。普通节点引用回复要求所有直接依赖都为 Agent 且全部成功。[声明式自定义节点](声明式自定义节点详细设计.md)仅发送明确映射的端口，其他控制依赖无需提供回复。上下文按 JSON 编码，最终提示最多 1 MiB，缺失或超长就停，禁止静默裁剪。无隐式知识、文件、工具权限或自定义命令。
- 预演和读模板只计算本地条件。Agent 的命中表示待授权，后继按假定成功推演。图已阻断时不请求模型。执行时只有完整且非空的文本结果才可交接，输出上限 256 KiB，沿用执行器模型请求的时限（60 秒静默、60 分钟总时长）。拒绝、取消、工具请求、超时、协议异常均终止本次尝试，不能通过失败条件绕过。模型结论只供审阅，不能发布文件、确认审批或替代测试。三档上限统一取自 `specpilot_core::limits`，见[多执行器接入](多执行器接入详细设计.md)的“统一的文本上限”。
- 任务配置跟随项目库 recipes 和 Flow.recipe 的 JSON 版本，缺少配置的旧普通节点兼容，无表迁移。切换内置模板并保存可重置新运行。退回需求保留冻结图。运行事件保留节点、角色、提供商、提示和有效回复摘要、终止原因，模型正文默认仅在本次窗口及交接内存。用户明确开启[本地断点](节点重试与断点恢复详细设计.md)时可保留有效回复。项目独占锁覆盖整次派发，异常退出沿用 pending 恢复，绝不重发。
- 旧模板按拓扑串行，新模板可选[并行调度](并行调度详细设计.md)。CLI 临时目录和禁用工具策略不能保证系统级隔离。只授权可信安装和可外发的材料。

## 验收

在临时 rust-echo 项目将两个不同角色依次接到执行出口，第二个选择上游回复。预演无调用，保存后重开并新建运行，核对每次授权和输出。拒绝、取消、空回复、上游超限和材料漂移都须阻止编译。用测试宿主模拟终态，核对事件无回复正文、真实单测仍执行、旧模板可读以及退回保留版本。

## 验证记录

0.0.1 在 macOS 本机通过工作区测试与构建、严格 Clippy、Rustdoc、49 项 Chrome 回归、123 张图渲染、9 项 Release 流水线测试及 Windows 内核交叉检查。模型节点使用模拟宿主，编译与测试使用真实命令。未验证付费模型调用。
