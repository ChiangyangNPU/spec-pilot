# SpecPilot 桌面研发工作台

桌面预览从 `0.0.1` 开始。应用和 Rust 内核共用[工作区版本](../../Cargo.toml)。默认从[项目首页](../../docs/研发工作台详细设计.md)打开本机目录，左栏可进入设置。它可以切换主题、调整字号与布局、保存默认运行策略，并在桌面模式中用 [Rust 内核](../../crates/specpilot-core/src/lib.rs) 预览四个阶段的出口动作。环境检查支持[受控 Codex 验证](../../docs/Codex接入详细设计.md)。选择项目后，点击「刷新记录」查看[项目运行历史](../../docs/项目运行与恢复详细设计.md)，可执行清单检查或[文档门禁核对](../../docs/文档契约与门禁详细设计.md)。目前支持单文件 Rust CLI 与[多文件 Cargo 单包](../../docs/Cargo工程执行详细设计.md)（无依赖、标准目录、含已存在的 src/main.rs），以及[多包工作区](../../docs/Cargo工作区执行详细设计.md)（显式成员、唯一 CLI、仅本地 path 依赖），其他项目形态见[产品规划](../../specpilot-tauri-product-design.md)。

## 首次跑通工作台

1. 准备本机 Rust 工具链与链接器。将[可运行示例](../../examples/rust-echo/README.md)复制到一个临时目录，在「项目首页」打开副本。用「运行中心」新建运行。
2. 在「需求编辑」核对磁盘原文，需要修改时保存本机草稿，确认后再发布。「阶段审批」只检查正式文件。核对需求、约束、设计、任务和用例，分别提交需求确认和设计审阅。
3. 进入「研发流水线」，在文件下拉框查看或编辑当前阶段材料。可以手写，也可用「准备 Agent 任务」生成可编辑的输入。核对正文与外发范围后再单独授权，完成后在原文件页载入候选，逐行[审阅差异](../../docs/候选变更审阅详细设计.md)后再发布。修改多份文件可以逐份「加入变更集」，在[多文件变更集](../../docs/多文件变更集详细设计.md)核对全部差异后一起发布。暂存仅限当前窗口，中断恢复原文暂存于本机项目库。需要[角色协作](../../docs/角色协作详细设计.md)时，在 Agent 页发起独立评审，再交回作者修订。也可以使用[连续调度](../../docs/Agent连续调度详细设计.md)按顺序完成三轮会话。每次模型请求都需授权，输出保留在当前窗口。若不使用模型，整个示例可离线运行。
4. 核对源码、T1、工时和非功能要求，填写审阅意见并执行。只运行信任的源码，临时目录不提供系统级沙箱。授权的行为测试会写入或替换 docs/06-test-report.md。逐阶段或单步策略先审批编码，再到流水线启动测试。
5. 测试失败时在流水线发布修复、填写根因并重新验证。暂停或熔断后提交新指引。通过后在「阶段审批」验收，在「运行中心」展开验收事件查看历史副本。本机数据库明文保存需求版本和已签收的模板文件。

6. 在[追踪矩阵](../../docs/追踪矩阵详细设计.md)查找 FR、任务或源码路径。用独立注释 `// specpilot: T1` 在 src 下关联编码任务。运行中心可打开每次交付的历史矩阵。

![项目首页示例](docs/workbench.png)

[架构设计](../../docs/架构设计.md) · [设置与主题](../../docs/设置与主题详细设计.md) · [运行策略](../../docs/运行策略详细设计.md) · [应用更新](../../docs/应用更新详细设计.md) · [开发规范](../../docs/开发规范.md) · [打包发布](../../docs/打包发布.md)

| 浅色与松石配色 | 深色与松石配色 |
|---|---|
| ![浅色设置窗口](docs/light.png) | ![深色设置窗口](docs/dark.png) |

## 使用

在仓库根目录用已安装的 Rust 工具链启动。构建需要本机 Tauri 2 开发环境。macOS 需要 Xcode 命令行工具，Windows 需要 MSVC 构建工具和 WebView2，Ubuntu 的依赖见[桌面 CI](../../.github/workflows/desktop.yml)。

```sh
cargo run --locked -p specpilot-desktop
```

桌面模式由 Rust 将七项偏好保存在应用配置目录的 `settings.json`，首次运行可导入旧版 WebView 偏好。macOS 目录为 `~/Library/Application Support/app.specpilot.desktop`，Windows 为 `%APPDATA%\app.specpilot.desktop`。恢复默认只影响当前分类。损坏或不支持的配置会保留原件并显示提示。

也可以直接打开 [ui/index.html](ui/index.html) 体验浏览器界面。浏览器单独使用 localStorage。原生标题栏同步和 Rust 的阶段预览仅在桌面模式下可用。

前端使用 HTML、CSS 和原生 JavaScript。Tauri 直接嵌入 `ui/`。运行桌面应用无需 Node.js、Python、外部 Agent 或相邻工程。Node.js 用于界面测试和调用项目锁定的打包工具。

## 本地检查

仓库根目录执行以下命令。默认的 `cargo test` 只跑独立内核，`--workspace` 包含桌面。

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings -D clippy::missing_docs_in_private_items
cargo test --workspace --locked
cargo doc --workspace --locked --no-deps --document-private-items
cargo build --workspace --locked
```

浏览器测试在 `apps/desktop/` 目录运行。

```sh
npm ci --ignore-scripts
npm run check
npx playwright install chromium
npm test
```

已安装 Google Chrome 的 macOS 或 Linux 开发机也可使用 `BROWSER_CHANNEL=chrome npm test`，省略浏览器下载。

## 环境检查

进入「环境检查」点击“开始检查”，查看本机的 Git、Codex CLI、Docker 入口及配置目录写入结果。只在当前窗口展示，不执行工具。详细边界见[环境检查设计](../../docs/环境检查详细设计.md)。

同页的“运行样例”启动 [Rust 执行器自检](../../docs/单节点执行详细设计.md)。内置待办含换行符，约两秒后应显示退出码 2 和对应错误。可在运行时点击“取消运行”。执行器不会调用上面发现的工具、读取项目内容或改变门禁。

“查看记录”从本机应用数据目录的 `probes.sqlite3` 读取最近五次尝试。异常关闭后，未记录结果的尝试显示为中断，需主动重新运行。恢复默认设置不清理运行记录。详见[自检记录与中断恢复](../../docs/自检记录与中断恢复详细设计.md)。

![环境检查示例](docs/environment.png)

## 项目预检

选择「项目预检 → 选择目录」，选中仓库里的 `examples/todo-cli`，可查看六份阶段文档、项目约束、复盘与变更目录。更换目录时取消选择会保留原结果。“清除结果”只清除当前窗口的展示。完整范围见[项目预检设计](../../docs/项目预检详细设计.md)。

![项目预检示例](docs/project.png)

## 关于与更新

在桌面设置中查看当前版本，手动检查更新或开启下次启动检查（默认关闭）。发现新版后可先阅读更新说明，确认后才下载和安装。开发构建只检查，macOS 请先将应用拖入“应用程序”。首次发布清单前，检查可能提示更新源暂不可用。见[应用更新设计](../../docs/应用更新详细设计.md)。

![关于与更新界面示意](docs/updates.png)

## 测试安装包

在 `apps/desktop/` 执行 `npm ci --ignore-scripts` 后，在 macOS 运行 `npm run dist:tauri:mac`，在 Windows 运行 `npm run dist:tauri:win`。产物位于仓库根 `target/release/bundle/`。macOS 测试包使用临时签名，Windows 脚本未配置发布者证书。更新包由维护者在本机单独签名，开发者账号为可选项。完整步骤见[打包发布](../../docs/打包发布.md)。

## 当前边界

- 外观跟随系统或固定深浅色。松石、靛蓝、暖砂三套配色可独立切换。外观效果使用静态示例。只有用户主动选择项目时才检查该目录内的文件标记。
- 设置页保存本机策略偏好并演示阶段出口，新建运行时固定策略。策略页不会启动 Agent、代签审批或改动项目。环境检查页的 Codex 验证需要单独授权。
- 终端仍按[原有 Skill 说明](../../README.md)使用。现有终端 Python 工具与桌面程序没有调用关系。

## 修复预算

在「运行策略 → 修复熔断演练」选择连续失败、重复根因、环境阻塞或回归通过。每次用生产状态机从头回放内置数据，不修改项目记录。真实修复由受信 Rust 运行层提交测试与变更证据。当前预览未自动启动项目源码修复。项目存在暂停或熔断记录时，在「项目预检 → 刷新记录」核对历史并提交新指引。详见[修复规则](../../docs/缺陷修复与熔断详细设计.md)。
