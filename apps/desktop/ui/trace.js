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
  const impact = document.querySelector('#impact')
  const baseline = document.querySelector('#impact-base')
  const compare = document.querySelector('#impact-load')
  const summary = document.querySelector('#impact-status')
  const result = document.querySelector('#impact-result')
  let comparison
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

  /** 立即移除过期结果，并让尚未完成的比较在返回时失效。 */
  function resetImpact() {
    comparison = null
    compare.disabled = false
    result.replaceChildren()
    summary.textContent = ''
  }

  /**
   * 分别列出旧版和目标的显式引用。缺失的整行、没有标注与未验证要分别显示。
   * @param {string} label 版本侧别。
   * @param {string|null} text 对应需求表格原文。
   * @param {object|null} row 同侧追踪关系，不使用过去的用例通过结论。
   * @returns {HTMLElement} 可直接插入的纯文本对照栏。
   */
  function side(label, text, row) {
    const column = document.createElement('pre')
    column.textContent = row ? [label, text.trimEnd(),
      '模块和接口 · ' + ([...row.modules,...row.interfaces].join('、') || '无关联'),
      '任务 · ' + (row.tasks.join('、') || '无关联'),
      '源码 · ' + (row.code.join('、') || '无标注'),
      '用例 · ' + (Object.keys(row.cases).join('、') || '无关联'),
      ...row.gaps].join('\n') : label + ' · 无此需求'
    return column
  }

  /** 按当前目标绘制完整文件清单与逐条影响，首个变动默认展开。 */
  function showImpact(data) {
    const target = data.event == null ? '当前工作区' : '验收 #' + data.event
    summary.textContent = '验收 #' + data.base + ' → ' + target + ' · ' + data.changes.length + ' 项需求或关联变化'
    const files = document.createElement('p')
    files.textContent = '变动文件 · ' + (data.files.join('、') || '无')
    const advice = document.createElement('p')
    advice.textContent = (data.context ? '需求说明或格式也有变化，请核对完整文档。' : '') +
      '范围依据显式关联和源码标注。未变文件可保留供复核。新运行须重新确认、冻结并执行完整回归。'
    result.append(files,advice)
    for (const [index,item] of data.changes.entries()) {
      const section = document.createElement('details')
      const title = document.createElement('summary')
      const kind = !item.previous ? '新增' : !item.current ? '移除' : item.before === item.after ? '关联调整' : '修改'
      title.textContent = item.requirement + ' · ' + kind
      section.open = index === 0
      const pair = document.createElement('div')
      pair.className = 'columns'
      pair.append(side('基线',item.before,item.previous),side('目标',item.after,item.current))
      section.append(title,pair)
      result.append(section)
    }
  }

  /** 比较只绑定已显示的目标矩阵，切换项目、版本、输入或页面后丢弃所有迟到响应。 */
  async function analyze() {
    if (!snapshot || comparison) return
    resetImpact()
    const value = baseline.value.trim()
    const base = value ? Number(value) : null
    if (value && (!/^[1-9][0-9]*$/.test(value) || !Number.isSafeInteger(base))) {
      summary.textContent = '请填写正整数事件号，或留空。'
      return
    }
    const current = {}
    comparison = current
    compare.disabled = true
    summary.textContent = '正在核对交付和需求关联…'
    try {
      const data = await bridge('change_impact',{selection:session,base,event,revision:snapshot.revision})
      if (current !== comparison) return
      if (location.hash !== '#trace') return clear()
      if (data.event !== event || data.revision !== snapshot.revision || base != null && base !== data.base) throw Error('来源已变化')
      showImpact(data)
    } catch (error) {
      if (comparison === current) {
        if (location.hash !== '#trace') return clear()
        result.replaceChildren()
        summary.textContent = typeof error === 'string' ? error : '对比失败，请刷新矩阵后重试。'
      }
    } finally {
      if (comparison === current) {
        comparison = null
        compare.disabled = false
      }
    }
  }
  baseline.addEventListener('input',resetImpact)
  compare.addEventListener('click',analyze)

  /** 切换时立即丢弃旧项目的内容，不在刷新异常后展示旧结论。 */
  function clear() {
    resetImpact()
    baseline.value = ''
    impact.open = false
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
      if (location.hash !== '#trace') return clear()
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
      if (request === current && location.hash === '#trace') status.textContent = typeof error === 'string' ? error : '追踪版本不可用，请重新核对。'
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
