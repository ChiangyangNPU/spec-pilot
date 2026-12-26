# SpecPilot Desktop Engineering Docs

[中文](README.md) | **English**

[Product design](../specpilot-tauri-product-design.md) describes goals and the roadmap. [Running the app](../apps/desktop/README.md) covers launch commands and screenshots. The design documents below are grouped and numbered by topic; each one explains the scope and acceptance method of a workbench feature. **The documents themselves are written in Chinese** — this index translates their titles and guiding questions. Numbers express a reading path only; they do not imply dependencies between documents. File names stay stable, and new documents append to the end of their group.

## 1. Overview & conventions

| # | I want to understand | Start with |
|---|---|---|
| 1.1 | Product progress, external-plugin trade-offs, and what to accept next | [Product progress & development order](../specpilot-tauri-product-design.md#progress) |
| 1.2 | How the workbench, Rust core and terminal Skill coexist | [Architecture design](架构设计.md) |
| 1.3 | How runs, artifacts, operators and review decisions relate | [Unified domain model, approvals & audit](统一领域模型与审批审计详细设计.md) |
| 1.4 | Which diagrams a new feature needs and how to write method comments | [Development conventions](开发规范.md) |

## 2. Workbench & project management

| # | I want to understand | Start with |
|---|---|---|
| 2.1 | Using the project home page, runs and approvals | [Development workbench](研发工作台详细设计.md) |
| 2.2 | Continuing from the home page; opening collaboration and orchestration | [Workbench navigation & editor layout](工作台导航与编辑布局详细设计.md) |
| 2.3 | Phase-aware continue, quick search, cross-page task view and keyboard operation | [Quick navigation & task feedback](工作台快捷导航与任务反馈详细设计.md) |
| 2.4 | Selecting a project and recognizing existing stage documents | [Project preflight](项目预检详细设计.md) |
| 2.5 | Recent projects, session history, task resume and context cleanup | [Projects & sessions](项目与会话管理详细设计.md) |
| 2.6 | Resuming pipeline nodes; verifying generations and events | [Run resume & recovery](项目运行与恢复详细设计.md) |
| 2.7 | Viewing local and team todos | [Todo center](项目待办中心详细设计.md) |
| 2.8 | Summaries of phases, run distribution, pending approvals, defect trends and node durations | [Workbench dashboard](研发工作台仪表盘详细设计.md) |
| 2.9 | Where themes are restored, where preferences live, what if the file is corrupt | [Settings & themes](设置与主题详细设计.md) |
| 2.10 | Confirming the machine can find dev tools and write to the config directory | [Environment checks](环境检查详细设计.md) |
| 2.11 | Verifying build commit, time and type; checking for and installing new versions | [App updates](应用更新详细设计.md) |

## 3. Four-phase execution & artifacts

| # | I want to understand | Start with |
|---|---|---|
| 3.1 | How automatic flow, per-phase approval and manual stepping decide the next move | [Run strategy](运行策略详细设计.md) |
| 3.2 | Capturing real exit codes; handling cancellation and timeouts | [Single-node execution](单节点执行详细设计.md) |
| 3.3 | Saving self-check records and identifying app interruptions | [Self-check logs & interruption recovery](自检记录与中断恢复详细设计.md) |
| 3.4 | Bounding materials, authorization and the process tree | [Controlled execution](受控执行详细设计.md) |
| 3.5 | Check, build, unit-test and native human-approval nodes | [Controlled commands & manual approval nodes](受控命令与人工审批节点详细设计.md) |
| 3.6 | Running a multi-file Rust project | [Cargo project execution](Cargo工程执行详细设计.md) |
| 3.7 | Running a Cargo workspace with multiple local packages and dependencies | [Cargo workspace execution](Cargo工作区执行详细设计.md) |
| 3.8 | Preparing external crates and locking offline execution | [Cargo offline external dependencies](Cargo离线外部依赖详细设计.md) |
| 3.9 | Branch switching, independent worktrees, per-file staging and authorized local commits | [Git working tree](Git工作区详细设计.md) |
| 3.10 | Verifying document references, dependencies and real evidence | [Document contracts & gates](文档契约与门禁详细设计.md) |
| 3.11 | Tracing from requirements back to source, cases and historical results | [Traceability matrix](追踪矩阵详细设计.md) |
| 3.12 | Comparing requirement-to-upstream relations across the workspace or two acceptances | [Requirement change impact analysis](需求变更影响分析详细设计.md) |
| 3.13 | Reviewing candidates against on-disk differences | [Candidate change review](候选变更审阅详细设计.md) |
| 3.14 | Reviewing and publishing multiple candidates at once; recovering from an unexpected interruption | [Multi-file change sets](多文件变更集详细设计.md) |
| 3.15 | When a fix counts as failed; how to continue after an interruption or a tripped breaker | [Defect repair & circuit breaker](缺陷修复与熔断详细设计.md) |

## 4. Agents, executors & knowledge

| # | I want to understand | Start with |
|---|---|---|
| 4.1 | Choosing Codex, Claude Code, Gemini CLI or DeepSeek Harness for local checks, one-shot tasks and continuous scheduling | [Multi-executor integration](多执行器接入详细设计.md) |
| 4.2 | Verifying a Codex session and cancelling one request | [Codex integration](Codex接入详细设计.md) |
| 4.3 | Verifying events and terminal states after swapping the Agent | [Agent adapters & mock CLIs](Agent适配与模拟CLI详细设计.md) |
| 4.4 | Role handoff and independent session review | [Role collaboration](角色协作详细设计.md) |
| 4.5 | Project roles, prompt templates and executor selection | [Agent role center](Agent角色中心详细设计.md) |
| 4.6 | Scheduling drafting, review and revision in sequence | [Continuous agent scheduling](Agent连续调度详细设计.md) |
| 4.7 | Handing off design and coding candidates automatically; entering the change set after per-round approval | [Automatic stage-artifact handoff](阶段产物自动交接详细设计.md) |
| 4.8 | Search, pagination, renaming, pinning and archiving | [Agent session organization](Agent会话整理详细设计.md) |
| 4.9 | Managing project knowledge, frozen revisions and selective Agent access | [Project knowledge center](项目知识中心详细设计.md) |
| 4.10 | Local document preview, categories, full-text search and reference lists | [Knowledge document import & references](知识文档导入与引用详细设计.md) |

## 5. Flow orchestration & visualization

| # | I want to understand | Start with |
|---|---|---|
| 5.1 | Orchestrating pre-run checks, conditional branches and templates, frozen per run | [Visual pipeline](可视化流水线详细设计.md) |
| 5.2 | Configuring extra reviews per phase; verifying frozen versions and automatic-flow boundaries | [Four-phase visual orchestration](四阶段可视化编排详细设计.md) |
| 5.3 | Naming, history comparison, copy-as-draft and cross-project template package import/export | [Flow template center](流程模板中心详细设计.md) |
| 5.4 | Unified built-in node interfaces, categorized search, config panels and permission notes | [Node registry](节点注册中心详细设计.md) |
| 5.5 | Reusing read-only Agent nodes in a project; typed parameters and named I/O mappings | [Declarative custom nodes](声明式自定义节点详细设计.md) |
| 5.6 | Authorizing role tasks on demand within a frozen flow and viewing output | [Generic Agent node](通用Agent节点详细设计.md) |
| 5.7 | Nesting subflows from in-project versions with all dependencies frozen | [Subflows](子流程详细设计.md) |
| 5.8 | Batch-scheduling read-only Agents by dependencies and per-level concurrency caps | [Parallel scheduling](并行调度详细设计.md) |
| 5.9 | Saving local checkpoints on demand; resuming after review or retrying a chosen node | [Node retry & checkpoint resume](节点重试与断点恢复详细设计.md) |
| 5.10 | Locating flow errors and simulating conditional branches | [Pipeline draft diagnostics](流水线草稿诊断详细设计.md) |
| 5.11 | Stepping, pausing and inspecting node input/output | [Pipeline node debugger](流水线节点调试器详细设计.md) |
| 5.12 | Showing run progress, durations, input scope, output and failure reasons on the frozen graph | [Pipeline run visualization](流水线运行可视化详细设计.md) |
| 5.13 | Locating by event, frame-by-frame playback, verifying historical credentials and the frozen graph | [Run history replay](运行历史回放详细设计.md) |
| 5.14 | Querying sanitized records by run, attempt, status and node path | [Node log center](节点执行日志中心详细设计.md) |
| 5.15 | Dragging, connecting and disconnecting, zooming, undo and redo | [Canvas interaction editing](画布交互编辑详细设计.md) |
| 5.16 | Restoring position, zoom, scroll and groups per project/template version; group moves and auto-arrange | [Canvas layout & grouping](画布布局与分组详细设计.md) |

## 6. Team collaboration

| # | I want to understand | Start with |
|---|---|---|
| 6.1 | Managing multiple project spaces and members | [Team project management](团队项目管理详细设计.md) |
| 6.2 | Opting a project into the optional team service | [Self-hosted shared workspace](自托管共享工作空间详细设计.md) |
| 6.3 | Linking Git commits and team revisions | [Team projects with Git](团队项目与Git协同详细设计.md) |
| 6.4 | Assigning reviewers; handling returns and revoking authority | [Team requirement review](团队需求评审详细设计.md) |
| 6.5 | Citing comments, resolving blockers and re-review after fixes | [Team review loop](团队评审闭环详细设计.md) |
| 6.6 | Discussing a requirement version or a specific item | [Team review comments](团队评审评论详细设计.md) |

## 7. Build & release

| # | I want to understand | Start with |
|---|---|---|
| 7.1 | Keeping only the latest verified bundle, cleaning compile caches and finding archives | [Build artifact management](构建产物管理详细设计.md) |
| 7.2 | Building, verifying and releasing on macOS / Windows | [Packaging & release](打包发布.md) |

Class diagrams in the documents mark JS modules and Rust modules as `module` to express the operations they expose; code can still use functions and enums. When reading a diagram, follow the call direction to trace responsibilities, and follow sequence diagrams to check side effects and failure branches.
