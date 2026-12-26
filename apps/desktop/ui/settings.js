/**
 * 设置窗口控制器。表单只更新偏好模型，原生外观、持久化与策略预览各自处理异步结果。
 * 文件读写和阶段判定分别留给偏好模块与 Rust 内核。
 */
/**
 * 使用同一文档内的模态框，兼容未提供浏览器 confirm 的 WebView。
 * @param {string} message 仅用文本显示本次决定及影响。
 * @returns {Promise<boolean>} 仅主动按确认时返回真，Esc 和重入一律取消。
 */
async function confirmAction(message) {
  const dialog = document.querySelector('#decision')
  if (dialog.open) return false
  document.querySelector('#decision-text').textContent = message
  dialog.returnValue = ''
  /** 在对话框关闭后读取明确的按钮值。 */
  function wait(resolve) {
    dialog.addEventListener('close', () => resolve(dialog.returnValue === 'accept'), {once: true})
  }
  dialog.showModal()
  return new Promise(wait)
}

const {state, defaults, save, invoke} = preferences
const settingsDialog = document.querySelector('#settings-dialog')
/** 面板标题栏，兼作拖动把手：按下拖动可把面板从浏览器给的居中位置移到视口内其他位置。 */
const settingsBar = settingsDialog.querySelector('.settings-bar')

/**
 * 关于页的 GitHub、Gitee 仓库与邮箱链接不在 WebView 内导航：桌面端统一调用
 * `open_external` 命令，交给系统默认浏览器或邮件客户端处理；普通浏览器预览
 * 没有桌面桥，保持 <a> 原生跳转行为。IPC 失败只输出英文告警，不打断设置操作。
 */
document.querySelectorAll('a[data-external]').forEach(link => {
  link.addEventListener('click', event => {
    if (!invoke) return
    event.preventDefault()
    invoke('open_external', {url: link.href}).catch(error => {
      console.warn('Failed to open external link:', error)
    })
  })
})

const form = document.querySelector('#settings-form')
const notice = document.querySelector('#notice')
const saving = document.querySelector('#saving')
const reset = document.querySelector('#reset')
const policy = document.querySelector('#policy')
/** 标题栏右侧的深浅快捷切换按钮；浏览器预览下标题栏整体隐藏，但元素仍在 DOM 中。 */
const themeToggle = document.querySelector('#theme-toggle')
const navigation = document.querySelector('#settings-nav')
const categories = [...navigation.querySelectorAll('a')]
const links = [...document.querySelectorAll('aside nav a')]
const updateDialog = document.querySelector('#update-confirm')
const messages = {storage: '', appearance: '', preview: ''}
let current
let workspaceHash = ''
/** 面板抢占焦点之前的文本选区，仅保存位置，关闭时释放控件引用。 */
let previousSelection
let appearanceQueue = Promise.resolve()
let appearanceId = 0
let appearancePending = false
let previewId = 0
let saveId = 0
let savingTimer
/** 拖动起点：按下时的指针坐标与面板左上角；为空表示当前没有拖动。 */
let dragOrigin = null
/** 面板是否已被拖离浏览器居中的默认位置；只有拖过的面板才需要在窗口缩放时重新限制位置。 */
let dialogMoved = false

/**
 * 只更新指定来源的反馈，避免标题栏或预览错误掩盖写盘失败。
 * @param {'storage'|'appearance'|'preview'} source 反馈来源。
 * @param {string} message 要显示的文字，空串表示清除此项。
 */
function report(source, message) {
  messages[source] = message
  notice.textContent = Object.values(messages).filter(Boolean).join(' ')
  document.querySelector('#settings-notice').textContent = notice.textContent
}

/**
 * 仅执行最新的排队请求。首次请求负责显示窗口，不能跳过。
 * @param {Preferences['mode']} mode 入队时用户选定的模式。
 * @param {number} request 请求序号，过期时不触碰页面背景与提示。
 * @param {boolean} initial 是否需要在原生外观恢复后显示初始窗口。
 * @returns {Promise<void>} 本次同步和对应提示均已完成。
 */
async function updateWindow(mode, request, initial) {
  if (!initial && request !== appearanceId) return
  let effective
  let error = ''
  try {
    effective = await invoke('set_appearance', {mode, initial})
  } catch {
    error = '原生窗口外观未能同步。'
  }
  if (request !== appearanceId) return
  appearancePending = false
  preferences.applyMode(effective)
  reflectPalette()
  report('appearance', error)
}

/**
 * 串行发送原生主题命令。同步期间忽略由上一模式触发的媒体事件。
 * @param {boolean} [initial] 首次恢复使用 true，普通切换不重新显示窗口。
 */
function syncWindow(initial = false) {
  if (!invoke) return
  appearancePending = true
  appearanceQueue = appearanceQueue.then(updateWindow.bind(null, state.mode, ++appearanceId, initial))
}

/** 系统切换只更新实际颜色，不产生新的偏好快照或对原生层的回写。 */
function systemAppearanceChanged() {
  if (state.mode === 'system' && !appearancePending) {
    preferences.applyMode()
    reflectPalette()
  }
}

/**
 * 预览门禁通过时的四项出口，不启动运行。用序号过滤迟到的成功或失败响应。
 * @returns {Promise<void>} 当前请求已呈现或因后续选择而失效。
 */
async function preview() {
  if (!invoke) return
  const request = ++previewId
  policy.hidden = true
  try {
    const actions = await invoke('preview_strategy', {strategy: state.strategy})
    if (request !== previewId) return
    for (const [index, cell] of policy.querySelectorAll('dd').entries()) {
      cell.textContent = actions[index]
    }
    policy.hidden = false
    report('preview', '')
  } catch {
    if (request === previewId) report('preview', '运行策略预览不可用。')
  }
}

/** 安装确认框与后续保存、下载阶段共用导航限制，避免快捷键绕过原生模态行为。 */
function navigationLocked() {
  return updateDialog.open || navigation.inert
}

/**
 * 同步单组入口的选中态与可见性。设置分类和工作台各保留一个独立的活动页。
 * @param {HTMLAnchorElement[]} entries 已注册的页面链接。
 * @param {HTMLAnchorElement} active 本组唯一需要展示的链接。
 */
function selectSection(entries, active) {
  for (const link of entries) {
    if (link === active) link.setAttribute('aria-current', 'page')
    else link.removeAttribute('aria-current')
    document.querySelector(link.hash).hidden = link !== active
  }
}

/**
 * 只在当前窗口打开设置，使用已注册的分类名，不修改项目地址或重建编辑器。
 * @param {string} page 目标分类，默认打开外观。
 */
function openSettings(page = 'appearance') {
  if (navigationLocked() || document.querySelector('dialog[open]:not(#settings-dialog)')) return
  const active = categories.find(link => link.hash === '#' + page)
  if (!active) return
  selectSection(categories, active)
  current = document.querySelector(active.hash)
  const heading = document.querySelector('#settings-heading')
  heading.textContent = active.textContent
  document.querySelector('.preview').hidden = !['appearance', 'reading'].includes(current.id)
  reset.hidden = !['appearance', 'reading', 'strategy'].includes(current.id)
  if (current.id === 'strategy') preview()
  else {
    ++previewId
    report('preview', '')
  }
  if (!settingsDialog.open) {
    // 部分 WebView 归还焦点时会把选区折叠到开头。切换分类不能覆盖原编辑器的位置。
    const field = document.activeElement
    if (typeof field?.selectionStart === 'number') {
      previousSelection = {
        field, start: field.selectionStart, end: field.selectionEnd, direction: field.selectionDirection,
        top: field.scrollTop, left: field.scrollLeft
      }
    }
    settingsDialog.showModal()
  }
  document.querySelector('#settings-content').scrollTop = 0
  heading.focus({preventScroll:true})
}

/** 停止接受已关闭面板的策略预览，保留用户已排队的保存和环境检查。 */
function closeSettings() {
  if (navigationLocked() || !settingsDialog.open) return
  ++previewId
  report('preview', '')
  settingsDialog.close()
  if (previousSelection) {
    const {field, start, end, direction, top, left} = previousSelection
    previousSelection = null
    if (field.isConnected && field === document.activeElement) {
      field.setSelectionRange(start, end, direction)
      field.scrollTo(left, top)
    }
  }
}

/**
 * 把面板放到视口内的指定坐标。模态框默认由浏览器按 `inset: 0; margin: auto` 居中，
 * 这里改写为显式左上角；顶层元素的包含块是视口，因此不受工作台滚动影响。
 * @param {number} left 面板左缘的视口坐标。
 * @param {number} top 面板上缘的视口坐标。
 * @returns {void} 只更新内联定位，不改变尺寸与内容。
 */
function placeDialog(left, top) {
  Object.assign(settingsDialog.style, {left: `${left}px`, top: `${top}px`, right: 'auto', bottom: 'auto', margin: '0'})
}

/**
 * 把面板限制在视口内：拖出窗口的部分只会被裁掉，所以整块面板不越出窗口边界，
 * 标题栏与关闭按钮始终可见。面板宽高至多占视口的 94% / 91%，总有可放置的范围。
 * 窗口缩小或拖出过远时据此把面板拉回。
 * @param {number} left 期望的左缘坐标。
 * @param {number} top 期望的上缘坐标。
 * @returns {{left: number, top: number}} 限制并取整后的坐标。
 */
function confineDialog(left, top) {
  const {clientWidth, clientHeight} = document.documentElement
  // 按实际渲染尺寸（含边框，可能带小数）计算可放置范围，向下取整保证不越出窗口。
  const {width, height} = settingsDialog.getBoundingClientRect()
  return {
    left: Math.floor(Math.max(Math.min(left, clientWidth - width), 0)),
    top: Math.floor(Math.max(Math.min(top, clientHeight - height), 0))
  }
}

/**
 * 标题栏按下左键开始拖动。关闭按钮等交互元素照常响应点击，不进入拖动；
 * 阻止默认行为以免拖动时选中标题文字或把焦点移出当前分类。
 * @param {PointerEvent} event 标题栏上的按下事件。
 * @returns {void}
 */
function startDialogDrag(event) {
  if (event.button !== 0 || event.target.closest('button,a,input,select,textarea')) return
  const {left, top} = settingsDialog.getBoundingClientRect()
  dragOrigin = {x: event.clientX, y: event.clientY, left, top}
  settingsBar.setPointerCapture(event.pointerId)
  event.preventDefault()
}

/**
 * 拖动中按指针位移平移面板，位置始终经 confineDialog 限制。
 * 指针捕获保证移出标题栏后仍能收到事件。
 * @param {PointerEvent} event 指针移动事件。
 * @returns {void}
 */
function moveDialog(event) {
  if (!dragOrigin) return
  if (!dialogMoved) {
    // 位移不足 3px 视为普通单击：面板保持浏览器居中，窗口缩放时仍会自动跟随居中。
    if (Math.hypot(event.clientX - dragOrigin.x, event.clientY - dragOrigin.y) < 3) return
    dialogMoved = true
  }
  const {left, top} = confineDialog(dragOrigin.left + event.clientX - dragOrigin.x, dragOrigin.top + event.clientY - dragOrigin.y)
  placeDialog(left, top)
}

/** 指针释放、取消或捕获丢失（含拖动中关闭面板）时结束拖动，当前位置保留到面板关闭。 */
function endDialogDrag() {
  dragOrigin = null
}

/** 面板关闭后清除内联定位，下次打开重新由浏览器居中。 */
function resetDialogPosition() {
  dragOrigin = null
  dialogMoved = false
  for (const property of ['left', 'top', 'right', 'bottom', 'margin']) settingsDialog.style.removeProperty(property)
}

/** 窗口缩放后重新限制已拖动的面板，避免面板被挤出视口；未拖动的面板由浏览器继续居中。 */
function confineDialogAfterResize() {
  if (!settingsDialog.open || !dialogMoved) return
  const {left, top} = settingsDialog.getBoundingClientRect()
  const placed = confineDialog(left, top)
  placeDialog(placed.left, placed.top)
}

/** 兼容旧设置地址。外部切换工作台页面时退出面板，安装期间则还原原地址。 */
function showSection() {
  const category = categories.find(link => link.hash === location.hash)
  if (navigationLocked() || category) {
    history.replaceState(history.state, '', location.pathname + location.search + workspaceHash)
    if (!navigationLocked()) openSettings(category.hash.slice(1))
    if (links.some(link => link.hasAttribute('aria-current'))) return
  } else closeSettings()
  workspaceHash = location.hash
  const active = links.find(link => link.hash === workspaceHash) || links[0]
  selectSection(links, active)
  document.querySelector('#heading').textContent = active.textContent
  window.scrollTo(0, 0)
  // 桌面壳下页面级滚动容器是 main（见 settings.css 的 .desktop-shell 固定视口骨架），
  // window 在该骨架下不滚动，需同步把 main 复位到顶部；浏览器预览下此调用为空操作。
  document.querySelector('main')?.scrollTo({top:0})
}

/** 让键盘和鼠标使用相同的分类切换路径，阻止浏览器滚动到同名锚点。 */
function selectCategory(event) {
  const link = event.target.closest('a')
  if (!categories.includes(link)) return
  event.preventDefault()
  openSettings(link.hash.slice(1))
}

/** 拦截原生取消事件，避免 Esc 在下载、验签或等待保存期间关闭进度面板。 */
function cancelSettings(event) {
  event.preventDefault()
  closeSettings()
}

/**
 * 简约白和深色共用基础色板。跟随系统时按实际明暗判断高亮项。
 * @returns {string} 表单中的色卡值，深色卡的 dark 只用于显示。
 */
function selectedPalette() {
  const mode = state.mode === 'system' ? document.documentElement.dataset.mode : state.mode
  return state.palette === 'default' && mode === 'dark' ? 'dark' : state.palette
}

/** 原生明暗改变后只更新高亮，不将系统变化写入偏好。 */
function reflectPalette() {
  form.elements.palette.value = selectedPalette()
}

/**
 * 跟随系统时，点击已经高亮的基础色卡仍表示要固定该明暗。
 * 已选单选框不会触发 change，其他色卡仍交给正常的 change 事件，避免重复写盘。
 * @param {MouseEvent} event 鼠标或键盘对色卡单选框的激活事件。
 */
function pinSystemPalette(event) {
  const {target} = event
  if (target.name === 'palette' && state.mode === 'system' && state.palette === 'default'
      && target.value === selectedPalette()) changePreference(event)
}

/** 从偏好状态回填开关和单选组。直接设置属性以避免触发表单 change 事件和重复保存。 */
function reflect() {
  for (const [name, value] of Object.entries(state)) {
    if (name === 'palette') continue
    const input = form.elements.namedItem(name)
    if (typeof value === 'boolean') input.checked = value
    else input.value = value
  }
  reflectPalette()
}

/**
 * 同步标题栏主题按钮的无障碍状态与提示文案。
 * 月亮/太阳图标的显隐完全由 CSS 依据 html[data-mode] 切换；这里只维护
 * aria-pressed 与 aria-label/title，并用属性观察覆盖“跟随系统”时系统外观
 * 变化只调用 applyMode、不经过 reflect() 的路径。
 * @returns {void}
 */
function syncThemeToggle() {
  if (!themeToggle) return
  const dark = document.documentElement.dataset.mode === 'dark'
  themeToggle.setAttribute('aria-pressed', String(dark))
  const label = dark ? '切换到浅色模式' : '切换到深色模式'
  themeToggle.setAttribute('aria-label', label)
  themeToggle.title = `${label}（跟随系统请在设置 → 外观中选择）`
}

/**
 * 标题栏按钮的单键切换：以当前实际明暗（html[data-mode]，system 已解析为
 * light/dark）为准翻转，并构造对应模式单选框复用 changePreference 通道，
 * 使偏好状态、原生外观同步、写盘与设置表单回填与在设置页操作完全一致。
 * 翻转会把 mode 固定为明确的 light/dark；需要“跟随系统”的用户仍在设置 → 外观选择。
 * @returns {void}
 */
function toggleTitlebarMode() {
  const next = document.documentElement.dataset.mode === 'dark' ? 'light' : 'dark'
  const radio = form.querySelector(`[name="mode"][value="${next}"]`)
  if (!radio) return
  radio.checked = true
  changePreference({target: radio})
}

/** 慢写入在标题行反馈，短写入只标注忙碌状态，避免一帧提示挤动整个表单。 */
function showSaving() {
  saving.textContent = '正在保存…'
}

/**
 * 保存当前状态，只有最新一次操作能更新提示，避免前一次成功掩盖待写或失败状态。
 * @param {string} success 成功后显示的提示，普通编辑结束时清空反馈。
 * @returns {Promise<void>} 保存完成并按请求顺序更新提示。
 */
async function saveChanges(success = '') {
  const request = ++saveId
  if (invoke && !form.hasAttribute('aria-busy')) {
    form.setAttribute('aria-busy', 'true')
    savingTimer = setTimeout(showSaving, 300)
  }
  const warning = await save(appearancePending)
  if (request !== saveId) return
  clearTimeout(savingTimer)
  saving.textContent = ''
  form.removeAttribute('aria-busy')
  report('storage', warning || success)
}

/**
 * 处理用户修改，只联动当前字段依赖的原生能力。
 * @param {Event} event 来自已注册设置项的表单变更。
 */
function changePreference({target}) {
  if (!Object.hasOwn(defaults, target.name)) return
  const previousMode = state.mode
  // 两张基础色卡各自指定明暗，合并为一次完整写入，其他主题沿用原来的明暗策略。
  if (target.name === 'palette' && ['default','dark'].includes(target.value)) {
    state.palette = 'default'
    state.mode = target.value === 'dark' ? 'dark' : 'light'
  } else {
    state[target.name] = target.type === 'checkbox' ? target.checked : target.value
  }
  if (state.mode !== previousMode) syncWindow()
  saveChanges()
  reflect()
  if (target.name === 'strategy') preview()
}

/** 只恢复当前分类，并刷新对应预览。其他页面的个性化选项保持原值。 */
function resetSection() {
  const previousMode = state.mode
  for (const input of current.querySelectorAll('input')) state[input.name] = defaults[input.name]
  if (state.mode !== previousMode) syncWindow()
  saveChanges('已恢复本页默认设置。')
  reflect()
  if (current.id === 'strategy') preview()
}

/**
 * 响应 macOS 和 Windows 的设置快捷键，其他模态框与输入法优先。
 * @param {KeyboardEvent} event 当前窗口的按键事件。
 */
function handleShortcut(event) {
  if ((event.metaKey || event.ctrlKey) && event.key === ',') {
    event.preventDefault()
    if (!event.isComposing && !event.repeat) openSettings()
  }
}

/**
 * 绑定“打开日志文件夹”入口。桌面端经 IPC 调用系统文件管理器展示 logs 目录；
 * 浏览器预览没有本机文件日志，整块“日志与诊断”与更新区一样保持隐藏。
 * @param {Function|undefined} bridge 桌面 IPC 调用函数，浏览器预览时为空。
 */
function initializeLogs(bridge) {
  const diagnostics = document.querySelector('#diagnostics')
  const button = document.querySelector('#open-logs-dir')
  const status = document.querySelector('#diagnostics-status')
  if (!diagnostics || !button || !status) return
  if (typeof bridge !== 'function') return
  diagnostics.removeAttribute('hidden')
  button.addEventListener('click', async () => {
    button.disabled = true
    status.textContent = '正在打开日志文件夹…'
    try {
      const opened = await bridge('open_logs_dir')
      status.textContent = opened
        ? '已在系统文件管理器中打开日志文件夹。'
        : '无法打开日志文件夹，请检查目录权限后重试。'
    } catch (error) {
      status.textContent = typeof error === 'string'
        ? error
        : '无法打开日志文件夹，请检查目录权限。'
    } finally {
      button.disabled = false
    }
  })
}

/**
 * 待偏好恢复后再绑定输入，避免启动读取覆盖用户抢先进行的修改。
 * @returns {Promise<void>} 表单已可交互，桌面显示请求已入队。
 */
async function initialize() {
  report('storage', await preferences.ready)
  document.querySelector('#host').textContent = invoke ? '桌面模式 · Tauri 与 Rust' : '浏览器预览 · 未连接 Rust 内核'
  reflect()
  if (/Mac/.test(navigator.platform)) document.querySelector('#settings-key').textContent = '⌘ ,'
  document.querySelector('#settings-open').addEventListener('click', openSettings.bind(null, 'appearance'))
  document.querySelector('#settings-close').addEventListener('click', closeSettings)
  settingsDialog.addEventListener('cancel', cancelSettings)
  settingsDialog.addEventListener('close', resetDialogPosition)
  settingsBar.addEventListener('pointerdown', startDialogDrag)
  settingsBar.addEventListener('pointermove', moveDialog)
  settingsBar.addEventListener('pointerup', endDialogDrag)
  settingsBar.addEventListener('pointercancel', endDialogDrag)
  settingsBar.addEventListener('lostpointercapture', endDialogDrag)
  window.addEventListener('resize', confineDialogAfterResize)
  navigation.addEventListener('click', selectCategory)
  /** 标题栏主题按钮与设置表单共用同一偏好通道和保存队列，避免写入两份外观状态。 */
  themeToggle?.addEventListener('click', toggleTitlebarMode)
  // data-mode 是实际明暗的唯一渲染数据源；观察它可同时覆盖用户切换、原生回包与系统媒体变化。
  new MutationObserver(syncThemeToggle).observe(document.documentElement, {
    attributes: true, attributeFilter: ['data-mode']
  })
  syncThemeToggle()
  form.addEventListener('click', pinSystemPalette)
  form.addEventListener('change', changePreference)
  reset.addEventListener('click', resetSection)
  window.addEventListener('hashchange', showSection)
  window.addEventListener('keydown', handleShortcut)
  await loadRegistry(invoke)
  document.body.inert = false
  showSection()
  initializeNavigator(links, navigationLocked, {categories, openSettings, closeSettings})
  preferences.dark.addEventListener('change', systemAppearanceChanged)
  syncWindow(true)
  initializeEnvironment(invoke)
  initializeProbe(invoke)
  initializeCodex(invoke)
  initializeProject(invoke)
  initializeRepairPreview(invoke)
  initializeUpdates(preferences)
  initializeLogs(invoke)
}

initialize()
