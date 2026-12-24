/**
 * 从项目库读取只读追踪矩阵。窗口只做筛选和展示，禁止由报告文字推断执行结果。
 * @param {Function} bridge 受已选项目约束的桌面命令。
 * @returns {object} 切换目录和跳转至验收事件的操作。
 */
function initializeTrace(bridge) {
  const body = document.querySelector('#trace-body')
  const rows = document.querySelector('#trace-rows')
  const status = document.querySelector('#trace-status')
  const refresh = document.querySelector('#trace-refresh')
  const live = document.querySelector('#trace-live')
  const search = document.querySelector('#trace-search')
  const filter = document.querySelector('#trace-filter')
  const issues = document.querySelector('#trace-issues')
  let session
  let event = null
  let request
  let snapshot

  /** 用文本节点填充单元格，换行保留每个编号、位置或诊断。 */
  function cell(row, values) {
    const target = row.insertCell()
    target.textContent = values.join('\n') || '—'
    return target
  }

  /** 检索整行关联，不把其他需求的观察值计入当前行。 */
  function render() {
    rows.replaceChildren()
    if (!snapshot) return
    const query = search.value.trim().toLowerCase()
    const mode = filter.value
    for (const item of snapshot.rows) {
      const cases = Object.entries(item.cases)
      if (mode === 'gaps' && !item.gaps.length) continue
      if (mode === 'failed' && !cases.some(([, value]) => value === false)) continue
      if (mode === 'missing' && cases.length && cases.every(([, value]) => value !== null)) continue
      const columns = [
        [item.requirement + ' · ' + item.title, '需求第 ' + item.line + ' 行', ...item.criteria],
        [...item.modules, ...item.interfaces],
        [...item.tasks, ...item.code],
        Object.keys(item.cases), item.gaps
      ]
      if (query && !columns.flat().some(value => value.toLowerCase().includes(query))) continue
      const row = rows.insertRow()
      for (const values of columns.slice(0, 3)) cell(row, values)
      const verdicts = row.insertCell()
      for (const [id, result] of cases) {
        const tag = document.createElement('span')
        tag.className = result === null ? 'pending' : result ? 'new' : 'old'
        tag.textContent = id + ' · ' + (result === null ? '待验证' : result ? '通过' : '失败')
        verdicts.append(tag)
      }
      if (!cases.length) verdicts.textContent = '无用例'
      cell(row, item.gaps).classList.toggle('gap', item.gaps.length > 0)
    }
    document.querySelector('#trace-count').textContent = rows.rows.length ? '显示 ' + rows.rows.length + ' 项' : '没有匹配的需求'
  }

  /** 切换时立即丢弃旧项目的内容，不在刷新异常后展示旧结论。 */
  function clear() {
    request = snapshot = null
    body.hidden = true
    issues.textContent = ''
    rows.replaceChildren()
  }

  /** 校验本次请求身份和历史模式，历史读取失败不会回退到当前项目。 */
  async function load() {
    clear()
    if (session == null || location.hash !== '#trace') return
    const current = {}
    request = current
    refresh.disabled = true
    live.hidden = event == null
    status.textContent = '正在核对材料与执行记录…'
    try {
      const data = await bridge('trace_matrix', {selection: session, event})
      if (request !== current) return
      if (data.event !== event) throw new Error('来源错误')
      snapshot = data
      const source = event == null ? '工作区 · 已发布文件' : '历史交付 · 事件 #' + event
      status.textContent = source + ' · ' + (data.run ? '运行 #' + data.run : '未创建运行') +
        ' · ' + data.revision.slice(0, 12) + '\n' + (data.execution || '当前版本没有可核对的行为观测')
      const cases = new Map(data.rows.flatMap(row => Object.entries(row.cases)))
      document.querySelector('#trace-total').textContent = data.rows.length
      document.querySelector('#trace-gaps').textContent = data.rows.filter(row => row.gaps.length).length
      document.querySelector('#trace-passed').textContent = [...cases.values()].filter(value => value === true).length + ' / ' + cases.size
      document.querySelector('#trace-issues-title').textContent = '门禁待处理项 · ' + data.issues.length
      issues.textContent = data.issues.join('\n') || '当前契约核对无阻塞项。'
      render()
      body.hidden = false
    } catch (error) {
      if (request === current) status.textContent = typeof error === 'string' ? error : '追踪版本不可用，请重新核对。'
    } finally {
      if (request === current) refresh.disabled = false
    }
  }

  /** 普通导航回到工作树。点击历史事件后仅本次进入使用历史来源。 */
  function enter() {
    if (location.hash === '#trace') load()
    else {
      event = null
      clear()
    }
  }
  /** 清空过滤条件以免新选择的历史记录被旧关键字遮蔽。 */
  function resetFilters() {
    search.value = ''
    filter.value = 'all'
  }
  /** 指定历史事件，或在用户明确请求后回到当前工作区。 */
  function open(seq) {
    resetFilters()
    event = seq
    if (location.hash === '#trace') load()
    else location.hash = 'trace'
  }
  /** 从历史交付返回工作树。 */
  function currentFiles() {
    open(null)
  }
  /** 切换项目并撤销未结束的旧查询。 */
  function select(selection) {
    session = selection
    event = null
    resetFilters()
    clear()
    refresh.disabled = selection == null
    live.hidden = true
    status.textContent = '请先在项目首页选择目录。'
    enter()
  }

  refresh.addEventListener('click', load)
  live.addEventListener('click', currentFiles)
  search.addEventListener('input', render)
  filter.addEventListener('change', render)
  window.addEventListener('hashchange', enter)
  return {select, open}
}
