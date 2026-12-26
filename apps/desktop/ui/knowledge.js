/** 项目知识和运行快照共用的本地全文匹配，不存储搜索记录或构造外部查询。 */

/** 条目的小写文本缓存。条目数不设上限后，避免每次按键都把整库正文重新折叠一遍。 */
const lowered = new WeakMap()

/**
 * 按空白分词，不区分大小写，所有词都须命中，可跨分类、标题和正文。
 * 每个条目只折叠一次小写文本，之后的检索只做子串查找。
 * @param {object} material 当前已校验条目。
 * @param {string} query 窗口搜索输入。
 * @returns {string|null} 空串表示仅元数据匹配或无需片段，null 表示不匹配。
 */
function knowledgeMatch(material,query) {
  const terms = query.toLowerCase().trim().split(/\s+/).filter(Boolean)
  let text = lowered.get(material)
  if (!text) {
    const body = material.body.toLowerCase()
    text = {body,all:[material.category || '未分类',material.title,body].join('\n').toLowerCase()}
    lowered.set(material,text)
  }
  const {body,all} = text
  if (!terms.every(term => all.includes(term))) return null
  const term = terms.find(word => body.includes(word))
  if (!term) return ''
  const index = body.indexOf(term)
  const start = Math.max(0,index-18)
  const end = index+term.length+32
  return (start ? '…' : '')+material.body.slice(start,end)+(material.body.length>end ? '…' : '')
}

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
  const category = field('category')
  const group = field('group')
  const picker = field('import')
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
    field('budget').textContent = '标题 ' + encoder.encode(title.value).length + (session.importing ? ' / 140' : ' / 160') +
      ' · 正文 '+encoder.encode(body.value).length+(session.importing ? ' / 1048576' : ' / 262144')+
      ' · 分类 '+encoder.encode(category.value.trim()).length+' / 48 字节'
  }

  /** 仅过滤已选项目的本地数据。标题、正文和匹配提示一律按纯文本插入。 */
  function renderList() {
    list.replaceChildren()
    const term = search.value
    for (const entry of session.data.items) {
      const m = entry.material
      if (filter.value && m.role && m.role !== filter.value) continue
      if (group.value && group.value !== (m.category || '未分类')) continue
      const snippet = knowledgeMatch(m,term)
      if (snippet === null) continue
      const button = document.createElement('button')
      button.type = 'button'
      if (session.entry?.item === entry.item) button.setAttribute('aria-current', 'true')
      const info = document.createElement('small')
      info.textContent = '#' + entry.item + ' · v' + entry.seq + ' · ' + (roles.get(m.role) || '所有角色') + (m.enabled ? '' : ' · 已停用')
      info.textContent += ' · '+(m.category || '未分类')
      button.append(m.title, info)
      if (snippet) {
        const excerpt = document.createElement('small')
        excerpt.textContent = snippet
        button.append(excerpt)
      }
      /** 放弃当前编辑后才切换到另一条最新修订。 */
      button.onclick = async function inspect() {
        if (await discard()) edit(entry)
      }
      list.append(button)
    }
    field('count').textContent = '匹配 '+list.childElementCount+' / '+session.data.items.length
    if (!list.childElementCount) list.textContent = session.data.items.length ? '没有匹配的条目。' : '暂无知识，可在此新建第一条。'
  }

  /**
   * 展示新建表单、最新版本或只读历史。历史查看不会覆盖当前修订。
   * @param {object|null} entry 当前修订，新建时为空。
   * @param {boolean} history 是否仅查看历史。
   */
  function edit(entry, history = false) {
    session.importing = false
    body.maxLength = 262144
    save.textContent = '保存新版本'
    session.entry = entry
    session.dirty = false
    const material = entry?.material
    field('heading').textContent = entry ? (history ? '历史只读' : '编辑条目') + ' #' + entry.item + ' · v' + entry.seq : '新建条目'
    category.value = material?.category ?? ''
    title.value = material?.title ?? ''
    body.value = material?.body ?? ''
    role.value = material?.role ?? ''
    enabled.checked = material?.enabled ?? true
    category.readOnly = title.readOnly = body.readOnly = role.disabled = enabled.disabled = save.hidden = history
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
    if (target === save && view.importing && !await confirmAction('导入核对过的文档？每段最多 262144 字节，长文档会保存为多个独立条目，当前运行快照不变。')) return
    if (target === apply && !await confirmAction('将当前运行切换至知识 v' + view.data.version + '？已有 Agent 交接将失效，正式文件不变。')) return
    if (view !== session || view.busy) return
    const request = target === save ? {
      kind: view.importing ? 'Import' : 'Save', version: view.data.version, ...(view.importing ? {} : {previous:view.entry?.seq ?? null}),
      material: {title: title.value.trim(), category:category.value.trim(), body: body.value, role: role.value || null, enabled: enabled.checked}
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
      const previous = view.data?.version
      const selected = group.value
      const categories = new Set(data.items.map(entry => entry.material.category).filter(Boolean))
      field('categories').replaceChildren(...Array.from(categories,value => new Option(value,value)))
      categories.add('未分类')
      group.replaceChildren(new Option('全部分类',''),...Array.from(categories,value => new Option(value,value)))
      if (categories.has(selected)) group.value = selected
      view.data = data
      panel.hidden = false
      field('version').textContent = data.items.length + ' 条知识 · 最新 v' + data.version +
        (data.run ? ' · 运行 #' + data.run + ' 固定 v' + data.baseline : ' · 下次创建运行时固定最新版本')
      apply.hidden = !data.run || data.baseline === data.version
      edit(target === save ? data.items[0] : data.items.find(e => e.item === view.entry?.item) ?? null)
      status.textContent = target === save ? '已保存新版本。' : target === apply ? '运行知识已更新。' : ''
      if (request?.kind === 'Import') status.textContent = '已导入 '+(data.version-previous)+' 条知识，运行快照未变。'
      if (request) window.dispatchEvent(new Event('knowledge-saved'))
      if (target === apply) document.querySelector('#refresh-flow').click()
    } catch (error) {
      if (view === session) status.textContent = typeof error === 'string' ? error : '无法核对知识版本，请刷新。'
    } finally {
      view.busy = false
      if (view === session) panel.inert = apply.disabled = refresh.disabled = false
    }
  }

  /** 文件取消、选择错误和导入冲突均不替换当前输入。确认写入前只在窗口预览。 */
  async function previewDocument() {
    const view = session
    if (!view || !await discard() || view !== session || view.busy) return
    panel.inert = apply.disabled = refresh.disabled = view.busy = true
    try {
      const result = await bridge('preview_knowledge',{selection:view.selection})
      if (view !== session) return
      if (!result) {
        status.textContent = '已取消选择，原输入不变。'
        return
      }
      edit(null)
      view.importing = true
      body.maxLength = 1048576
      title.value = result[0]
      body.value = result[1]
      field('heading').textContent = '导入预览 · 核对正文与适用角色'
      save.textContent = '确认导入文档'
      changed()
      status.textContent = '尚未保存。长文档将按每段最多 262144 字节拆分，请移除敏感内容。'
    } catch (error) {
      if (view === session) status.textContent = typeof error === 'string' ? error : '无法读取文档。'
    } finally {
      if (view === session) panel.inert = apply.disabled = refresh.disabled = view.busy = false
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
    group.replaceChildren()
    field('categories').replaceChildren()
    field('count').textContent = category.value = ''
    search.value = filter.value = title.value = body.value = role.value = ''
    field('version').textContent = field('heading').textContent = field('budget').textContent = ''
    status.textContent = session ? '' : '请先打开项目。'
    enter()
  }
  for (const button of [refresh, save, apply, older]) button.addEventListener('click', load)
  group.addEventListener('change',renderList)
  picker.addEventListener('click',previewDocument)
  for (const control of [title, body, category, role, enabled]) control.addEventListener('input', changed)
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
  const find = document.querySelector('#agent-find')
  const clear = document.querySelector('#agent-clear-refs')
  const entries = new Map()

  /** 搜索仅影响候选可见性，已选条目持续显示在独立清单。 */
  function filterChoices() {
    for (const [box,material] of entries) {
      const label = box.parentElement
      label.hidden = label.nextElementSibling.hidden = knowledgeMatch(material,find.value) === null
    }
  }

  /** 仅取消本轮尚未发送的引用，保留可选项和检索条件。 */
  function uncheckAll() {
    for (const box of entries.keys()) box.checked = false
    summarize()
  }
  clear.addEventListener('click',uncheckAll)
  find.addEventListener('input',filterChoices)
  let current

  /** 保留勾选顺序对应的展示顺序，禁止从正文或标题构造引用。 */
  function chosen() {
    return [...choices.querySelectorAll(':checked')].map(box => ({seq: Number(box.value), hash: box.dataset.hash}))
  }

  /** 收起预览时仍显示外发引用。条数不设上限，合计体积由 Rust 按单次发送预算复核。 */
  function summarize() {
    const refs = chosen()
    clear.disabled = !refs.length
    preview.replaceChildren()
    const encoder = new TextEncoder()
    let size = 0
    for (const [box,material] of entries) {
      if (!box.checked) continue
      size += encoder.encode(material.body).length
      const remove = document.createElement('button')
      remove.textContent = '移除 v'+box.value+' · '+material.title+' ×'
      /** 从清单取消一项，筛选隐藏的候选同步取消。 */
      remove.onclick = function uncheck() {
        box.checked = false
        summarize()
      }
      preview.append(remove)
    }
    // 仅正文就已超过单次发送上限时提前提示；任务和角色指令还会占用同一份预算。
    if (refs.length) preview.prepend('本次引用 '+refs.length+' 条 · 正文 '+size+' 字节（未含任务和指令）'+
      (size > 1048576 ? '，已超过 1 MiB，发送前会被拒绝，请减少引用' : ''))
  }

  /** 清除上一次选择。切换任务、作者、阶段或运行后不得隐式复用。 */
  function reset() {
    entries.clear()
    find.value = ''
    clear.disabled = true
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
        entries.set(box,m)
        label.append(box, ' #' + entry.item + ' · v' + entry.seq + ' · ' + (m.category || '未分类')+' / '+m.title)
        content.textContent = m.body
        choices.append(label, content)
      }
      filterChoices()
      status.textContent = '运行快照 v' + data.baseline + (data.baseline < data.version ? ' · 有新版可手动应用' : '') +
        (choices.childElementCount ? ' · 条数不限，合计受单次发送 1 MiB 上限约束，后续评审及修订沿用相同引用。' : ' · 当前角色没有可引用的条目。')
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
