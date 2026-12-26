# 多包 Cargo 工作区执行与追踪

关联[产品设计](../specpilot-tauri-product-design.md)第 21 节。
扩展[单包模板](Cargo工程执行详细设计.md)。选择含 Cargo.toml 的根目录。支持一个 CLI 与多个库、虚拟工作区或同时作为包的根目录、成员内模块和集成测试。所有成员源码都可通过[变更集](多文件变更集详细设计.md)编辑。清单只读，不下载依赖，不执行 build.rs。

## 方案图

```mermaid
flowchart LR
  V[桌面流水线] --> S[Source 按清单枚举]
  S --> L[清单与本地依赖核验]
  L --> P[全量候选与文件编号]
  P --> U[Tauri 确认程序及范围]
  U --> R[RustRunner 临时副本]
  R --> B[离线构建唯一 CLI]
  B --> T[离线编译所有成员测试]
  T --> E[逐个测试程序和冻结断言]
  E --> A[审批与历史归档]
  A --> M[按成员源码追踪任务]
```

## 类图

```mermaid
classDiagram
  class Source {
    +load()
    +package()
    +entries()
    +publish()
  }
  class CargoLayout {
    members()
    verify()
    dependency()
  }
  class RustRunner {
    +verify()
  }
  class ProjectStore {
    +pipeline()
    +trace()
    +delivery()
  }
  ProjectStore --> Source
  Source --> CargoLayout : cargo 模块函数
  RustRunner --> Source
```

## 时序图

```mermaid
sequenceDiagram
  actor U as 用户
  participant S as 工作区
  participant R as 执行器
  participant C as 本机 Cargo
  U->>S: 选择工作区根目录
  S->>S: 解析显式成员并逐层检查目录
  alt 越界、链接、缺失或多个主入口
    S-->>U: 阻止执行
  else 已确定唯一 CLI 和完整源码
    S-->>U: 展示路径、内容与摘要
    U->>R: 授权本次执行
    R->>S: 复核快照
    R->>C: 指定包构建并编译工作区测试
    loop 每个测试程序
      R->>R: 收集退出码与执行摘要
    end
    alt 任一测试失败或被忽略
      R-->>U: 保留诊断，不签发证据
    else 全部通过
      R->>R: 对唯一 CLI 执行冻结用例
      R-->>U: 绑定所有成员版本的结果
    end
  end
```

## 输入、权限与失败

- 根清单显式列出 1 至 256 个成员目录（`MEMBER_LIMIT`，旧值至多 16 个），允许 resolver 2 或 3。每个包沿用标准布局、独立声明 2021 或 2024 版次。唯一主入口为某包的 src/main.rs。库需要 src/lib.rs。普通及开发依赖只允许以 path 精确指向已列举的同名库。只接受相对路径，不能离开根目录。禁止通配符、嵌套工作区、额外目标、远程源、构建脚本和清单继承。
- 仅复制受控清单、src 和 tests。合计至多 4096 个文件、64 MiB（`PROJECT_FILES`、`PROJECT_LIMIT`，旧值 128 个文件、4 MiB），目录项预算 8192（旧值 256）。快照会整体进入项目库、交付归档和窗口，因此仍须有界；接近上限的大工程每次刷新都要读完整工程，界面会相应变慢。CLI 始终位于编号 8。保留单文件旧协议和单包 cargo_v1 序列化与路径顺序。项目库无新增偏好。执行结束后再次读取完整快照，任何成员改变均使旧证明失效。
- 只在原生授权后执行本地可信代码。Cargo 离线运行，测试程序拥有当前用户权限。只执行单元及集成测试，文档测试未覆盖。各测试程序的工作目录为临时工作区根目录。缺少工具、编译诊断、超时、取消和产物异常按已有模板处理。
- 验收包含虚拟和非虚拟根、成员测试失败、依赖越界与链接、多入口冲突、库模块差异发布、历史副本和成员任务追踪。用本机 Cargo 在临时目录执行端到端测试，确认项目没有新增构建目录与锁文件。

## 验证记录

工作台 0.0.1 在 macOS arm64 验证了虚拟根中跨目录的 path 依赖、成员失败阻断、修复后实际测试与历史追踪。固定授权的 Tauri 临时副本验证了根包与库的变更集发布及交付。Windows MSVC 目标通过五个共享 crate 的静态检查，原生运行另看 CI。
