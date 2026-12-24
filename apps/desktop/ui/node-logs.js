/**
 * 项目级日志浏览器。只向服务端提交筛选条件，终态和退出码均来自 Rust。
 * @param {Function} bridge 已选择项目的命令桥。
 * @returns {object} 清除旧查询、创建运行快捷入口。
 */
function initializeNodeLogs(bridge) {
  /** 查询日志控件，所有路径和摘要都只写入文本节点。 */
  function field(id) { return document.getElementById('logs-' + id) }
  const panel = document.getElementById('logs')
  const list = field('list')
  const status = field('status')
  const more = field('more')
  const states = {Succeeded:'已完成',Reused:'已复用',Failed:'失败',Cancelled:'已取消',Blocked:'未启动',Unknown:'结果未知'}
  const issues = {Preparation:'输入准备',Authorization:'本机授权或程序预检',Execution:'执行或输出校验',Checkpoint:'保存断点',Changed:'材料核对',Assertions:'行为断言'}
  for (const [value,label] of Object.entries(states)) field('state').add(new Option(label,value))
  let project
  let active

  /** 以单次尝试和完整路径区分同一子流程的多次调用。 */
  function render({run,attempt,at,record}) {
    const row = document.createElement('details')
    const title = document.createElement('summary')
    const body = document.createElement('pre')
    row.dataset.state = record.state ?? 'Unknown'
    title.textContent = ['运行 #'+run, '尝试 #'+attempt, '第 '+record.batch+' 批', record.path, states[row.dataset.state],
      record.ms == null ? '' : record.ms+' ms'].filter(Boolean).join(' · ')
    body.textContent = [record.kind+' · 尝试开始于 '+new Date(at).toLocaleString('zh-CN'),
      record.issue && '失败环节 · '+issues[record.issue],
      record.input && '输入摘要 · '+record.input,
      record.output && '输出摘要 · '+record.output,
      ...record.codes.map(([name,code]) => name+' · 退出码 '+code)].filter(Boolean).join('\n')
    row.append(title,body)
    list.append(row)
  }

  /** 任何筛选变化都使旧游标失效，不允许串接两次不同的查询。 */
  function invalidate() {
    active = null
    list.replaceChildren()
    more.hidden = true
    status.textContent = ''
  }

  /** 清空全部条件，切换项目时不保留上个项目的编号或搜索文本。 */
  function clear() {
    invalidate()
    for (const key of ['run','attempt','path','state']) field(key).value = ''
  }

  /** 关闭面板并丢弃旧请求。新项目需要主动展开才读取。 */
  function reset(selection) {
    project = {selection}
    panel.open = false
    clear()
  }

  /**
   * 页请求仅在当前查询仍有效时追加内容，失败时保留已读页和原游标。
   * @param {Event} [event] 加载更多时传入对应按钮事件。
   */
  async function query(event) {
    if (project.selection == null) return
    if (event?.currentTarget !== more) {
      invalidate()
      for (const fieldName of ['run','attempt']) {
        const input = field(fieldName)
        if (!input.checkValidity() || (input.value && !Number.isSafeInteger(input.valueAsNumber))) {
          status.textContent = '请输入有效的正整数编号。'
          return
        }
      }
      active = {filter:{run:Number(field('run').value)||null,attempt:Number(field('attempt').value)||null,
        path:field('path').value.trim(),state:field('state').value,before:null}}
    }
    const request = active
    if (!request || request.busy) return
    request.busy = true
    more.hidden = true
    status.textContent = '正在查询执行记录…'
    try {
      const page = await bridge('node_logs',{selection:project.selection,filter:{...request.filter}})
      if (active !== request) return
      for (const row of page.items) render(row)
      request.filter.before = page.before
      status.textContent = list.childElementCount ? '已显示 '+list.childElementCount+' 条节点记录。' : '没有匹配记录。旧版运行和预演没有节点日志。'
    } catch (error) {
      if (active === request) status.textContent = typeof error === 'string' ? error : '日志暂不可用，请重试。'
    } finally {
      request.busy = false
      if (active === request) more.hidden = request.filter.before == null
    }
  }

  /** 将历史分组绑定到当前项目，不允许过期入口读取下一项目。 */
  function button(run) {
    const owner = project
    const control = document.createElement('button')
    control.textContent = '节点日志'
    /** 折叠时由展开事件发起首次查询，已经展开则直接替换查询。 */
    function inspect() {
      if (owner !== project) return
      clear()
      field('run').value = run
      if (panel.open) query()
      else panel.open = true
      panel.querySelector('summary').focus()
      panel.scrollIntoView({block:'start'})
    }
    control.addEventListener('click',inspect)
    return control
  }

  /** 只响应日志面板自身的展开和折叠。 */
  function toggle() {
    if (panel.open) query()
    else invalidate()
  }
  /** 取消筛选后重新查询整个项目。 */
  function showAll() { clear(); query() }
  /** 输入时丢弃旧结果，按回车应用当前条件。 */
  function submit(event) {
    if (event.key === 'Enter' && !event.isComposing && event.target.matches('input')) query()
  }
  panel.addEventListener('toggle',toggle)
  field('filters').addEventListener('input',invalidate)
  field('filters').addEventListener('keydown',submit)
  field('search').addEventListener('click',query)
  field('reset').addEventListener('click',showAll)
  more.addEventListener('click',query)
  return {reset,button}
}
