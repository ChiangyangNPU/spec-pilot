/**
 * 维护当前项目的事件窗口。刷新与执行串行，前端不提供路径与执行结果。
 * @param {Function} invoke 桌面桥。
 * @returns {Function} 切换或撤销当前目录时调用。
 */
function initializeRuns(invoke) {
  const panel = document.querySelector('#project-runs')
  const status = panel.querySelector('[role=status]')
  const list = panel.querySelector('ol')
  const buttons = panel.querySelectorAll('button')
  const retry = panel.querySelector('#retry-node')
  const older = panel.querySelector('#older-events')
  const contracts = panel.querySelector('#contracts')
  const start = panel.querySelector('#inventory')
  const labels = {running: '开始', finished: '检查结束', failed: '失败', interrupted: '中断', blocked: '阻塞'}
  const repairs = panel.querySelector('#active-repairs')
  let current

  /**
   * 指导语单独提交。失败时保留用户输入，不对旧项目回写。
   * @param {object} guidance 绑定运行、版本和命令编号的人工指导。
   */
  async function guide(guidance) {
    const view = current
    if (!view || view.busy) return
    view.busy = true
    for (const button of buttons) button.disabled = true
    try {
      const snapshot = await invoke('project_runs', {selection: view.selection, guidance})
      if (current === view) show(snapshot, false)
    } catch (error) {
      if (current === view) status.textContent = typeof error === 'string' ? error : '指引保存失败。'
    } finally {
      view.busy = false
      if (current === view) for (const button of buttons) button.disabled = false
    }
  }

  /**
   * 分页追加，不把项目文本解释为 HTML。首屏才允许更新可执行版本。
   * @param {object} snapshot 原子快照。
   * @param {boolean} append 是否向下浏览历史。
   */
  function show(snapshot, append) {
    if (!append) {
      list.replaceChildren()
      renderRepairs(repairs, snapshot.repairs ?? [], guide)
      current.version = snapshot.version
      current.latest = snapshot.events[0]
      retry.hidden = !['interrupted', 'failed'].includes(current.latest?.kind)
      contracts.hidden = start.hidden = false
    }
    for (const item of snapshot.events) {
      const row = document.createElement('li')
      const node = item.node === 'inventory' ? '清单' : '文档'
      row.textContent = '#' + item.seq + ' · 运行 ' + item.run + ' / 尝试 ' + item.attempt + ' · ' + node + ' · ' +
        labels[item.kind] + ' · ' + new Date(item.at).toLocaleString('zh-CN') + '\n' + item.detail
      list.append(row)
    }
    current.before = snapshot.events.at(-1)?.seq
    older.hidden = !(current.before > 1)
    status.textContent = snapshot.version ? '项目版本 ' + snapshot.version + ' · 最新事件在前' : '暂无记录，可发起首次检查。'
  }

  /**
   * 只有用户主动操作才读库。旧目录返回时只丢弃结果，不改写新项目。
   * @param {MouseEvent} event 按钮决定查询、启动或重试。
   * @returns {Promise<void>} 更新列表或展示冲突原因。
   */
  async function request(event) {
    const view = current
    if (!view || view.busy) return
    const target = event.currentTarget
    const append = target === older
    view.busy = true
    for (const button of buttons) button.disabled = true
    status.textContent = '正在核对运行记录…'
    try {
      const action = target === start || target === contracts || target === retry ? {
        node: target === retry ? view.latest.node : target === contracts ? 'contracts' : 'inventory',
        expected: view.version, command: crypto.randomUUID(), retry: target === retry
      } : null
      const snapshot = await invoke('project_runs', {selection: view.selection, action, before: append ? view.before : null})
      if (current === view) show(snapshot, append)
    } catch (error) {
      if (current === view) {
        status.textContent = typeof error === 'string' ? error : '记录不可用，请刷新。'
        list.replaceChildren()
        contracts.hidden = start.hidden = retry.hidden = older.hidden = true
      }
    } finally {
      view.busy = false
      if (current === view) for (const button of buttons) button.disabled = false
    }
  }
  for (const button of buttons) button.addEventListener('click', request)

  /** 更换代次后清空上次结果并撤销原生目录引用。 */
  return function select(selection) {
    if (current && selection == null) invoke('forget_project', {selection: current.selection}).catch(() => {})
    current = selection == null ? null : {selection}
    repairs.replaceChildren()
    panel.hidden = !current
    list.replaceChildren()
    for (const button of buttons) button.disabled = false
    contracts.hidden = start.hidden = retry.hidden = older.hidden = true
    status.textContent = '记录保存在本机，清除预检结果不会删除历史。'
  }
}
