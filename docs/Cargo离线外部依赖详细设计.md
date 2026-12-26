# Cargo 离线外部依赖

第 7 步扩展[单包模板](Cargo工程执行详细设计.md)。目标项目为标准 Rust CLI，显式依赖已审核的 crates.io 纯 Rust 库。开发者在可信环境使用 Cargo 准备锁文件与 vendor 目录。工作台只读取本机文件，不更新锁、不使用个人 Cargo 配置或下载缺失项。多包工程沿用[本地成员依赖](Cargo工作区执行详细设计.md)。

## 方案图

```mermaid
flowchart LR
  P[开发者在可信环境准备依赖] --> V[锁文件及 vendor]
  V --> W[工作区白名单和逐文件核对]
  M[单包清单与项目代码] --> W
  W --> S[只读依赖与项目快照]
  S --> R[审批和修订摘要]
  S --> T[临时目录]
  T --> C[宿主固定目录源及锁定离线构建]
  C --> B[单测和冻结行为用例]
  B --> D[(本机证据及交付)]
```

## 类图

```mermaid
classDiagram
  Source --> CargoLayout
  Source --> Vendor
  Vendor --> Checksums
  CargoLayout --> Vendor
  RustRunner --> Source
  ProjectStore --> Source
  class Vendor {
    parse()
    load()
    verify()
  }
  class Source {
    package()
    entries()
    project_entries()
    vendored()
    editable()
  }
  class Checksums {
    package
    files
  }
```

## 时序图

```mermaid
sequenceDiagram
  actor U as 开发者
  participant S as 工作区
  participant P as 项目库
  participant R as Rust执行器
  participant C as Cargo
  U->>S: 打开单包工程
  S->>S: 核对版本、锁、校验文件和库源码
  alt 依赖缺失或格式不支持
    S-->>U: 提示准备方式，保留项目及上次运行
  else 输入可用
    S-->>P: 返回含依赖的有序快照
    U->>P: 核对来源并授权
    P->>R: 复读匹配后交付快照
    R->>C: 临时目录内锁定且离线执行
    alt 中断或输入漂移
      R-->>P: 不建立新通过证据
      U->>P: 重开并重新授权
    else 观测通过
      C-->>R: 命令结果和可执行文件
      R-->>P: 测试和行为证据
      U->>P: 再次核对全部输入并签收
    end
  end
```

## 数据和故障

- 仅无 workspace 的单包，直接依赖写作 `itoa = "=1.0.18"`，至多 64 个独立库（`DEPENDENCY_LIMIT`，旧值 8 个），要求锁文件 v3 或 v4。只接受默认 crates.io 与同名 vendor 子目录。拒绝 Git、改名、启用特性、传递依赖、构建脚本、过程宏和非标准库入口。未启用的可选依赖和库自身开发依赖不进入锁图。其他布局维持原边界。
- 核对锁内包摘要与 vendor 校验表一致并逐文件计算 SHA-256。仅复制列出的普通 UTF-8 文件和校验表，拒绝越界路径、链接、特殊文件、大小写冲突。单文件沿用 `FILE_LIMIT`（64 MiB，旧值 1 MiB）；工程 64 MiB 和 4096 个文件（`PROJECT_LIMIT`、`PROJECT_FILES`，旧值 4 MiB 和 128 个文件）与工作区共用同一份预算，见[多执行器接入](多执行器接入详细设计.md)的“统一的文本上限”。校验表用于发现漂移，不能证明第三方库可信，使用者需审核来源、许可证和代码。临时副本不构成系统沙箱。
- Cargo.lock 与 vendor 文件纳入签收、执行、断点、归档和变更清单。依赖只读，不能代替实际项目任务标注。由宿主向临时副本写入固定的目录源配置，全部 Cargo 命令使用 `--offline --locked`。工作区无新增设置。沿用已有有序快照结构，旧版工作台不能校验新增依赖布局。历史本地成员即使位于 vendor 同名目录也保持原语义。
- 断网缺包时在可信环境补齐后刷新。外部修改使旧证据不可签收。中断后旧记录按既有规则保留，重新执行须另行授权。

## 验收

以回显示例副本为根，创建标准单包，增加一项用 itoa 格式化整数的单测。使用受信工具链生成 Cargo.lock，执行 `cargo vendor --locked vendor`。依赖在缓存时可加 `--offline`。无需复制 Cargo 输出的配置。验证首次缺包、补齐、只读、错误摘要、未授权链接、取消、重开、真实编译测试、签收漂移及移除 vendor 后回放。三平台 CI 用已缓存的同版 itoa 运行，测试仅在临时目录内准备工程。

## 验证记录

0.0.1 在 macOS arm64 实测 itoa 1.0.18。使用离线 Cargo 生成锁和目录源，缺包、改写、链接、取消和锁文件漂移都被阻断，重新打开后通过真实 check、build、单元测试、两条行为断言和归档回读。全工作区 140 项 Rust 测试、1 项文档示例、87 项 Chrome 界面用例、7 项构建脚本用例、199 幅 Mermaid、工作流语法、Clippy、Rustdoc 和构建通过。Windows x64 本机仅交叉检查 core、contracts、workspace。另在本机复现并修复前次 Windows CI 的 CRLF 断言。远端平台结果按提交单独核对。
