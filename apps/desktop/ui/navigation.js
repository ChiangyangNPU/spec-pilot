/**
 * 工作台导航与任务反馈。所有目的地来自现有页面或明确列出的面板，搜索词不能构造地址。
 * @typedef {object} Destination
 * @property {string} page 侧栏已有的页面标识。
 * @property {string} title 面向用户的标题。
 * @property {string} [keywords] 附加检索词。
 * @property {string} [panel] 可选定位元素，必须仍属于目标页面。
 */

/**
 * 接收已有控制器的请求进度，不持有取消权限或模型内容。
 * @param {string} page 任务所在页面。
 * @param {string} label 简短的任务类型。
 * @returns {object} 显示本次状态与结束后移除入口的方法。
 */
function initializeActivity(page, label) {
  const button = document.querySelector('#activity')
  /** 只有执行器发出真实开始通知后，调用者才会传入执行中状态。 */
  function show(phase) {
    button.dataset.page = page
    button.textContent = label+' · '+phase+' ↗'
    button.hidden = false
  }
  /** 仅清理所属页面的提示，不影响其他控制器。 */
  function clear() {
    if (button.dataset.page !== page) return
    button.hidden = true
    button.textContent = button.dataset.page = ''
  }
  return {show,clear}
}

/**
 * 统一页面跳转、键盘查找与到达后的焦点处理。最近顺序只保留在当前窗口。
 * @param {HTMLAnchorElement[]} links 工作台已有的页面链接。
 * @param {Function} locked 返回安装确认或安装过程是否锁住导航。
 * @param {object} settings 独立面板的分类链接、打开和关闭操作。
 */
function initializeNavigator(links, locked, settings) {
  const dialog = document.querySelector('#quick-dialog')
  const input = document.querySelector('#quick-query')
  const list = document.querySelector('#quick-options')
  const aliases = {
    team:'团队 协作 自托管 成员 评审 team',designer:'流程模板 模板中心 编辑流程 编排 template recipe',
    home:'首页 项目 home project',center:'运行 历史 run center',editor:'需求 文档 srs edit',
    review:'审批 验收 review',agent:'模型 协作 codex claude gemini',pipeline:'研发 测试 编译 pipeline build',
    trace:'追踪 交付 trace',knowledge:'知识 文档导入 分类 全文搜索 knowledge',project:'预检 文件 project',
    appearance:'设置 主题 颜色 深色 浅色 theme appearance',reading:'设置 字号 布局 reading',
    strategy:'设置 策略 strategy',environment:'环境 工具链 检查 environment',about:'关于 版本 更新 update'
  }
  const panels = [
    {page:'center',title:'运行历史回放',keywords:'运行回放 历史回放 时间线 replay history',panel:'flow-history'},
    {page:'center',title:'节点执行日志',keywords:'节点日志 日志 log 节点 退出码',panel:'logs'},
    {page:'agent',title:'Agent 角色中心',keywords:'角色模板 执行器 配置 提示词 profile',panel:'profiles'},
    {page:'agent',title:'会话历史与上下文',keywords:'会话管理 会话整理 Agent 归档 保存 session',panel:'sessions'},
    {page:'home',title:'研发仪表盘',keywords:'项目进度 运行统计 缺陷趋势 待审批 耗时 dashboard',panel:'dashboard'},
    {page:'home',title:'待办中心',keywords:'我的任务 待我评审 inbox todo',panel:'inbox'},
    {page:'home',title:'Git 工作区',keywords:'分支 提交 git',panel:'git-panel'},
    {page:'home',title:'最近项目',keywords:'recent',panel:'recents'}
  ]
  const pages = [...links,...settings.categories].map(link => ({
    page:link.hash.slice(1),title:link.textContent.trim(),keywords:aliases[link.hash.slice(1)],
    setting:settings.categories.includes(link)
  }))
  const recent = []
  let options = []
  let index = -1
  let pending
  const key = document.querySelector('#quick-key')
  if (/Mac/.test(navigator.platform)) key.textContent = '⌘ K'

  /** 以页面可见性之外的实际锁与项目授权投影判断面板可用性。 */
  function available({page,panel}) {
    const section = document.getElementById(page)
    let element = document.getElementById(panel)
    if (!element || !section?.contains(element) || element.closest('[inert]')) return false
    while (element !== section) {
      if (element.hidden) return false
      element = element.parentElement
    }
    return true
  }

  /** 切换后再次核对目标，失效的面板只回到页面标题。快捷键不触发按钮点击。 */
  function arrive() {
    if (dialog.open) dialog.close()
    const link = links.find(item => item.hasAttribute('aria-current'))
    const page = link?.hash.slice(1)
    if (link && window.innerWidth > 620) link.scrollIntoView({block:'nearest'})
    const target = pending
    pending = null
    if (!page || locked()) return
    const old = recent.indexOf(page)
    if (old >= 0) recent.splice(old,1)
    recent.unshift(page)
    if (recent.length > 5) recent.pop()
    if (page !== target?.page || document.querySelector('dialog[open]')) return
    let focus = document.querySelector('#heading')
    if (target.panel && available(target)) {
      const node = document.getElementById(target.panel)
      if (node.tagName === 'DETAILS') node.open = true
      focus = node.querySelector(':scope > summary') ?? node
    }
    focus.focus({preventScroll:true})
    if (focus.id === 'heading') {
      window.scrollTo(0,0)
      // 桌面壳把页面级滚动收敛到 main（body 锁定不滚动），window 复位之外需同步复位 main；
      // 浏览器预览下 main 不滚动，该调用为空操作。
      document.querySelector('main')?.scrollTo({top:0})
    } else focus.scrollIntoView({block:'center'})
  }

  /** 仅接受已注册页面，跨页沿用既有片段事件和未保存草稿的保护逻辑。 */
  function go(destination) {
    const route = pages.find(entry => entry.page === destination.page)
    if (locked() || !route) return
    if (route.setting) return settings.openSettings(route.page)
    settings.closeSettings()
    pending = destination
    if (location.hash === '#'+destination.page) arrive()
    else location.hash = destination.page
  }

  /** 根据实时属性取目标。任务入口只定位到取消控件或状态，不调用任务命令。 */
  function jump(event) {
    const button = event.currentTarget
    const page = button.dataset.page
    let panel = button.dataset.panel
    if (button.id === 'activity') {
      const prefix = page === 'agent' ? 'agent' : 'pipe'
      const cancel = document.getElementById(prefix+'-cancel')
      panel = cancel.hidden || cancel.disabled ? prefix+'-status' : cancel.id
    }
    go({page,panel})
  }

  /** 更新活动选项及读屏关联，输入焦点始终留在搜索框中。 */
  function highlight(next) {
    list.children[index]?.setAttribute('aria-selected','false')
    index = options.length ? (next+options.length)%options.length : -1
    const row = list.children[index]
    if (!row) {
      input.removeAttribute('aria-activedescendant')
      return
    }
    row.setAttribute('aria-selected','true')
    input.setAttribute('aria-activedescendant',row.id)
    row.scrollIntoView({block:'nearest'})
  }

  /** 无查询时优先列出最近访问的其他页面，检索时按标题优先，再匹配别名。 */
  function search() {
    const terms = input.value.trim().toLowerCase().split(/\s+/)
    const empty = !terms[0]
    /** 同一词组必须全部命中，标题直接命中优先于模糊的附加关键词。 */
    function rank(item) {
      const title = item.title.toLowerCase()
      if (empty) {
        const pos = recent.indexOf(item.page)
        return !item.panel && pos > 0 ? pos : 6
      }
      if (terms.every(term => title.includes(term))) return 0
      const combined = (title+' '+(item.keywords ?? '')).toLowerCase()
      return terms.every(term => combined.includes(term)) ? 1 : 2
    }
    options = [...pages,...panels.filter(available)].filter(item => empty || rank(item)<2).sort((a,b) => rank(a)-rank(b))
    list.replaceChildren()
    index = -1
    for (const [i,item] of options.entries()) {
      const row = document.createElement('div')
      row.id = 'destination-'+i
      row.setAttribute('role','option')
      row.setAttribute('aria-selected','false')
      row.dataset.index = i
      const label = document.createElement('span')
      const parent = pages.find(entry => entry.page === item.page)
      label.textContent = item.panel ? parent.title : item.page === recent[0] ? '当前页面' :
        recent.includes(item.page) ? '最近访问' : (item.page === 'project' || document.getElementById(item.page).classList.contains('workspace')) ? '工作台' : '设置'
      row.append(item.title,label)
      list.append(row)
    }
    document.querySelector('#quick-empty').hidden = !!options.length
    document.querySelector('#quick-count').textContent = options.length+' 个位置'
    list.scrollTop = 0
    highlight(0)
  }

  /** 其他模态优先，打开时按当前项目重新计算候选。 */
  function open() {
    if (locked() || document.querySelector('dialog[open]:not(#settings-dialog)')) return
    input.value = ''
    dialog.showModal()
    search()
    input.focus()
  }

  /** 选择后由浏览器先恢复原焦点，随后导航到目标页。 */
  function choose(position) {
    const destination = options[position]
    if (!destination || locked()) return
    dialog.close()
    go(destination)
  }

  /** 鼠标点击文字或右侧标签时都按同一行的编号定位。 */
  function click(event) {
    const row = event.target.closest('[role=option]')
    if (row) choose(Number(row.dataset.index))
  }

  /** 输入法确认、其他模态和安装期间不接管键盘。Esc 使用浏览器的原生关闭行为。 */
  function shortcut(event) {
    if (event.isComposing || event.defaultPrevented || event.altKey) return
    if ((event.metaKey || event.ctrlKey) && !event.shiftKey && event.key.toLowerCase() === 'k') {
      event.preventDefault()
      if (!event.repeat) open()
      return
    }
    if (!dialog.open || event.target !== input || event.metaKey || event.ctrlKey || event.shiftKey) return
    if (['ArrowUp','ArrowDown','Enter'].includes(event.key)) {
      event.preventDefault()
      if (event.key === 'Enter') choose(index)
      else highlight(index + (event.key === 'ArrowUp' ? -1 : 1))
    }
  }

  /** 关闭后不保留输入词，避免在下一次项目中出现旧检索。 */
  function clear() {
    if (dialog.open) return
    input.value = ''
    input.removeAttribute('aria-activedescendant')
    options = []
    list.replaceChildren()
  }
  document.querySelector('#quick-open').addEventListener('click',open)
  /** 通过关闭按钮退出时保留当前页面。 */
  document.querySelector('#quick-close').addEventListener('click',function dismiss() { dialog.close() })
  dialog.addEventListener('close',clear)
  input.addEventListener('input',search)
  list.addEventListener('click',click)
  for (const button of document.querySelectorAll('[data-page]')) button.addEventListener('click',jump)
  window.addEventListener('keydown',shortcut)
  window.addEventListener('hashchange',arrive)
  arrive()
}
