# Agent 角色中心

## 实现范围

在 Agent 输出页管理项目专属角色。内置示例可以复制和修改。每个自定义角色有名称、基础身份、执行器和提示词。把这些值复制到任务输入或当前选中的 Agent 节点后仍可编辑。运行时沿用现有原生授权、知识角色检查和完整提示字节上限。已保存模板、已起草任务和历史交接不会随角色编辑改变。

```mermaid
flowchart LR
  Builtin[内置示例] --> Editor[角色草稿]
  Editor -->|显式保存或删除| IPC[Tauri profiles]
  IPC --> Storage[项目锁与修订检查]
  Storage --> Validation[Rust Profile 校验]
  Storage --> DB[(项目 SQLite v13)]
  Editor -->|核对后复制| Agent[任务输入]
  Editor -->|选中节点| Recipe[流程草稿]
  Agent --> Consent[完整提示授权]
  Recipe --> Freeze[版本保存与运行冻结]
  Freeze --> Consent
```

```mermaid
classDiagram
  class Profile {
    String name
    Provider provider
    Role role
    String prompt
    validate()
  }
  class Entry {
    i64 id
    i64 revision
  }
  class Request {
    Create
    Update
    Delete
  }
  class ProjectStore {
    profiles(request)
  }
  Entry *-- Profile
  Request --> Profile
  ProjectStore --> Request
  ProjectStore --> Entry
```

```mermaid
sequenceDiagram
  actor U as 用户
  participant V as 角色中心
  participant R as Rust
  participant D as 项目库
  U->>V: 从模板起草或打开已存角色
  V->>R: 保存内容与原修订
  R->>D: 事务核对当前修订与摘要
  alt 冲突或内容异常
    R-->>V: 拒绝并保留草稿
  else 成功
    D-->>R: 新修订
    R-->>V: 最新列表
    U->>V: 应用到任务或选中的节点
    V-->>U: 可编辑副本，等待显式保存或发送
  end
```

## 数据、错误与验收

- 首次升级项目库先备份，再创建空的 profiles 表。项目最多 64 个角色，名称最多 80 字节，提示词最多 256 KiB（套用后成为任务正文，与单份文本共用上限）。自增主键不复用，修改和删除核对修订。删除只影响今后的选择。项目库以明文存储，勿填写密钥。重新选择项目清空窗口草稿，未保存需确认。
- 默认通用助手、Codex。选择 Claude Code、Gemini CLI 或 DeepSeek Harness 时仍通过已有适配器。配置不接受自定义进程参数、可执行路径或凭据字段。基础身份限定知识范围，自定义名称和提示不能扩权。保存、复制均不会执行程序。
- 验收覆盖 v12 升级、重启回读、冲突、损坏拒绝、删除、表单覆盖确认、复制到 Agent 和流程、切项目隔离。

## 验证记录

0.0.1 在 macOS arm64 通过 112 个 Rust 测试、1 个文档测试、67 个 Chrome 界面测试、20 个 Release 流水线测试、严格 Clippy 和 Rustdoc、工作区构建、Windows 核心交叉 Clippy、actionlint、文档链接检查及 159 张 Mermaid 图渲染。隔离 Tauri 副本用临时项目代替目录对话框，验证角色保存、应用重启和再次套用。未调用付费模型。
