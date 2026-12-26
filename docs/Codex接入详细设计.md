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

## 流量与时限

执行器按行读取 `codex app-server` 的标准输出，内存占用只取决于单帧大小，因此各上限以正文上限为基准反推，而不是各自为政。文本上限与角色协作、流水线节点共用同一组常量 `specpilot_core::limits`，来由见[多执行器接入](多执行器接入详细设计.md)的“统一的文本上限”：

| 上限 | 取值 | 依据 |
|---|---|---|
| 输入 `PROMPT_LIMIT` | 1 MiB | 任务、候选、评审意见与附加材料的合计 |
| 正文 `REPLY_LIMIT` | 256 KiB | 单轮回复，约 8.7 万个汉字；超出即中止，不把超长输出当作候选 |
| 单帧 | 1 MiB | 终态帧可能携带整份回复并经 JSON 转义，取正文上限的四倍 |
| 总流量 | 128 MiB | Codex 0.180 给每个增量通知另加约 200 字节的 JSON-RPC 封装（单字增量实测 205 字节），256 KiB 正文按最细粒度逐字输出约 54 MiB，再为推理摘要等不计入正文的通知留出余量 |

2026-12-26 之前总流量上限是 2 MiB：需求分析师起草一份约一万字的文档、流式输出约 40 秒就会触顶，读帧线程随 `take()` 读到末尾而退出，界面只显示笼统的「Codex 消息缺失或超过限制。」；固定验证只回一句 `SpecPilot OK`，所以连接检查和模型验证都能通过，真实任务却稳定失败。同一天输入侧的 8192 字节上限与回复侧的 64 KiB 上限一并放开到上表的数值。

时限不再按整轮总时长计算。模型输出可能持续数分钟，持续有帧就不算超时：

| 阶段 | 静默上限 | 总时长上限 |
|---|---|---|
| 连接检查（握手） | 15 秒 | 15 秒 |
| 模型轮次 | 60 秒 | 60 分钟 |

静默指连续收不到任何帧，覆盖首个 token 之前的思考与网络停顿；总时长只是兜底——回复上限在慢速模型上需要近一小时才能写完——期间用户随时可以取消。两处时限由 `Watchdog` 统一计算，Claude、Gemini 与 DeepSeek Harness 的读取循环同样复用；DeepSeek Harness 在模型生成期间不输出事件，收到首帧后取消静默判定，只保留总时长。

```mermaid
flowchart TB
    CLI["Codex app-server · stdout"] -->|按行读取| Reader["读帧线程 read_frames"]
    Reader -->|"单行超过 1 MiB"| Oversize["FrameError::Oversize"]
    Reader -->|"累计 128 MiB"| Exhausted["FrameError::Exhausted"]
    Reader -->|"读取失败或末尾无换行"| Truncated["FrameError::Truncated"]
    Reader -->|正常帧| Loop["run 循环"]
    Loop -->|收到帧| Feed["Watchdog.feed 重置静默计时"]
    Loop -->|"静默 60 秒"| Idle["Codex 响应超时。"]
    Loop -->|"总时长 60 分钟"| Total["Codex 本轮超过最长运行时间"]
    Loop -->|"完成通知前通道断开"| Exit["Codex 在发出完成通知前退出。"]
```

- **失败处理**：读帧线程只在超限和读取失败时经通道报告具体原因；读到输入结束不报错，由调用方结合协议终态判断。`run` 把三种原因与「完成前退出」分别映射成提示，经 `agent_turn` 原样显示在实时输出下方，不再合并成一句「消息缺失」。任何一种中止都由 `Tree` 终止整个进程组，不签收半截正文。
- **回归**：[codex.rs](../crates/specpilot-executor/src/codex.rs) 的 `long_local_stream` 用真实 CLI 连本机回环服务逐字流出三万字（stdout 约 6 MiB，正文 90 KiB），同时超过旧的 2 MiB 流量上限与 64 KiB 回复上限，断言正文完整且状态为 Completed；把 `REPLY_LIMIT` 改回 64 KiB 时该用例失败。`prompt_limit_is_enforced_before_launch` 覆盖三种执行器共用的发送前校验；`reject_oversize`、`total_limit_is_reported` 用小额度覆盖三种读帧原因，`watchdog_resets_on_frames`、`watchdog_total_limit` 覆盖静默重置与总时长兜底。
