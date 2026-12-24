# Agent 会话整理

在 Agent 输出页展开「会话历史与上下文」。默认展示未归档的副本，置顶优先、同组按保存序号倒序。按标题和运行号搜索，可只看置顶、当前运行、归档或全部记录，每页 10 条。选中后可重命名、置顶、取消置顶、归档、移回列表或移除。归档保留置顶偏好，可在归档区查看和手动恢复。仅保存过的副本支持整理。

## 方案与权限

```mermaid
flowchart LR
  A[会话历史] -->|选择号与显式意图| T[Tauri sessions]
  T --> S[Rust 项目服务]
  S -->|比较修订号| M[(会话标题与标记)]
  S -->|按编号校验| B[(不可变正文)]
  M --> L[摘要列表与分页]
  B --> C[预览与交接资格]
  C -->|用户确认并复核| E[编辑器]
```

```mermaid
classDiagram
  class ProjectStore {
    +sessions(request) History
    organize(id, expected, change)
  }
  class Change {
    Rename
    Pin
    Archive
  }
  class Summary {
    id
    title
    run
    pinned
    archived
    revision
  }
  class History {
    items
    events
    preview
  }
  ProjectStore ..> Change
  ProjectStore --> History
  History *-- Summary
```

```mermaid
sequenceDiagram
  actor U as 用户
  participant V as 会话面板
  participant P as 项目服务
  participant D as sessions 表
  U->>V: 检索并选择副本
  V->>P: Read
  P-->>V: 校验后的预览
  U->>V: 重命名或更改标记
  V->>P: Organize 加编号与修订号
  P->>D: 条件更新并增加修订号
  alt 当前版本
    D-->>P: 变更一行
    P-->>V: 新摘要
  else 并发修改或已移除
    P-->>V: 拒绝并提示刷新
  end
  U->>V: 确认恢复
  V->>P: Read 重新检查交接
  P-->>V: 可恢复交接或仅原任务
```

## 数据与失败处理

- 项目库 v12，在项目独占锁内先备份再升级。sessions 表新增 pinned、archived，旧记录均为否，revision 从 0 开始。沿用 title，原任务前 36 字仍为默认标题。手动命名去掉首尾空白后为 1～80 个字符，拒绝控制字符。标记与标题是项目本地明文，正文及校验摘要始终不改。
- 整理与移除按编号、修订号比较，冲突保留输入并提示刷新。归档仍占项目 100 条配额，移除不会清除审计或旧备份。检索只处理已返回的摘要，不加载未选中的正文。切换项目清空搜索与预览。没有新增个人设置或网络请求。
- 保存草稿、保存交接及恢复沿用[项目与会话管理](项目与会话管理详细设计.md)的派发边界。预览不授予复用资格，确认恢复时 Rust 再检查活动运行、阶段、知识和候选，过期只恢复输入。切换筛选移出当前选项时清空预览。模型执行期间沿用互斥锁。

## 验收

1. v11 库有旧记录时升级，核对默认值、重启保留、置顶次序及归档可逆。过期修改和移除均不得成功。
2. 搜索、分页与组织操作只读取摘要或用户选定记录，标题按文本显示，无自动派发。
3. 已过期交接、被修改正文与跨项目编号复用仍由 Rust 拒绝。

## 验证记录

0.0.1 在 macOS arm64 通过 110 项 Rust 测试、文档测试、严格 Clippy 与 Rustdoc、构建、61 项 Chrome 回归、20 项 Release 流水线测试、Windows 核心交叉 Clippy、150 张 Mermaid 渲染及链接、工作流检查。隔离 Tauri 副本使用临时目录替代原生路径选择和确认，两次启动实测保存、改名、置顶、归档、重启恢复、运行回放与日志空态，核对数据库 v12 和记录修订为 3。未调用真实模型。
