/**
 * 桌面壳自定义标题栏控制器。
 *
 * 系统原生标题栏由操作系统绘制，只能跟随明/暗外观，无法跟随应用的八张色板与
 * 玻璃材质，切换主题时会与内容区色差。Win/Linux 已在 Rust 侧关闭系统装饰，
 * macOS 使用 Overlay 样式保留红绿灯，标题栏本体统一由本文件接管：
 * - 标题栏空白区域按下左键拖动窗口，双击切换最大化/还原（对齐 TMD 壳的交互）；
 * - 右侧最小化/最大化/关闭按钮调用 Tauri 窗口 API，并随最大化状态切换图标；
 * - 标题栏只保留产品图标与主题键，不显示页面名。产品图标带 `data-titlebar-drag`，属于拖拽区
 *   而不是按钮：Win/Linux 下它在主题键左侧停靠最左缘，macOS 下经 CSS order 排到主题键右侧；
 *   页面名只把 #heading 同步到 document.title，供任务栏、Alt+Tab 与 macOS 窗口菜单/调度中心
 *   显示，导航切换后自动跟随。
 *
 * 浏览器预览与 Playwright 模拟环境只注入了 core.invoke，没有窗口 API，
 * 此时直接返回，#titlebar 保留 hidden，布局与接入前完全一致。
 */
(function initTitlebar() {
  /** Tauri withGlobalTauri 注入的窗口模块；缺失说明运行在普通浏览器或测试桩中。 */
  const windowModule = window.__TAURI__?.window
  /** 当前主窗口句柄，最小化、拖拽与状态订阅都通过它完成。 */
  const appWindow = windowModule?.getCurrentWindow?.()
  const titlebar = document.getElementById('titlebar')
  if (!appWindow || !titlebar) return

  /**
   * 按 UserAgent 识别桌面平台，仅用于控制红绿灯避让与按钮簇显隐。
   * WebView2/WKWebView 与系统浏览器的 UA 均包含平台标识，不依赖额外插件。
   * @returns {'win'|'mac'|'linux'|'unknown'} 当前窗口运行的桌面平台。
   */
  function detectPlatform() {
    const ua = navigator.userAgent
    if (/Windows/i.test(ua)) return 'win'
    if (/Mac OS X|Macintosh/i.test(ua)) return 'mac'
    if (/Linux|X11/i.test(ua)) return 'linux'
    return 'unknown'
  }

  const platform = detectPlatform()
  const root = document.documentElement
  // desktop-shell 是标题栏布局避让的总开关；platform-* 控制平台按钮簇显隐与主题键、产品图标的位置。
  root.classList.add('desktop-shell', `platform-${platform}`)
  titlebar.removeAttribute('hidden')

  const minimizeButton = document.getElementById('win-minimize')
  const maximizeButton = document.getElementById('win-maximize')
  const closeButton = document.getElementById('win-close')

  /**
   * 查询一次窗口最大化状态并同步按钮图标与无障碍状态。
   * IPC 失败时只输出英文告警，不打断应用启动；下次 resize 或点击时仍会重试。
   * @returns {Promise<void>} 状态同步完成。
   */
  async function syncMaximized() {
    try {
      const maximized = await appWindow.isMaximized()
      maximizeButton.classList.toggle('maximized', maximized)
      maximizeButton.setAttribute('aria-pressed', String(maximized))
    } catch (error) {
      console.warn('Failed to sync window maximized state:', error)
    }
  }

  /**
   * 判断事件目标是否落在可拖拽区域。
   * 交互控件（按钮、链接、输入框等）一律豁免，避免点击被拖拽手势吞掉；
   * 产品图标不是交互控件，带 `data-titlebar-drag`，与弹性空白同样可以拖动和双击。
   * @param {EventTarget|null} target 鼠标事件的实际目标。
   * @returns {boolean} 目标位于标题栏拖拽区且不是交互元素时为真。
   */
  function isDragTarget(target) {
    if (!(target instanceof Element)) return false
    if (target.closest('button,a,input,select,textarea,[data-no-drag]')) return false
    return Boolean(target.closest('[data-titlebar-drag]'))
  }

  // 仅响应左键单击按下：event.detail === 1 跳过双击的第一次按下，把双击完整交给
  // 下方 dblclick 处理，避免系统拖拽模态与页面切换各执行一次最大化。
  titlebar.addEventListener('mousedown', (event) => {
    if (event.button !== 0 || event.detail !== 1 || !isDragTarget(event.target)) return
    event.preventDefault()
    Promise.resolve(appWindow.startDragging()).catch((error) => {
      console.warn('Failed to start window drag:', error)
    })
  })

  // 双击标题栏空白处切换最大化/还原，三平台行为保持一致（Mac 不跟随系统双击偏好）。
  titlebar.addEventListener('dblclick', (event) => {
    if (!isDragTarget(event.target)) return
    Promise.resolve(appWindow.toggleMaximize()).catch((error) => {
      console.warn('Failed to toggle window maximize:', error)
    })
  })

  minimizeButton.addEventListener('click', () => {
    Promise.resolve(appWindow.minimize()).catch((error) => {
      console.warn('Failed to minimize window:', error)
    })
  })
  maximizeButton.addEventListener('click', () => {
    Promise.resolve(appWindow.toggleMaximize()).catch((error) => {
      console.warn('Failed to toggle window maximize:', error)
    })
  })
  closeButton.addEventListener('click', () => {
    Promise.resolve(appWindow.close()).catch((error) => {
      console.warn('Failed to close window:', error)
    })
  })

  // 窗口尺寸变化（拖拽贴靠、系统快捷键、双击）后刷新还原/最大化图标。
  Promise.resolve(appWindow.onResized?.(() => {
    void syncMaximized()
  })).catch((error) => {
    console.warn('Failed to subscribe window resize:', error)
  })
  void syncMaximized()

  // 同步系统窗口标题：标题栏视觉上只保留拖拽区、左端的产品图标与主题键（Win/Linux）以及右侧窗口簇，
  // 但任务栏、Alt+Tab 与 macOS 窗口菜单/调度中心仍需要“页面 · 产品”标题。导航模块只更新 #heading，
  // 这里用观察器解耦跟随，标题为空时回退完整产品名。
  const heading = document.getElementById('heading')
  if (heading) {
    /**
     * 把 #heading 的最新文本同步为 document.title。
     * @returns {void} 仅写浏览器/窗口标题，不触碰任何标题栏可见节点。
     */
    function syncDocumentTitle() {
      const name = heading.textContent?.trim()
      document.title = name ? `${name} · SpecPilot` : 'SpecPilot · 研发工作台'
    }
    syncDocumentTitle()
    new MutationObserver(syncDocumentTitle).observe(heading, {
      childList: true,
      characterData: true,
      subtree: true
    })
  }
})()
