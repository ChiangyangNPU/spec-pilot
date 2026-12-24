/**
 * 当前项目的知识编辑和历史查看。只在 Rust 返回成功后切换修订，输入留在窗口内。
 * @param {Function} bridge 已选项目的桌面命令桥。
 * @returns {object} 供项目控制器使用的选择切换和离开检查。
 */
function initializeKnowledge(bridge) {
  /** 按页面内固定后缀获取知识控件，避免引入用户提供的选择器。 */
  function field(name) {
    return document.querySelector('#knowledge-' + name)
  }
  const panel = field('body')
  const list = field('list')
  const status = field('status')
  const search = field('search')
  const filter = field('filter')
  const title = field('title')
  const body = field('text')
  const enabled = field('enabled')
  const role = field('role')
  const save = field('save')
  const refresh = field('refresh')
  const apply = field('apply')
  const older = field('older')
  const latest = field('latest')
  const roles = new Map()
  for (const option of document.querySelector('#agent-role').options) {
    roles.set(option.value, option.textContent)
    for (const control of [role, filter]) control.add(new Option(option.textContent, option.value))
  }
  let session

  /** 当前编辑尚未保存时明确询问。请求进行中不允许跨项目或丢弃输入。 */
  async function discard() {
    const view = session
    return !view || (!view.busy && (!view.dirty || (await confirmAction('丢弃当前尚未保存的知识修改？') && view === session)))
  }

  /** 按照宿主的 UTF-8 字节预算提示剩余容量，最终判定由 Rust 执行。 */
  function budget() {
    const encoder = new TextEncoder()
    field('budget').textContent = '标题 ' + encoder.encode(title.value).length + ' / 160 · 正文 ' +
      encoder.encode(body.value).length + ' / 4096 字节'
  }

  /** 仅过滤已选项目的本地数据。标题、正文和匹配提示一律按纯文本插入。 */
  function renderList() {
    list.replaceChildren()
    const term = search.value.trim().toLowerCase()
    for (const entry of session.data.items) {
      const m = entry.material
      if (filter.value && m.role && m.role !== filter.value) continue
      if (!(m.title + '\n' + m.body).toLowerCase().includes(term)) continue
      const button = document.createElement('button')
      button.type = 'button'
      if (session.entry?.item === entry.item) button.setAttribute('aria-current', 'true')
      const info = document.createElement('small')
      info.textContent = '#' + entry.item + ' · v' + entry.seq + ' · ' + (roles.get(m.role) || '所有角色') + (m.enabled ? '' : ' · 已停用')
      button.append(m.title, info)
      /** 放弃当前编辑后才切换到另一条最新修订。 */
      button.onclick = async function inspect() {
        if (await discard()) edit(entry)
      }
      list.append(button)
    }
    if (!list.childElementCount) list.textContent = session.data.items.length ? '没有匹配的条目。' : '暂无知识，可在此新建第一条。'
  }

  /**
   * 展示新建表单、最新版本或只读历史。历史查看不会覆盖当前修订。
   * @param {object|null} entry 当前修订，新建时为空。
   * @param {boolean} history 是否仅查看历史。
   */
  function edit(entry, history = false) {
    session.entry = entry
    session.dirty = false
    const material = entry?.material
    field('heading').textContent = entry ? (history ? '历史只读' : '编辑条目') + ' #' + entry.item + ' · v' + entry.seq : '新建条目'
    title.value = material?.title ?? ''
    body.value = material?.body ?? ''
    role.value = material?.role ?? ''
    enabled.checked = material?.enabled ?? true
    title.readOnly = body.readOnly = role.disabled = enabled.disabled = save.hidden = history
    older.hidden = !entry?.previous
    latest.hidden = !history
    budget()
    renderList()
  }

  /** 输入更改不自动写入，切换页面后仍可继续编辑。 */
  function changed() {
    session.dirty = true
    status.textContent = '有尚未保存的修改。'
    budget()
  }

  /** 读取或提交单一意图。旧项目的返回和失败不能覆盖新项目状态。 */
  async function load(event) {
    const view = session
    if (!view || view.busy) return
    const target = event?.currentTarget
    if (target !== save && !await discard()) return
    if (target === apply && !await confirmAction('将当前运行切换至知识 v' + view.data.version + '？已有 Agent 交接将失效，正式文件不变。')) return
    if (view !== session || view.busy) return
    const request = target === save ? {
      kind: 'Save', version: view.data.version, previous: view.entry?.seq ?? null,
      material: {title: title.value.trim(), body: body.value, role: role.value || null, enabled: enabled.checked}
    } : target === apply ? {
      kind: 'Apply', version: view.data.version,
      ticket: {command: crypto.randomUUID(), expected: view.data.expected}
    } : null
    panel.inert = apply.disabled = refresh.disabled = view.busy = true
    try {
      if (target === older) {
        const entry = await bridge('knowledge_revision', {selection: view.selection, seq: view.entry.previous})
        if (view === session && entry.item === view.entry.item) edit(entry, true)
        return
      }
      const data = await bridge('knowledge', {selection: view.selection, request})
      if (view !== session) return
      view.data = data
      panel.hidden = false
      field('version').textContent = data.items.length + ' 条知识 · 最新 v' + data.version +
        (data.run ? ' · 运行 #' + data.run + ' 固定 v' + data.baseline : ' · 下次创建运行时固定最新版本')
      apply.hidden = !data.run || data.baseline === data.version
      edit(target === save ? data.items[0] : data.items.find(e => e.item === view.entry?.item) ?? null)
      status.textContent = target === save ? '已保存新版本。' : target === apply ? '运行知识已更新。' : ''
      if (request) window.dispatchEvent(new Event('knowledge-saved'))
      if (target === apply) document.querySelector('#refresh-flow').click()
    } catch (error) {
      if (view === session) status.textContent = typeof error === 'string' ? error : '无法核对知识版本，请刷新。'
    } finally {
      view.busy = false
      if (view === session) panel.inert = apply.disabled = refresh.disabled = false
    }
  }

  /** 新建前询问是否放弃当前编辑，避免直接覆盖输入。 */
  async function create() {
    if (await discard()) {
      edit(null)
      status.textContent = ''
      title.focus()
    }
  }

  /** 历史模式只读，可直接返回最近加载的本条最新版。 */
  function restoreLatest() {
    edit(session.data.items.find(e => e.item === session.entry.item))
  }

  /** 导航回来时仅在没有未保存内容的情况下重新核对项目版本。 */
  function enter() {
    if (location.hash === '#knowledge' && session && !session.dirty) load()
  }

  /** 更换项目清除输入、检索条件、旧角色和历史，避免跨项目显示。 */
  function select(selection) {
    session = selection == null ? null : {selection}
    panel.hidden = apply.hidden = true
    panel.inert = apply.disabled = false
    refresh.disabled = !session
    list.replaceChildren()
    search.value = filter.value = title.value = body.value = role.value = ''
    field('version').textContent = field('heading').textContent = field('budget').textContent = ''
    status.textContent = session ? '' : '请先打开项目。'
    enter()
  }
  for (const button of [refresh, save, apply, older]) button.addEventListener('click', load)
  for (const control of [title, body, role, enabled]) control.addEventListener('input', changed)
  field('new').addEventListener('click', create)
  search.addEventListener('input', renderList)
  filter.addEventListener('change', renderList)
  latest.addEventListener('click', restoreLatest)
  window.addEventListener('hashchange', enter)
  return {select, discard}
}

/**
 * Agent 的引用选择与正文预览。只向任务提交本轮明确选择的修订号与摘要。
 * @param {Function} bridge 项目命令桥。
 * @returns {object} 运行变化后的重置入口及本轮选择读取器。
 */
function initializeReferences(bridge) {
  const role = document.querySelector('#agent-role')
  const library = document.querySelector('#agent-library')
  const choices = document.querySelector('#agent-choices')
  const status = document.querySelector('#agent-library-status')
  const preview = document.querySelector('#agent-selected')
  let current

  /** 保留勾选顺序对应的展示顺序，禁止从正文或标题构造引用。 */
  function chosen() {
    return [...choices.querySelectorAll(':checked')].map(box => ({seq: Number(box.value), hash: box.dataset.hash}))
  }

  /** 收起预览时仍显示外发引用，达到四条后阻止继续增加。 */
  function summarize() {
    const refs = chosen()
    preview.textContent = refs.length ? '本次起草附加项目知识 · ' + refs.map(ref => 'v' + ref.seq).join('、') : ''
    for (const box of choices.querySelectorAll('input')) box.disabled = !box.checked && refs.length >= 4
  }

  /** 清除上一次选择。切换任务、作者、阶段或运行后不得隐式复用。 */
  function reset() {
    choices.replaceChildren()
    preview.textContent = ''
    library.open = false
    status.textContent = '展开后核对运行中的可用知识。'
    if (current) current.pending = null
  }

  /** 用户主动展开时读取冻结快照，迟到响应不能复用旧项目或旧角色。 */
  async function inspect() {
    const view = current
    if (!view || !library.open || choices.childElementCount) return
    const request = {}
    view.pending = request
    status.textContent = '正在读取知识快照…'
    try {
      const data = await bridge('knowledge', {selection:view.selection, request:null})
      if (view !== current || view.pending !== request) return
      if (!data.run || data.run !== view.run || data.baseline !== view.baseline) {
        status.textContent = '请先创建运行或在运行中心刷新。'
        return
      }
      for (const entry of data.pinned) {
        const m = entry.material
        if (m.role && m.role !== role.value) continue
        const box = document.createElement('input')
        const label = document.createElement('label')
        const content = document.createElement('pre')
        box.type = 'checkbox'
        box.value = entry.seq
        box.dataset.hash = entry.hash
        box.addEventListener('change', summarize)
        label.append(box, ' #' + entry.item + ' · v' + entry.seq + ' · ' + m.title)
        content.textContent = m.body
        choices.append(label, content)
      }
      status.textContent = '运行快照 v' + data.baseline + (data.baseline < data.version ? ' · 有新版可手动应用' : '') +
        (choices.childElementCount ? ' · 最多四条，后续评审及修订沿用相同引用。' : ' · 当前角色没有可引用的条目。')
    } catch {
      if (view === current && view.pending === request) status.textContent = '无法读取项目知识，请收起后重试。'
    }
  }

  /** 运行身份或知识基线变化时撤销勾选。 */
  function select(selection, flow) {
    if (current?.selection === selection && current?.run === flow?.run && current?.stage === flow?.stage &&
        current?.baseline === flow?.knowledge && current?.status === flow?.status) return
    current = {selection, run:flow?.run, baseline:flow?.knowledge, stage:flow?.stage, status:flow?.status}
    reset()
  }
  role.addEventListener('change', reset)
  library.addEventListener('toggle', inspect)
  window.addEventListener('knowledge-saved', reset)
  return {select, chosen, reset}
}
