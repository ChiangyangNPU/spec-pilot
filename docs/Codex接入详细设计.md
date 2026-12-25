# Codex 接入

对应[产品设计第 16、17 节](../specpilot-tauri-product-design.md)。环境检查页提供两项明确动作。连接检查只建立一次临时只读会话。模型验证另行同意后，仅发送固定的“仅回复 SpecPilot OK，不调用工具。”，可能产生费用。任何一项都不提供项目文件、任意命令或自定义提示入口。

研发运行另有[Agent 输出](研发工作台详细设计.md)入口，使用独立的用户文本授权。下文描述设置中的检查动作。

## 方案图

```mermaid
flowchart LR
    UI[环境检查 / Agent 页] -->|动作和编号| H[Tauri]
    H -->|单次授权| I[Installation.execute]
    I -->|仅模型轮次| R[解析供应商与密钥]
    R -->|只读| F[宿主 OPENAI_API_KEY 或<br/>~/.codex/config.toml + auth.json]
    R -->|一次性环境变量 SPECPILOT_PROVIDER_KEY| W[Workspace 隔离临时 CODEX_HOME]
    I --> W
    W --> T[Tree]
    T <-->|有界 JSON 行| C[Codex App Server]
    C -->|仅模型验证| P[OpenAI 兼容供应商<br/>OpenAI 或 CC Switch/DeepSeek]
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

按照本机 `codex app-server generate-json-schema` 的 v1 初始化、v2 会话和轮次格式验证。每次独立临时 HOME 和 CODEX_HOME，**不继承**用户 CODEX_HOME 目录本身，因此不会加载用户的 MCP 服务、插件、会话历史、项目信任与 `model_catalog_json`。

模型凭证按以下顺序解析（2026-12 起支持，见 `specpilot_executor::codex::resolve_model_provider`）：

1. 宿主进程存在非空 `OPENAI_API_KEY` 时，沿用官方 OpenAI Responses 端点（既有行为）；
2. 否则只读解析宿主真实 `~/.codex/config.toml`（父进程设置了 `CODEX_HOME` 时以其为准）：取顶层 `model_provider`、`model` 与 `[model_providers.<id>]` 的 `name/base_url/wire_api/env_key/experimental_bearer_token`，用于支持 CC Switch 写入的 DeepSeek 等 OpenAI 兼容供应商；
3. 密钥顺序为供应商表的 `experimental_bearer_token` → `env_key` 指向的宿主环境变量 → `~/.codex/auth.json` 的 `OPENAI_API_KEY`（仅 API Key 模式，不读取 ChatGPT OAuth 令牌）；
4. 三者均缺失时返回可操作的中文错误，不启动模型进程。

解析出的供应商以固定 id `specpilot` 通过 `-c` 覆盖注入（含 `model_provider`、可选 `model` 与内联 `model_providers.specpilot` 表），密钥改经一次性环境变量 `SPECPILOT_PROVIDER_KEY` 传给子进程，不出现在命令行参数、日志、IPC 事件或临时目录中。TOML 配置使用 `toml` crate 解析为最小投影（不拒绝其他未知字段），动态值经 TOML 基本字符串转义。不会保存凭证、原始响应或标准错误。选择可信的本机安装后再运行。拒绝未知服务端请求，不开启自动批准。CLI 自身行为不受强沙箱保证。

执行 `cargo test -p specpilot-agent -p specpilot-executor` 和桌面浏览器回归。交互用模拟通知覆盖串号、拒绝、取消与错误。安装受支持的 CLI 时以 `SPECPILOT_CODEX_TEST=1` 运行连接测试；以 `SPECPILOT_CODEX_MODEL_TEST=1` 运行一次真实固定模型轮次（可能产生少量费用）。macOS 上实测 0.180.0 创建只读临时会话；**2026-12-25 在 Windows 11 + Codex CLI 0.180.0（npm 原生包）+ CC Switch 配置的 DeepSeek（`deepseek-v4-flash`，`wire_api="responses"`）上，经隔离 CODEX_HOME 与上述凭证注入完成真实 turn，收到 `item/agentMessage/delta` 与 `turn/completed`，固定回复逐字匹配**。其他供应商、线路协议（`chat`）与安装版本仍须另外核验。

另用真实 CLI 和仅监听本机回环地址的模拟 Responses 服务验证了 turn/start、增量、turn/completed 和正常退出。该测试不使用用户凭证，不调用付费模型。
