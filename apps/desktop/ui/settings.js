/**
 * 设置窗口控制器。表单只更新偏好模型，原生外观、持久化与策略预览各自处理异步结果。
 * 文件读写和阶段判定分别留给偏好模块与 Rust 内核。
 */
const {state, defaults, save, invoke} = preferences
const form = document.querySelector('form')
const notice = document.querySelector('#notice')
const reset = document.querySelector('#reset')
const policy = document.querySelector('#policy')
const navigation = document.querySelector('nav')
const links = [...navigation.querySelectorAll('a')]
const updateDialog = document.querySelector('#update-confirm')
const messages = {storage: '', appearance: '', preview: ''}
let current
let appearanceQueue = Promise.resolve()
let previewId = 0
let saveId = 0

/**
 * 只更新指定来源的反馈，避免标题栏或预览错误掩盖写盘失败。
 * @param {'storage'|'appearance'|'preview'} source 反馈来源。
 * @param {string} message 要显示的文字，空串表示清除此项。
 */
function report(source, message) {
  messages[source] = message
  notice.textContent = Object.values(messages).filter(Boolean).join(' ')
}

/**
 * 同步一次标题栏主题。即使调用失败，队列也要能继续处理下一次选择。
 * @param {Preferences['mode']} mode 入队时用户选定的模式。
 * @returns {Promise<void>} 本次同步和对应提示均已完成。
 */
async function updateWindow(mode) {
  try {
    await invoke('set_appearance', {mode})
    report('appearance', '')
  } catch {
    report('appearance', '原生窗口外观未能同步。')
  }
}

/** 串行发送原生主题命令，避免慢请求晚于新选择生效。浏览器只更新 CSS。 */
function syncWindow() {
  if (invoke) appearanceQueue = appearanceQueue.then(updateWindow.bind(null, state.mode))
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

/** 根据地址片段切换分类。未知片段回到外观，离开策略页时使未完成的预览失效。 */
function showSection() {
  // WebView 的历史前进和后退不经过导航链接。安装期间仍应保留进度和错误提示。
  if (navigationLocked()) {
    if (location.hash !== '#about') location.replace('#about')
    return
  }
  const active = links.find(link => link.hash === location.hash) || links[0]
  for (const link of links) {
    if (link === active) link.setAttribute('aria-current', 'page')
    else link.removeAttribute('aria-current')
    document.querySelector(link.hash).hidden = link !== active
  }
  current = document.querySelector(active.hash)
  document.querySelector('#heading').textContent = active.textContent
  document.querySelector('.preview').hidden = !['appearance', 'reading'].includes(current.id)
  reset.hidden = current.id === 'about'
  if (current.id === 'strategy') preview()
  else {
    ++previewId
    report('preview', '')
  }
  window.scrollTo(0, 0)
}

/** 从偏好状态回填开关和单选组。直接设置属性以避免触发表单 change 事件和重复保存。 */
function reflect() {
  for (const [name, value] of Object.entries(state)) {
    const input = form.elements.namedItem(name)
    if (typeof value === 'boolean') input.checked = value
    else input.value = value
  }
}

/**
 * 保存当前状态，只有最新一次操作能更新提示，避免前一次成功掩盖待写或失败状态。
 * @param {string} success 成功后显示的提示，普通编辑结束时清空反馈。
 * @returns {Promise<void>} 保存完成并按请求顺序更新提示。
 */
async function saveChanges(success = '') {
  const request = ++saveId
  if (invoke) report('storage', '正在保存设置…')
  const warning = await save()
  if (request === saveId) report('storage', warning || success)
}

/**
 * 处理用户修改，只联动当前字段依赖的原生能力。
 * @param {Event} event 来自已注册设置项的表单变更。
 */
function changePreference({target}) {
  if (!Object.hasOwn(defaults, target.name)) return
  state[target.name] = target.type === 'checkbox' ? target.checked : target.value
  saveChanges()
  if (target.name === 'mode') syncWindow()
  if (target.name === 'strategy') preview()
}

/** 只恢复当前分类，并刷新对应预览。其他页面的个性化选项保持原值。 */
function resetSection() {
  for (const input of current.querySelectorAll('input')) state[input.name] = defaults[input.name]
  saveChanges('已恢复本页默认设置。')
  reflect()
  if (current.id === 'appearance') syncWindow()
  if (current.id === 'strategy') preview()
}

/**
 * 响应 macOS 和 Windows 的设置快捷键，并将键盘焦点交给外观导航。
 * @param {KeyboardEvent} event 当前窗口的按键事件。
 */
function handleShortcut(event) {
  if ((event.metaKey || event.ctrlKey) && event.key === ',') {
    event.preventDefault()
    if (navigationLocked()) return
    location.hash = 'appearance'
    links[0].focus()
  }
}

/**
 * 待偏好恢复后再绑定输入，避免启动读取覆盖用户抢先进行的修改。
 * @returns {Promise<void>} 表单已可交互，桌面显示请求已入队。
 */
async function initialize() {
  report('storage', await preferences.ready)
  document.querySelector('#host').textContent = invoke ? '桌面模式 · Tauri 与 Rust' : '浏览器预览 · 未连接 Rust 内核'
  reflect()
  showSection()
  form.addEventListener('change', changePreference)
  reset.addEventListener('click', resetSection)
  window.addEventListener('hashchange', showSection)
  window.addEventListener('keydown', handleShortcut)
  document.body.inert = false
  syncWindow()
  initializeUpdates(preferences)
}

initialize()
