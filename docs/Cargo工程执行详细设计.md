# 多文件 Cargo 工程执行

关联[产品设计](../specpilot-tauri-product-design.md)第 21 节与[工作台](研发工作台详细设计.md)。工作台按当前项目根目录自动识别模板，无新设置。无 Cargo.toml 时保留 rustc 模式和旧摘要。出现清单后必须走 Cargo 校验，拒绝将不支持的工程悄悄降级。

## 方案图

```mermaid
flowchart LR
  UI[流水线与审批] --> T[Tauri 项目锁和原生执行授权]
  T --> S[ProjectStore]
  S --> R[Source 读取白名单并排序]
  R --> Q[审核输入摘要]
  Q --> E[RustRunner 临时副本]
  E --> C[离线构建与单测]
  C --> A[真实程序与冻结用例]
  A --> P[Proof 和报告]
  P --> S
  S --> D[(项目库验收副本)]
```

## 类图

```mermaid
classDiagram
  class Source {
    +load(root)
    +entries()
    +package()
    +publish()
  }
  class ProjectStore {
    +pipeline()
    +checkpoint()
    +delivery()
  }
  class RustRunner {
    +verify()
  }
  class Verification {
    commands
    results
  }
  ProjectStore --> Source
  RustRunner --> Source
  RustRunner --> Verification
```

## 时序图

```mermaid
sequenceDiagram
  actor U as 开发者
  participant T as 桌面
  participant W as 工作区
  participant R as RustRunner
  participant S as 项目库
  U->>T: 选择目录并逐文件核对
  T->>W: 读取文档、清单和源码树
  W-->>T: 有序文件及版本
  U->>T: 确认任务并授权本机执行
  T->>W: 重读并比对
  alt 清单越界或输入漂移
    T-->>U: 拒绝执行并提示刷新
  else 版本一致
    T->>R: 在临时目录构建和测试
    R-->>T: 构建、各测试程序、行为观测
    T->>W: 复读并核对
    alt 失败、取消或内容变化
      T->>S: 记录失败或缺陷，不签发通过证据
    else 成功
      T->>S: 记录证明，待用户验收后保存所有输入原文
    end
  end
```

## 边界与恢复

- 以下记录为初版行为。单包外部依赖见[锁定离线依赖扩展](Cargo离线外部依赖详细设计.md)。
- 支持标准布局、无依赖的 Rust 2021 / 2024 单包 CLI。保留原清单，允许 package 基本元数据、空 dependencies 和空 dev-dependencies。多包走[工作区校验](Cargo工作区执行详细设计.md)。拒绝自定义目标、构建脚本、额外二进制及 examples、benches。读取 src/main.rs、可选 src/lib.rs、嵌套模块及 tests 下的 Rust 文件。限制普通 ASCII 文件名、目录深度、数量和总字节数。拒绝链接、不可读文件、非 Rust 资源与跨平台歧义路径。仅编辑已发现的源文件和主入口，清单只读。新增模块在外部编辑器创建后刷新。
- 项目内 .cargo、target、工具链文件、锁文件和其他根文件不复制。无依赖临时工程离线生成锁文件。构建和测试编译禁止警告，独立运行 Cargo 返回的测试程序，至少一个实际通过的测试，不允许忽略。不执行文档测试。行为测试仍精确比较标准输出、退出码和耗时。编译、进程与捕获上限沿用受控执行器。临时目录不隔离系统资源，仍需用户信任工具链、项目和机器环境。
- 事件版本控制本机并发。执行及验收复核路径和内容。单文件按原字符串入库，多文件使用带版本标识的有序映射，与八份文档一起进入 SQLite 交付副本；读取历史不依赖当前工作树。故障后刷新，旧证据不能批准变化后的材料。单包模式未覆盖依赖、完整仓库或所有平台。
- 验收时将 [回显示例](../examples/rust-echo/README.md)复制到临时目录，添加清单并把解析函数拆入模块，增加集成测试。运行后修改模块应不能验收，恢复原文再验收，删除工作树后仍可回看模块。自动验证见 storage 的 pipeline 集成测试和 workspace 的源码边界测试。

本轮在 macOS arm64、工作台 0.0.1 验证了真实 Cargo 编译、忽略测试阻断、两条行为断言、模块漂移和交付回读。Chrome 回归覆盖清单只读和模块选择。其他平台由 CI 另行验证。
