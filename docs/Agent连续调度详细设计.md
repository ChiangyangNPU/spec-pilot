# Agent 连续调度

关联[产品设计](../specpilot-tauri-product-design.md)第 21 节。从当前运行的 Agent 页单独启动三轮任务，也可沿用需求编辑、流水线准备的角色和任务。默认保留单次发送。连续调度只负责候选的起草、独立会话评审与修订，不自动发布文件、启动命令或代签阶段审批。

## 方案图

```mermaid
flowchart LR
  UI[Agent 输出] --> T[Tauri 选择与逐轮授权]
  T --> S[ProjectStore 连续调度]
  S --> A[Assignment 绑定原任务和上轮正文]
  A --> P[独立 CLI 会话]
  P -->|增量| UI
  P -->|成功终态| S
  S --> L[(起止事件及摘要)]
  S -->|最后一次完整交接| UI
```

## 类图

```mermaid
classDiagram
  class ProjectStore {
    +schedule()
    +operation()
  }
  class Assignment {
    +validate()
    +prompt()
    +settle()
  }
  class Schedule {
    completed
    candidate
    feedback
    stopped
  }
  ProjectStore --> Assignment
  ProjectStore --> Schedule
```

## 时序图

```mermaid
sequenceDiagram
  actor U as 用户
  participant T as Tauri
  participant S as Rust 调度
  participant A as 新会话
  U->>T: 连续起草、评审、修订
  T->>S: 锁定项目和版本
  loop 最多三轮
    S->>S: 检查取消、交接、输入预算和活动运行
    S->>T: 本轮实际提示词
    T->>U: 显示材料、程序、费用
    alt 允许
      S->>A: 记录派发并调用
      A-->>T: 流式文本
      A-->>S: 会话终态
      S->>S: 结算事件，仅成功时更新交接
    else 拒绝、异常或取消
      S-->>T: 停止并保留已完成的候选
    end
  end
  S-->>T: 轮次和最后可用的候选
```

## 权限、失败与验收

- 连续任务只接受新任务，整组持项目独占锁和一个可取消编号。每轮沿用起草时明确选中的[知识修订](项目知识中心详细设计.md)，使用独立命令号和临时目录，输入上限沿用单次发送 1 MiB。每次授权只覆盖所见文本。拒绝后不继续，取消信号在授权前后、进程中及结算前检查。
- 复用[角色协作](角色协作详细设计.md)的运行摘要与中断恢复，调度本身不保存明文。用户可另行[保存完整交接](项目与会话管理详细设计.md)。每个已派发节点独立记录起止。拒绝授权不派发，失败保留上一轮完整交接。窗口内可手动接续评审或修订。退出后不自动重放。修订完成后原意见只适用于上版，继续评审需要用户重新发起。
- 验收检查三轮成功、取消、超限、过期版本和中途拒绝。浏览器检查只发一次调度请求、显示进度、恢复可用候选。真实 CLI 通过本机回环服务验证，不请求付费服务。

## 实测记录

0.0.1 在 macOS 本机通过 69 项 Rust 测试、1 项文档测试及 40 项 Chrome 测试。临时 Tauri 副本固定项目选择和原生授权结果，真实 CLI 对接本机模拟响应服务，检查三次交接、六条起止事件、Cargo 编译、两项行为断言、验收归档和历史追踪。未测试付费端点及人工操作系统授权框。
