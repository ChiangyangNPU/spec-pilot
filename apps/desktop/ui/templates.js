/**
 * 生成审阅与比较共用的只读图定义。任务转义换行，以免文本中的指令混入节点标题。
 * @param {object} graph Rust 校验过的完整图。
 * @param {boolean} includeVersion 比较时忽略版号本身。
 * @returns {string} 按保存顺序排列的配置文本。
 */
function describeTemplate(graph,includeVersion = true) {
  const heading = includeVersion ? '项目模板 v'+graph.version+' · ' : ''
  const lines = [heading+(graph.name || '未命名')+' · 并发上限 '+(graph.parallel ?? 1)]
  lines.push(...describeReviews(graph))
  for (const step of convertGraph(graph,nodeKey).steps) {
    const before = step.needs.map(key => stepTitle(key)).join('、')
    const name = instanceTitle(step)+(step.subflow ? ' · v'+step.subflow : '')
    lines.push(name+' · '+(before ? before+' '+conditions[step.when] : '起点'))
    if (step.action) lines.push('  '+JSON.stringify(actionName(step.action)))
    if (step.agent) {
      const {provider,role,material,task} = step.agent
      lines.push('  '+[provider,role,material,JSON.stringify(task)].join(' · '))
      if (step.agent.custom) {
        lines.push('  '+mappingSummary(step.agent.custom))
        lines.push('  定义及参数 · '+JSON.stringify(step.agent.custom))
      }
    }
  }
  return lines.join('\n')
}

/**
 * 负责历史浏览与原生导入确认。和编辑器共享项目身份、忙碌标志与未保存保护。
 * @param {Function} bridge 受限桌面命令。
 * @param {Function} current 返回当前编辑会话。
 * @param {Function} apply 仅复制或导入成功时交付完整图。
 * @param {Function} flush 替换版本前等待布局持久化。
 * @param {Function} unapplied 检查尚未应用的实例配置。
 * @returns {object} 供选择项目和保存时清理预览。
 */
function initializeCatalog(bridge,current,apply,flush,unapplied) {
  /** 同一页面只存在一个模板中心。 */
  function field(key) { return document.querySelector('#templates'+(key ? '-'+key : '')) }
  const panel = field()
  const editor = document.querySelector('#recipe')
  const source = field('source')
  const other = field('other')
  const status = field('status')
  const detail = field('detail')
  const commit = field('apply')
  let preview

  /** 取消尚未提交的窗口意图，防止误用先前的预览编号。 */
  function clearPreview() {
    preview = null
    detail.hidden = commit.hidden = true
    detail.textContent = status.textContent = ''
  }

  /** 切换项目或基准版本后，清空旧项目名称、任务和待确认内容。 */
  function reset(ready) {
    clearPreview()
    panel.open = false
    panel.hidden = !ready
    source.replaceChildren()
    other.replaceChildren()
    field('more').hidden = true
    availability()
  }

  /** 无历史版本仍可导入，两侧选中同一版本时禁止无意义对比。 */
  function availability() {
    for (const key of ['inspect','copy','export']) field(key).disabled = !source.value
    field('diff').disabled = !source.value || !other.value || source.value === other.value
    source.disabled = other.disabled = !source.options.length
  }

  /** 在倒序版本清单末尾追加更早的记录。首屏优先对比相邻版本。 */
  function appendPage(rows) {
    const first = source.options.length === 0
    for (const row of rows) {
      const label = 'v'+row.version+' · '+(row.name || '未命名')
      for (const list of [source,other]) list.add(new Option(label,String(row.version)))
    }
    if (first && rows.length > 1) other.selectedIndex = 1
    field('more').hidden = !rows.length || rows.at(-1).version <= 1
    status.textContent = source.options.length ? '已载入 '+source.options.length+' 个项目版本。' : '尚未保存模板，可先导入或编辑后保存。'
    availability()
  }

  /** 读取指定历史版本，未保存草稿不会作为历史定义。 */
  async function read(selection,version) {
    const [graph] = await bridge('recipe',{selection,version,draft:null,save:false})
    return graph
  }

  /** 串行处理版本读取和原生文件选择。用户取消或导入失败都保留编辑器草稿。 */
  async function perform(action) {
    const view = current()
    if (!view?.graph || view.busy) return
    const selection = view.selection
    const version = Number(source.value)
    const expected = view.graph.version
    const id = preview
    if (action !== 'apply') clearPreview()
    view.busy = editor.inert = true
    try {
      if (['copy','apply'].includes(action) && unapplied()) {
        status.textContent = unapplied()
        return
      }
      if (['copy','apply'].includes(action) && !await flush() &&
          !await confirmAction('布局未能保存，仍要放弃本地布局？')) return
      if (current() !== view) return
      if (action === 'page') {
        const before = Number(source.options[source.options.length-1]?.value) || null
        const rows = await bridge('template_page',{selection,before})
        if (current() === view) appendPage(rows)
      } else if (action === 'pick') {
        const plan = await bridge('preview_template',{selection,expected})
        if (current() !== view) return
        if (!plan) { status.textContent = '已取消选择。'; return }
        const [token,graphs] = plan
        preview = token
        detail.textContent = graphs.map(graph => describeTemplate(graph)).join('\n\n')
        detail.hidden = commit.hidden = false
        status.textContent = '预览 '+graphs.length+' 个版本 · 根模板将保存为 v'+graphs.at(-1).version+'。请核对全部任务和审批问题。'
      } else if (action === 'apply') {
        if (id == null || !await confirmAction('将预览的全部版本追加到本项目，并将根模板用于新运行？'+(view.dirty ? '当前草稿将被替换。' : '')) || current() !== view) return
        clearPreview()
        const graph = await bridge('import_template',{selection,id})
        if (current() === view) apply(graph,false)
      } else if (action === 'export') {
        if (!await confirmAction('导出已保存的 v'+version+' 及引用版本？文件包含任务、节点参数和审批问题，请核对敏感内容。') || current() !== view) return
        const saved = await bridge('export_template',{selection,version})
        if (current() === view) status.textContent = saved ? '已导出模板包。' : '已取消导出。'
      } else {
        const graph = await read(selection,version)
        if (current() !== view) return
        if (action === 'copy') {
          if (view.dirty && !await confirmAction('丢弃未保存的模板修改，复制选中版本为草稿？') || current() !== view) return
          const name = Array.from(graph.name || '模板 v'+version).slice(0,75).join('')+' 副本'
          apply({...graph,name,version:expected},true)
        } else if (action === 'diff') {
          const second = await read(selection,Number(other.value))
          if (current() !== view) return
          const left = describeTemplate(graph,false)
          const right = describeTemplate(second,false)
          if (left === right) status.textContent = '两个版本配置相同。'
          else await reviewChange('模板 v'+version+' → v'+second.version,left,right,status,'template')
        } else {
          detail.hidden = false
          detail.textContent = describeTemplate(graph)
        }
      }
    } catch (error) {
      if (current() === view) status.textContent = typeof error === 'string' ? error : '模板操作未完成，请重新加载。'
    } finally {
      if (current() === view) view.busy = editor.inert = false
    }
  }

  /** 仅在首次展开时读取版本清单，避免与打开项目时的其他查询争锁。 */
  panel.addEventListener('toggle',function openCatalog() {
    if (panel.open && !source.options.length) perform('page')
  })
  /** 改变对比对象后不再保留上一份文件确认入口。 */
  function choose() { clearPreview(); availability() }
  for (const list of [source,other]) list.addEventListener('change',choose)
  /** 按固定按钮编号派发，外部文本不能指定 IPC 命令。 */
  function invokeAction(event) {
    const key = event.currentTarget.id.slice('templates-'.length)
    perform(key === 'more' ? 'page' : key)
  }
  for (const key of ['more','inspect','copy','export','diff','pick','apply']) field(key).addEventListener('click',invokeAction)
  return {reset}
}
