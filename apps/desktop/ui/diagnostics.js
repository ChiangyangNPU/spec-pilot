/**
 * 只读草稿诊断。可视化已计算的组合，节点定位复用画布选择逻辑。
 * @param {Function} field 取得编辑器控件。
 * @param {Function} current 读取当前编辑会话。
 * @param {Function} invoke 原生桥，只传项目选择与当前草稿。
 * @param {Function} locate 选中根图节点，不改变依赖。
 * @param {Function} unapplied 检查尚未应用的参数映射。
 * @returns {object} 随编辑器重绘核对结果及丢弃过期报告的方法。
 */
function initializeDiagnostics(field,current,invoke,locate,unapplied) {
  const panel = field('diagnosis')
  const summary = field('summary')
  const list = field('findings')
  const inputs = field('inputs')
  const scenario = field('scenario')
  const sample = field('sample')
  const status = field('status')
  let report
  let snapshot

  /** 清除本次结果和全部身份关联，避免切换项目后继续使用旧定位按钮。 */
  function clear() {
    report = snapshot = null
    panel.hidden = true
    summary.textContent = sample.textContent = ''
    inputs.replaceChildren()
    list.replaceChildren()
    for (const node of field('map').querySelectorAll('[data-finding]')) delete node.dataset.finding
  }

  /** 只有图内容不变时才在新绘制的画布上保留标记，布局和选中项不属于模板。 */
  function refresh() {
    if (!report) return
    if (snapshot !== JSON.stringify(current()?.graph) || unapplied()) {
      clear()
      return
    }
    const keys = new Set(report.findings.filter(item => item.node).map(item => nodeKey(item.node)))
    for (const button of field('map').querySelectorAll('button[data-kind]')) {
      if (keys.has(button.dataset.kind)) button.dataset.finding = report.scenarios.length ? 'tip' : 'error'
    }
  }

  /** 按 Rust 指定的位顺序选取结果，避免在前端实现第二套条件求值器。 */
  function choose() {
    if (!report?.scenarios.length) return
    let mask = 0
    for (const [index,box] of inputs.querySelectorAll('input').entries()) {
      if (box.checked) mask |= 1 << index
    }
    const result = report.scenarios[mask]
    const names = result.hits.map(kind => stepTitle(nodeKey(kind)))
    sample.textContent = (result.allowed ? '可继续核对' : '执行被阻断')+' · '+result.batches+' 批任务 · 命中 '+(names.join('、') || '无')
  }

  /** 定位之前再次校验会话及草稿，忽略过期报告和非按钮点击。 */
  function focusIssue(event) {
    const key = event.target.closest('button')?.dataset.target
    if (key && report && snapshot === JSON.stringify(current()?.graph)) locate(key)
  }

  /** 显示所有独立错误或推演建议。缺少根图定位的报告不会指向同名子图节点。 */
  function render(data) {
    report = data
    const total = data.scenarios.length
    const allowed = data.scenarios.filter(item => item.allowed).length
    summary.textContent = total ? '条件推演 · '+allowed+' / '+total+' 种组合可继续 · '+data.findings.length+' 项建议' :
      '草稿有 '+data.findings.length+' 项问题，请修改后重新诊断'
    for (const item of data.findings) {
      const row = document.createElement('li')
      const message = document.createElement('strong')
      const hint = document.createElement('small')
      message.textContent = item.message
      hint.textContent = item.hint
      row.append(message,hint)
      if (item.node) {
        const key = nodeKey(item.node)
        const button = document.createElement('button')
        button.type = 'button'
        button.dataset.target = key
        button.textContent = '定位 '+stepTitle(key)
        row.append(button)
      }
      list.append(row)
    }
    scenario.hidden = !total
    if (total) {
      for (const kind of data.inputs) {
        const label = document.createElement('label')
        const box = document.createElement('input')
        box.type = 'checkbox'
        box.checked = true
        label.append(box,stepTitle(nodeKey(kind)))
        inputs.append(label)
      }
      choose()
    }
    panel.hidden = false
    refresh()
  }

  /** 一次点击只提交一次不可变草稿。失败时保留表单、连线与历史，不发布版本。 */
  async function diagnose() {
    const owner = current()
    if (!owner?.graph || owner.busy) return
    clear()
    if (unapplied()) {
      status.textContent = unapplied()
      return
    }
    owner.busy = field().inert = true
    snapshot = JSON.stringify(owner.graph)
    status.textContent = '正在检查流程结构与条件…'
    try {
      const data = await invoke('diagnose_recipe',{selection:owner.selection,draft:convertGraph(owner.graph,nodeKind)})
      if (current() !== owner || snapshot !== JSON.stringify(owner.graph)) return
      status.textContent = '基于 v'+owner.graph.version+' 的草稿 · 仅检查流程，未执行或保存'
      render(data)
    } catch (error) {
      if (current() !== owner) return
      clear()
      status.textContent = typeof error === 'string' ? error : '无法诊断，请核对模板版本与当前项目。'
    } finally {
      if (owner === current()) owner.busy = field().inert = false
    }
  }
  inputs.addEventListener('change',choose)
  list.addEventListener('click',focusIssue)
  field('diagnose').addEventListener('click',diagnose)
  document.getElementById('custom-instance').addEventListener('input',clear)
  return {clear,refresh}
}
