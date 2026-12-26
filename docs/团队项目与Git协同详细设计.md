# 团队项目与Git协同

一个项目空间对应一份需求历史。打开项目后手动选择连接文件。作者可以继续仅分享摘要，也可选择「关联 Git 提交并分享」。后者要求正式需求与本机 HEAD 中的原始文件逐字相同。服务只能校验标识格式与权限，不能证明远端仓库归属或客户端诚实。首版不绑定分支或托管商，不上传仓库地址、源码和原文。

## 方案与职责

```mermaid
flowchart LR
  U[项目首页] -->|选择分享方式| T[Tauri 项目锁与原生确认]
  T -->|显式授权| G[本机 Git 只读对象]
  T --> D[正式需求]
  T -->|摘要及可选提交号| S[自托管服务]
  S --> E[(空间事件)]
  R[评审人本机] -->|手动核对| S
  R --> B[本人仓库与需求]
```

```mermaid
classDiagram
  class Session {
    version
    commit
    sync()
  }
  class Repository {
    requirement_commit()
  }
  class Entry {
    revision
    commit
    valid()
  }
  class Service {
    exchange()
  }
  Session --> Repository
  Session --> Entry
  Service --> Entry
```

## 操作与失败

```mermaid
sequenceDiagram
  actor A as 发布人
  participant D as 桌面 Rust
  participant G as 本机 Git
  participant S as 团队服务
  A->>D: 授权读取选定项目
  D->>G: 解析 HEAD 和固定需求对象
  alt 文件不同或对象不可用
    D-->>A: 请检查提交及换行
  else 内容完全相符
    D->>A: 确认目标、摘要和完整提交号
    A->>D: 同意
    D->>G: 再读 HEAD 和对象
    D->>S: 未漂移才发布
    S-->>D: 带提交号的事件
  end
  A->>D: 指派或评审人作出决定
  D->>G: 确认后在各自仓库核验同一提交和文件
  D->>S: 通过核验后按所见事件号提交
```

- `PublishGit` 只接收版本号和摘要。桌面从可信根读取 HEAD，拒绝替换对象、缺失对象和内容差异。读取正式需求按单文件上限（`FILE_LIMIT`，64 MiB）进行，不受窗口显示上限约束，大文档同样能核对。确认前后重新取值。指派和评审使用原生会话内的提交号，可在其他分支上核验已存在的提交。若未取得对象，用户先通过团队原有渠道同步并重新核对。仅阅读空间不调用 Git。
- `Publish.commit` 可空，非空为完整 40 或 64 位小写十六进制对象号。SQLite v3 在事件中增加可空的 `git_commit`，指派、决定和撤权继承它。v1、v2 停服备份后显式升级，旧记录保持空值。相同需求摘要禁止重复发布，关联需在分享新修订时选择。切换项目或断开清除会话，无新增偏好。
- 验收用临时仓库提交需求，检查未提交差异、提交变动、失效对象、拒绝授权、改派和撤权。无 Git 的旧流程需继续可用。通过原生桥检查页面只传授权意图。

## 本次验证

0.0.1 在 macOS arm64 通过 143 项 Rust 测试、1 项文档示例、88 项 Chrome 界面回归、7 项构建脚本测试及 202 幅 Mermaid 渲染。工作区格式、Clippy、Rustdoc、构建、文档链接和工作流检查通过。隔离的 Tauri 副本用测试选择与确认替身连接真实本机服务。发布、指派、通过和撤权四条记录均保留同一长度的完整 Git 号。未连接外部托管商或部署公网。
