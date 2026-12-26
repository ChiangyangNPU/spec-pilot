/**
 * 关于与更新。界面只负责展示、发起检查和确认安装。清单、地址、签名以及
 * 安装路径都由 Rust 持有。浏览器预览不创建定时器，也不会发起网络访问。
 */

/**
 * 按本机时区格式化 Unix 秒。分开取值，避免不同系统将时区插到日期和时间中间。
 * @param {number|null|undefined} seconds 编译时记录的秒数，允许时钟不可用。
 * @returns {string} 带时区的本地日期时间，缺失或越界时返回“未知”。
 */
function formatBuildTime(seconds) {
  if (!Number.isSafeInteger(seconds)) return '未知'
  const date = new Date(seconds * 1000)
  if (Number.isNaN(date.getTime())) return '未知'
  const format = new Intl.DateTimeFormat('zh-CN', {
    year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit',
    second: '2-digit', hourCycle: 'h23', timeZoneName: 'short'
  })
  const parts = Object.fromEntries(format.formatToParts(date).map(part => [part.type, part.value]))
  return `${parts.year}-${parts.month}-${parts.day} ${parts.hour}:${parts.minute}:${parts.second} ${parts.timeZoneName}`
}

/**
 * 将当前程序的构建快照渲染为只读文本。
 * 缺少来源时保留“未知”，不得用当前项目提交或应用启动时间替代。
 * @param {{commit: string|null, modified: boolean|null, builtAt: number|null, profile: string}} [build] 本机构建信息。
 */
function showBuildInfo(build) {
  const commit = document.querySelector('#build-commit')
  commit.textContent = build?.commit?.slice(0, 12) || '未知'
  commit.title = build?.commit || ''
  let changes = ''
  if (build?.commit && build.modified !== false) {
    changes = build.modified === true ? '含未提交修改' : '状态未知'
  }
  document.querySelector('#build-changes').textContent = changes
  document.querySelector('#build-time').textContent = formatBuildTime(build?.builtAt)
  document.querySelector('#build-profile').textContent =
    build?.profile === 'release' ? 'Release' : build?.profile === 'debug' ? 'Debug' : '未知'
}

/**
 * 读取本机版本并装配更新面板。启动时的偏好只在本次初始化时读取一次。
 * 构建信息卡独立于更新面板：只要读到版本就显示，读取失败时连同面板一起保持隐藏。
 * @param {ReturnType<typeof createPreferences>} preferences 已完成恢复的窗口偏好。
 * @returns {Promise<void>} 本机能力与监听器已就绪，启动检查不阻塞主窗口。
 */
async function initializeUpdates(preferences) {
  const {invoke, state, whenSaved} = preferences
  if (!invoke) return
  const panel = document.querySelector('#updates')
  const buildInfo = document.querySelector('#build-info')
  const status = document.querySelector('#update-status')
  const button = document.querySelector('#check-update')
  const installButton = document.querySelector('#install-update')
  const release = document.querySelector('#release')
  const progress = document.querySelector('#update-progress')
  const dialog = document.querySelector('#update-confirm')
  const auto = document.querySelector('[name=autoCheck]')
  const link = document.querySelector('a[href="#about"]')
  const entry = document.querySelector('#settings-open')
  const hint = document.querySelector('#browser-hint')
  let info
  try {
    info = await invoke('update_info')
  } catch {
    hint.textContent = '无法读取应用版本，请重新打开桌面应用。'
    return
  }
  document.querySelector('#version').textContent = 'v' + info.version
  showBuildInfo(info.build)
  document.querySelector('#update-restriction').textContent = info.restriction || ''
  hint.hidden = true
  // 构建信息说明“正在运行哪个程序”，不依赖在线更新能力：读到版本即显示，更新不可用时仍可离线核对。
  buildInfo.hidden = false
  panel.hidden = false
  if (!info.supported) {
    button.disabled = auto.disabled = true
    status.hidden = true
    return
  }
  let candidate = null
  let timer
  let busy = false

  /** 同步关于分类和工作台入口的提示，关闭设置面板后仍能发现可用更新。 */
  function markUpdate(available) {
    link.classList.toggle('has-update', available)
    entry.classList.toggle('has-update', available)
    entry.setAttribute('aria-label', available ? '设置，有可用更新' : '设置')
  }

  /**
   * 显示 Rust 返回的具体提示。非文本异常使用通用说明，不输出底层错误对象。
   * @param {unknown} error 本次操作抛出的异常。
   */
  function showError(error) {
    status.textContent = typeof error === 'string' ? error : '更新服务暂不可用，请稍后重试。'
  }

  /**
   * 自动和手动入口共用同一检查。手动操作优先，取消尚未触发的启动定时器。
   * @returns {Promise<void>} 检查结束，只展示新版，不触发下载或弹窗。
   */
  async function check() {
    if (busy || dialog.open) return
    clearTimeout(timer)
    busy = button.disabled = true
    release.hidden = true
    candidate = null
    markUpdate(false)
    status.textContent = '正在检查更新…'
    try {
      candidate = await invoke('check_update')
      if (!candidate) {
        status.textContent = '未发现更高的发布版本。'
        return
      }
      status.textContent = '发现可用更新。'
      document.querySelector('#release-version').textContent = 'SpecPilot v' + candidate.version
      document.querySelector('#release-notes').textContent = candidate.notes || '此版本未附更新说明。'
      installButton.hidden = Boolean(info.restriction)
      release.hidden = false
      markUpdate(true)
    } catch (error) {
      showError(error)
    } finally {
      busy = button.disabled = false
    }
  }

  /** 明确展示将安装的版本和退出影响。每次打开都清除上次的返回值，避免 Esc 误确认。 */
  function confirmInstall() {
    if (busy || !candidate || info.restriction) return
    dialog.returnValue = 'cancel'
    document.querySelector('#confirm-message').textContent =
      '即将下载 SpecPilot v' + candidate.version + '，校验通过后会关闭应用并安装更新。请先保存手头的工作。'
    dialog.showModal()
  }

  /**
   * 接收当前安装请求的下载进度。下载完成后仍需校验，不能提前提示成功。
   * @param {number} percent 插件已收到的数据百分比，100 表示开始校验。
   */
  function onProgress(percent) {
    progress.value = percent
    status.textContent = percent === 100 ? '正在校验并安装更新…' : '正在下载更新 · ' + percent + '%'
  }

  /**
   * 安装期间留在关于页，禁用该页可编辑控件。保留状态文本和进度条供读屏器读取。
   * @param {boolean} locked 从用户确认到安装结束或失败前为 true。
   */
  function lockForInstall(locked) {
    busy = locked
    button.disabled = installButton.disabled = auto.disabled = locked
    link.closest('nav').inert = locked
    document.querySelector('#settings-close').disabled = locked
    document.querySelector('#shortcuts').inert = locked
  }

  /**
   * 仅处理明确的确认结果。冻结输入后等待持久化成功，再请求 Rust 安装已选版本。
   * @returns {Promise<void>} 成功将交给系统安装器或重启，失败时恢复操作并提示重试。
   */
  async function install() {
    if (dialog.returnValue !== 'install' || !candidate || busy || info.restriction) return
    const version = candidate.version
    lockForInstall(true)
    status.textContent = '正在确认设置已保存…'
    try {
      if (await whenSaved()) throw '设置尚未保存，请先解决保存问题再安装。'
      const channel = new window.__TAURI__.core.Channel()
      channel.onmessage = onProgress
      status.textContent = '正在下载更新…'
      progress.removeAttribute('value')
      progress.hidden = false
      release.hidden = true
      markUpdate(false)
      candidate = null
      await invoke('install_update', {version, onProgress: channel})
      status.textContent = '已交给安装程序处理。'
    } catch (error) {
      showError(error)
    } finally {
      progress.hidden = true
      lockForInstall(false)
    }
  }

  /** 如果启动后用户取消勾选，则撤销仍在等待的检查。下次开启从下一次启动生效。 */
  function cancelScheduledCheck() {
    if (!auto.checked) clearTimeout(timer)
  }

  button.addEventListener('click', check)
  installButton.addEventListener('click', confirmInstall)
  dialog.addEventListener('close', install)
  auto.addEventListener('change', cancelScheduledCheck)
  if (state.autoCheck) timer = setTimeout(check, 5000)
}
