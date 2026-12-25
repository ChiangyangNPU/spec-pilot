/**
 * 设置页的偏好模型。脚本位于样式表之前，让浏览器首帧使用已保存的配色。
 * 桌面模式先读 Rust 文件，再由控制器显示窗口。系统明暗变化永远不触发写盘。
 *
 * @typedef {Object} Preferences
 * @property {'system'|'light'|'dark'} mode 用户选择的模式。
 * @property {'pine'|'indigo'|'sand'|'default'|'sepia'|'green'|'glass'|'liquid'} palette 内置色板。简约白和深色共用 default。
 * @property {boolean} contrast 是否增强对比度。
 * @property {'small'|'normal'|'large'} size 预览字号。
 * @property {boolean} compact 是否使用紧凑间距。
 * @property {'auto'|'review'|'step'} strategy 新运行的默认策略。
 * @property {boolean} autoCheck 是否在下次桌面启动后检查更新。
 * @property {boolean} logging 是否把关键操作、IPC 失败与前端异常写入本机日志文件。
 */

/**
 * 初始化一个窗口的偏好状态，隔离磁盘基准、写入队列和浏览器兼容键。
 * @returns {object} 控制器共用的状态、只读默认值、恢复和保存操作。
 */
function createPreferences() {
  const rawInvoke = window.__TAURI__?.core.invoke
  const key = 'specpilot.settings.v1'
  const defaults = Object.freeze({
    // 出厂默认跟随系统明暗，色板使用简约白/深色共用的基础板 default：
    // 浅色系统呈现简约白，深色系统自动呈现深色；用户仍可在外观页固定为简约白。
    mode: 'system', palette: 'default', contrast: false,
    size: 'normal', compact: false, strategy: 'auto', autoCheck: false, logging: true
  })
  const options = {
    mode: ['light', 'dark', 'system'],
    palette: ['pine', 'indigo', 'sand', 'default', 'sepia', 'green', 'glass', 'liquid'],
    size: ['small', 'normal', 'large'], strategy: ['auto', 'review', 'step']
  }
  const state = {...defaults}
  const dark = window.matchMedia('(prefers-color-scheme: dark)')
  /** @type {Preferences|null} 最后一次由磁盘确认的值，首次写入前为 null。 */
  let expected = null
  let loadProblem = ''
  let queue = Promise.resolve('')

  /** 单条前端日志消息上限，与 Rust 端截断长度保持同一量级。 */
  const MAX_LOG_MESSAGE = 2000
  /** 单条 IPC 上下文（参数键列表）上限。 */
  const MAX_LOG_CONTEXT = 1000
  /**
   * 这些命令在 Rust 侧已有带业务上下文的成功/失败日志，且错误会直接显示在设置界面，
   * 包装层不再重复上报；上报命令自身也必须排除，避免递归。
   */
  const QUIET_COMMANDS = new Set(['report_frontend_log', 'load_settings', 'save_settings'])

  /**
   * 把渲染层日志发送到 Rust 并写入本机日志文件。
   * 始终使用原始 IPC，自身失败静默吞掉，避免日志链路产生未处理拒绝或递归上报。
   * @param {'info'|'warn'|'error'} level 日志级别，未知值由 Rust 回退为 info。
   * @param {string} message 日志正文，调用方不得放入密钥或完整 prompt。
   * @param {string} [context] 可选附加上下文（如 IPC 参数键名）。
   */
  function reportLog(level, message, context) {
    if (!rawInvoke) return
    const payload = {
      level,
      message: String(message ?? '').slice(0, MAX_LOG_MESSAGE),
      context: context ? String(context).slice(0, MAX_LOG_CONTEXT) : null
    }
    Promise.resolve(rawInvoke('report_frontend_log', payload)).catch(() => {})
  }

  /**
   * 统一 IPC 包装：保持原始调用参数与返回的 Promise 不变，仅在命令拒绝时
   * 把命令名、错误消息和参数键名（不含参数值，避免泄露 prompt/路径）上报到日志，
   * 让“点击无反应”一类问题能与 Rust 日志按时间对齐。
   * @param {string} command Tauri 命令名。
   * @param {Record<string, unknown>} [args] 命令参数对象，仅提取顶层键名。
   * @returns {Promise<unknown>} 原始 invoke 返回的 Promise，调用方的 catch 行为不变。
   */
  function trackedInvoke(command, args) {
    const promise = rawInvoke(command, args)
    if (!QUIET_COMMANDS.has(command)) {
      Promise.resolve(promise).catch((error) => {
        const detail = typeof error === 'string'
          ? error
          : (error?.message || 'unknown IPC rejection')
        let argKeys = ''
        try {
          if (args && typeof args === 'object') argKeys = Object.keys(args).join(',')
        } catch { /* 代理对象或异常参数不影响日志主流程。 */ }
        reportLog('warn', `IPC ${command} rejected: ${detail}`, argKeys ? `args=[${argKeys}]` : '')
      })
    }
    return promise
  }

  // 浏览器预览没有 Tauri IPC，invoke 保持 undefined，沿用 localStorage 分支。
  const invoke = rawInvoke ? trackedInvoke : undefined

  /**
   * 安装渲染层全局错误捕获：未捕获异常与未处理 Promise 拒绝统一落盘。
   * 不调用 preventDefault，保留 WebView 默认输出与自动化测试的 pageerror 观测；只安装一次。
   */
  function installRendererErrorLogging() {
    if (!rawInvoke || window.__specPilotRendererLogInstalled) return
    window.__specPilotRendererLogInstalled = true
    window.addEventListener('error', (event) => {
      const error = event.error
      const message = (error && (error.stack || error.message)) || event.message || 'unknown renderer error'
      reportLog('error', `uncaught error: ${message}`)
    })
    window.addEventListener('unhandledrejection', (event) => {
      const reason = event.reason
      const message = (reason && (reason.stack || reason.message))
        || (typeof reason === 'string' ? reason : 'unhandled promise rejection')
      reportLog('error', `unhandled rejection: ${message}`)
    })
  }
  installRendererErrorLogging()

  /**
   * 已选模式与实际颜色分开保存。桌面解除强制主题后优先使用原生返回值，
   * 避免媒体查询尚未更新时把上一模式当成系统主题。相同颜色不重写属性。
   * @param {'light'|'dark'} [effective] 本次原生同步后的实际明暗。
   */
  function applyMode(effective) {
    const root = document.documentElement
    const system = effective ?? (dark.matches ? 'dark' : 'light')
    const mode = state.mode === 'system' ? system : state.mode
    if (root.dataset.mode !== mode) root.dataset.mode = mode
    applyPalette()
  }

  /** 只更新色板，避免跟随系统时用可能滞后的媒体查询覆盖原生明暗。 */
  function applyPalette() {
    const root = document.documentElement
    if (root.dataset.palette !== state.palette) root.dataset.palette = state.palette
  }

  /**
   * 初始化和浏览器预览立即应用明暗。桌面同时改变色板与明暗时等待原生结果。
   * @param {boolean} deferAppearance 原生明暗同步是否尚未完成。
   */
  function apply(deferAppearance = false) {
    const root = document.documentElement
    if (!invoke || !root.dataset.mode) applyMode()
    else if (!deferAppearance) applyPalette()
    if (root.dataset.size !== state.size) root.dataset.size = state.size
    root.classList.toggle('contrast', state.contrast)
    root.classList.toggle('compact', state.compact)
  }

  /**
   * 逐字段读取浏览器或旧版桌面偏好，忽略额外字段，缺失和非法值使用默认值。
   * @returns {boolean} 是否存在至少一个合法旧值，可供桌面首次迁移。
   * @throws {Error} 浏览器禁用存储或旧数据完全不可用时由恢复流程显示提示。
   */
  function readLocal() {
    const source = localStorage.getItem(key)
    if (source === null) return false
    const raw = JSON.parse(source)
    let found = false
    for (const field of Object.keys(defaults)) {
      // 旧键从未提供过联网授权，不能用它启用桌面启动检查。
      if (field === 'autoCheck') continue
      const value = raw?.[field]
      if (options[field] ? options[field].includes(value) : typeof value === 'boolean') {
        state[field] = value
        found = true
      }
    }
    if (!found) throw new Error('没有可用的旧偏好。')
    return true
  }

  /**
   * 保存一次操作时的快照，桌面只在 Rust 成功返回后推进比较基准。
   * @param {Preferences} snapshot 完整副本，后续表单修改不会改变它。
   * @returns {Promise<void>} 当前快照已写入对应环境。
   * @throws {Error|string} 配置读取失败、冲突或存储不可用时拒绝，保留原基准。
   */
  async function persist(snapshot) {
    if (!invoke) {
      localStorage.setItem(key, JSON.stringify(snapshot))
      return
    }
    if (loadProblem) throw new Error(loadProblem)
    await invoke('save_settings', {expected, settings: snapshot})
    expected = snapshot
    // 清理历史键失败不影响已经落盘的数据，下次有原生文件时仍优先读取文件。
    try { localStorage.removeItem(key) } catch { /* WebView 可能禁用了本地存储。 */ }
  }

  /**
   * 将单次写入结果转换成可显示的消息，保证队列不会被一次失败永久中断。
   * @param {Preferences} snapshot 等待写入的快照。
   * @returns {Promise<string>} 成功返回空串，失败保留当前窗口的预览。
   */
  async function commit(snapshot) {
    try {
      await persist(snapshot)
      return ''
    } catch (error) {
      const detail = loadProblem || (typeof error === 'string' ? error : '无法写入偏好。')
      return detail + '本次修改仅在当前窗口生效。'
    }
  }

  /**
   * 立即应用界面选择，按操作顺序写盘。入队时拷贝值，执行时读取最新比较基准。
   * @param {boolean} deferAppearance 等待当前原生请求完成再绘制新色板。
   * @returns {Promise<string>} 本次保存对应的状态提示。
   */
  function save(deferAppearance = false) {
    apply(deferAppearance)
    queue = queue.then(commit.bind(null, {...state}))
    return queue
  }

  /**
   * 读取初始偏好。桌面仅在 Rust 明确返回 null 时尝试迁移旧键。
   * 读取原件失败时保留原件并禁用本窗口写入，防止空默认值被当作有效基准。
   * @returns {Promise<string>} 初始提示。失败仍应用默认样式，供窗口正常打开。
   */
  async function restore() {
    if (invoke) {
      try {
        expected = await invoke('load_settings')
        if (expected !== null) {
          Object.assign(state, expected)
          apply()
          return ''
        }
      } catch (error) {
        loadProblem = typeof error === 'string' ? error : '无法读取桌面设置，请重启应用。'
        apply()
        return loadProblem + '已使用默认显示。'
      }
    }
    try {
      const found = readLocal()
      if (invoke && found) return save()
    } catch {
      apply()
      return '无法读取偏好，已恢复默认显示。'
    }
    apply()
    return ''
  }

  /**
   * 安装器可能退出当前进程。调用方先冻结表单，再等待最后一个完整快照完成。
   * @returns {Promise<string>} 空串允许继续，有错误时返回当前保存提示。
   */
  function whenSaved() {
    return queue
  }

  // 浏览器的 restore 在首次异步等待前已完成外观应用。桌面控制器等待同一个任务。
  return {state, defaults, save, ready: restore(), invoke, whenSaved, applyMode, dark}
}

const preferences = createPreferences()
