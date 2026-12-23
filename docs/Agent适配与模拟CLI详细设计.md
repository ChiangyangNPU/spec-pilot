# Agent 适配与模拟 CLI

对应[产品设计第 16 节](../specpilot-tauri-product-design.md)。在没有模型、账号和网络时，开发者也能验证一次独立任务。每次创建一个适配器，绑定一个正整数执行编号。每行一个 JSON 对象。提供商引用只用于关联，不能作为下一步授权。

## 方案

```mermaid
flowchart LR
    Host[Rust 调用方] -->|任务和执行编号| A[Adapter]
    A -->|标准输入帧| C[独立模拟 CLI]
    C -->|标准输出帧| A
    A -->|有序事件| Host
    A -->|关联错误或中断| Stop[停止接收]
    C -->|退出码| Host
```

## 类型和边界

```mermaid
classDiagram
    class Adapter {
        <<interface>>
        +start() Step
        +receive(frame) Step
        +cancel() Step
        +finish(success) Result
    }
    Adapter <|.. Mock
    Mock --> Task
    Mock --> Status
    Adapter --> Step
    Step --> Event
```

Step 同时携带需要发送的帧、标准化业务事件与可选终态。调用方先发送回复，再关闭输入。每个实例串行消费。错误后丢弃实例，流中断或非零退出都不可签收。未获授权的工具请求直接拒绝。模拟器不执行工具、不记录提示、不访问项目。模拟协议不是桌面命令，进程生命周期由执行器另管。

## 正常与异常

```mermaid
sequenceDiagram
    participant H as 调用方
    participant M as Mock
    participant C as 模拟 CLI
    H->>M: start
    M->>C: 发送任务
    C-->>M: 会话和进度
    alt 请求授权
        M->>C: 拒绝请求
        M-->>H: Denied
    else 取消
        H->>M: cancel
        M->>C: 中断
    else 正常结束
        C-->>M: 完成
        H->>M: finish 校验进程状态
    end
```

## 验收

运行 `cargo test -p specpilot-agent`。通过真实子进程核对中文换行、正常流和授权拒绝。注入串号、乱序、缺失终态、重复结束、异常退出和取消后的迟到帧，均不得伪造完成。无需设置或数据库。
