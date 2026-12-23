# Codex 接入

对应[产品设计第 16、17 节](../specpilot-tauri-product-design.md)。环境检查页提供两项明确动作。连接检查只建立一次临时只读会话。模型验证另行同意后，仅发送固定的“仅回复 SpecPilot OK，不调用工具。”，可能产生费用。任何一项都不提供项目文件、任意命令或自定义提示入口。

研发运行另有[Agent 输出](研发工作台详细设计.md)入口，使用独立的用户文本授权。下文描述设置中的检查动作。

## 方案图

```mermaid
flowchart LR
    UI[环境检查] -->|动作和编号| H[Tauri]
    H -->|单次授权| W[Workspace]
    W --> T[Tree]
    T <-->|有界 JSON 行| C[Codex App Server]
    C -->|仅模型验证| O[OpenAI]
    T --> A[Codex 适配器]
    A -->|版本和协议结果| UI
```

## 类图

```mermaid
classDiagram
    Adapter <|.. Codex
    Codex --> Phase
    Codex --> Step
    class Codex {
        +start()
        +receive(frame)
        +cancel()
        +finish(success)
    }
    class CodexReport {
        +version
        +status
        +output
    }
    CodexState --> CodexReport
    CodexState --> Tree
```

## 时序图

```mermaid
sequenceDiagram
    participant U as 用户
    participant H as 桌面
    participant A as Codex
    participant C as app-server
    U->>H: 选择检查类型
    H->>A: 启动独占执行
    A->>C: initialize
    C-->>A: userAgent
    A->>C: initialized 和 thread/start
    C-->>A: 核对只读、无工具网络和审批策略
    alt 只检查连接
        A-->>H: 会话已建立
    else 已同意模型验证
        A->>C: turn/start
        C-->>A: 增量和完成事件
        opt 收到权限请求或用户取消
            A->>C: 拒绝或 turn/interrupt
            H->>H: 到期清理进程树
        end
    end
    H-->>U: 核对进程和协议结果
```

## 边界和验收

按照本机 `codex app-server generate-json-schema` 的 v1 初始化、v2 会话和轮次格式验证。每次独立临时 HOME 和 CODEX_HOME，默认不复用登录文件、MCP 配置或历史。联网验证仅使用宿主进程已配置的 OPENAI_API_KEY，缺少则阻塞。不会保存凭证、原始响应或标准错误。选择可信的本机安装后再运行。拒绝未知服务端请求，不开启自动批准。CLI 自身行为不受强沙箱保证。

执行 `cargo test -p specpilot-agent -p specpilot-executor` 和桌面浏览器回归。交互用模拟通知覆盖串号、拒绝、取消与错误。安装受支持的 CLI 时以 `SPECPILOT_CODEX_TEST=1` 运行连接测试。macOS 上实测 0.180.0 创建只读临时会话。真实付费模型与其他安装版本须另外核验。

另用真实 CLI 和仅监听本机回环地址的模拟 Responses 服务验证了 turn/start、增量、turn/completed 和正常退出。未使用用户凭证，未调用付费模型。
