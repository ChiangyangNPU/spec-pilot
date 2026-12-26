/**
 * 只向宿主提交固定文档的正文及双版本。Markdown 预览使用文本节点，隔离不可信内容。
 * @param {Function} bridge 桌面调用。
 * @param {Function} published 发布成功后同步项目清单。
 * @returns {object} 项目切换钩子和未保存保护。
 */
function initializeEditor(bridge, published) {
  const panel = document.querySelector('#editor-panel')
  const status = document.querySelector('#editor-status')
  const text = document.querySelector('#srs')
  const preview = document.querySelector('#srs-preview')
  const history = document.querySelector('#revisions')
  const original = document.querySelector('#srs-original')
  const read = document.querySelector('#read-srs')
  const save = document.querySelector('#save-draft')
  const publish = document.querySelector('#publish-srs')
  const template = document.querySelector('#srs-template')
  const compose = document.querySelector('#srs-compose')
  const proposal = document.querySelector('#srs-insert')
  let view
  /** 窗口可编辑的单份正文上限，与宿主的 EDIT_LIMIT 相同；超过时宿主拒绝保存和发布。 */
  const EDIT_LIMIT = 4 * 1024 * 1024
  const encoder = new TextEncoder()

  /** 大文档只预览开头，保留编辑区完整内容，避免构造过量节点。 */
  function paint() {
    preview.replaceChildren()
    let table
    const body = text.value.slice(0, 24000)
    for (const line of body.split('\n').slice(0, 400)) {
      if (/^\|.+\|$/.test(line.trim())) {
        if (!table) {
          table = document.createElement('table')
          preview.append(table)
        }
        const row = table.insertRow()
        for (const cell of line.trim().slice(1, -1).split('|').slice(0, 16)) row.insertCell().textContent = cell.trim()
      } else {
        table = null
        const node = document.createElement(/^#+ /.test(line) ? 'h3' : 'p')
        node.textContent = line.replace(/^#+ /, '')
        preview.append(node)
      }
    }
    if (body.length < text.value.length || body.split('\n').length > 400) preview.append('…预览已截断')
  }

  /** 记录未落盘输入，导航时保留同一个编辑控件。 */
  function changed() {
    view.dirty = true
    // 每个字符至多三个字节：只有字符数可能越界时才按 UTF-8 计字节，避免每次输入都编码整份正文。
    const bytes = text.value.length > EDIT_LIMIT / 3 ? encoder.encode(text.value).length : 0
    status.textContent = bytes > EDIT_LIMIT ? '正文共 '+bytes+' 字节，超过窗口可编辑的 4 MiB，无法保存或发布。需要更大的需求文档请在项目目录中用外部编辑器修改。' : '尚未保存 · 发布将写入项目需求文件'
    paint()
  }

  /** 重新读取和切换目录前，确保用户知道将丢弃的内容。 */
  async function discard() {
    return !view || (!view.busy && (!view.dirty || await confirmAction('尚有未保存的需求内容，确认丢弃？')))
  }

  /** 一次只允许一项读取或保存。失败保留编辑内容，迟到结果不得进入新项目。 */
  async function request(event) {
    const current = view
    const target = event?.currentTarget
    if (!current || current.busy) return
    if ((target === read || target === history) && !(await discard())) {
      history.value = ''
      return
    }
    const write = target === publish || target === save
    const body = write ? publicationText(current.data.text, text.value) : null
    panel.inert = current.busy = true
    status.textContent = '正在核对需求…'
    try {
      const selection = current.selection
      if (target === publish) {
        const accepted = await reviewChange('docs/01-srs.md', current.data.text, body, status, true)
        if (!accepted || current !== view || publicationText(current.data.text, text.value) !== body) {
          if (status.textContent === '正在核对需求…') status.textContent = '未发布，保留编辑内容。'
          return
        }
      }
      if (target === history) {
        const id = Number(history.value)
        const value = id ? await bridge('requirement_revision', {selection, revision: id}) : current.data.text
        if (view === current) {
          text.value = value
          changed()
          history.value = ''
        }
        return
      }
      const edit = write ? {generation: current.data.generation, base: current.data.base, text: body, publish: target === publish} : null
      const data = await bridge('requirement', {selection, edit})
      if (view !== current) return
      current.data = data
      current.dirty = false
      original.textContent = data.text
      // 宿主不送入超过窗口可编辑上限的正文，这里保持只读，避免整份装入文本框卡住界面。
      text.value = data.oversized ? '' : data.draft ?? data.text
      history.replaceChildren(new Option('载入修订…', ''), new Option('磁盘原文', '0'))
      for (const version of data.versions) history.add(new Option('修订 #' + version, version))
      status.textContent = data.oversized ? '需求文档或本机草稿共 '+data.oversized+' 字节，超过窗口可编辑的 4 MiB，未载入窗口。磁盘上的文件不受影响；需要修改请在项目目录中用外部编辑器打开。' :
        data.conflict ? '草稿的基线已变化，请展开磁盘原文手动合并。' :
        target === publish ? '已发布 · ' + data.base.slice(0, 12) : data.draft != null ? '本机草稿 · 尚未发布' : '磁盘版本 · ' + data.base.slice(0, 12)
      paint()
      if (target === publish) published()
    } catch (error) {
      if (view === current) status.textContent = typeof error === 'string' ? error : '读写失败，请保留输入后刷新。'
    } finally {
      if (view === current) {
        panel.inert = current.busy = false
        // 超大文档只读：编辑区与所有写入入口一并停用，磁盘上的文件不会被窗口里的空文本覆盖。
        const locked = !current.data || !!current.data.oversized
        for (const field of [save, publish, text, history, template, compose, proposal]) field.disabled = locked
      }
    }
  }

  /** 模板只填入空编辑区，示例占位项要求用户补全后再确认。 */
  function insert() {
    if (text.value.trim()) {
      status.textContent = '为避免覆盖，请先清空编辑区。'
      return
    }
    text.value = '## 功能需求\n| FR-1 | 目标 | 行为 | AC-1 验收条件 |\n## 非功能需求\n| NFR-1 | 约束 | 阈值 | AC-2 验证方式 |\n## 待确认问题\n| 1 | 请补全需求并删除本行 | 未解决 | 待确认 |'
    changed()
    text.focus()
  }

  /** 延迟至首次访问编辑页再读取正文，首页选择只触发清单与运行摘要。 */
  function enter() {
    if (location.hash === '#editor' && view && !view.data) request()
  }
  /** 清空旧项目正文，包括隐藏的预览与版本列表。 */
  function select(selection) {
    view = selection == null ? null : {selection}
    panel.hidden = !view
    document.querySelector('#editor-empty').hidden = !!view
    text.value = original.textContent = status.textContent = ''
    preview.replaceChildren()
    history.replaceChildren()
    enter()
  }
  /** 准备需求任务，模型发送与项目发布分开确认。 */
  function prepare() {
    prepareAgent('按目标整理 Markdown 需求，只返回正文。包含功能需求、非功能需求、待确认问题三个二级标题。用四列表格列出 FR-1 或 NFR-1、名称、行为、唯一 AC 编号和可测标准。未决问题用数字编号四列表格列出。不要假设问题已经确认。目标如下\n' + text.value, status, 'Analyst', 'docs/01-srs.md')
  }
  /** 载入只改变当前输入，用户可继续编辑和预览。 */
  async function insertReply() {
    const current = view
    const reply = await agentCandidate(status, 'docs/01-srs.md', text)
    if (!reply || view !== current) return
    text.value = reply
    changed()
  }
  compose.addEventListener('click', prepare)
  proposal.addEventListener('click', insertReply)
  text.addEventListener('input', changed)
  template.addEventListener('click', insert)
  for (const button of [read, save, publish]) button.addEventListener('click', request)
  history.addEventListener('change', request)
  window.addEventListener('hashchange', enter)
  return {select, discard}
}
