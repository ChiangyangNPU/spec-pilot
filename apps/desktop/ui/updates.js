/**
 * 关于与更新。界面只负责展示、发起检查和确认安装。清单、地址、签名以及
 * 安装路径都由 Rust 持有。浏览器预览不创建定时器，也不会发起网络访问。
 */

/**
 * 读取本机版本并装配更新面板。启动时的偏好只在本次初始化时读取一次。
 * @param {ReturnType<typeof createPreferences>} preferences 已完成恢复的窗口偏好。
 * @returns {Promise<void>} 本机能力与监听器已就绪，启动检查不阻塞主窗口。
 */
async function initializeUpdates(preferences) {
  const {invoke, state, whenSaved} = preferences
  if (!invoke) return
  const panel = document.querySelector('#updates')
  const status = document.querySelector('#update-status')
  const button = document.querySelector('#check-update')
  const installButton = document.querySelector('#install-update')
  const release = document.querySelector('#release')
  const progress = document.querySelector('#update-progress')
  const dialog = document.querySelector('#update-confirm')
  const auto = document.querySelector('[name=autoCheck]')
  const link = document.querySelector('a[href="#about"]')
  const hint = document.querySelector('#browser-hint')
  let info
  try {
    info = await invoke('update_info')
  } catch {
    hint.textContent = '无法读取应用版本，请重新打开桌面应用。'
    return
  }
  document.querySelector('#version').textContent = 'v' + info.version
  document.querySelector('#update-restriction').textContent = info.restriction || ''
  hint.hidden = true
  panel.hidden = false
  if (!info.supported) {
    button.disabled = auto.disabled = true
    status.hidden = true
    return
  }
  let candidate = null
  let timer
  let busy = false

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
    link.classList.remove('has-update')
    status.textContent = '正在检查更新…'
    try {
      candidate = await invoke('check_update')
      if (!candidate) {
        status.textContent = '当前已是最新版本。'
        return
      }
      status.textContent = '发现可用更新。'
      document.querySelector('#release-version').textContent = 'SpecPilot v' + candidate.version
      document.querySelector('#release-notes').textContent = candidate.notes || '此版本未附更新说明。'
      installButton.hidden = Boolean(info.restriction)
      release.hidden = false
      link.classList.add('has-update')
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
      link.classList.remove('has-update')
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
