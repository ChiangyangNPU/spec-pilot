/**
 * 执行器自检。每次请求独占一个进度通道，界面只能取消 Rust 分配的运行编号。
 * 子进程输出只写入文本节点，不能触发项目操作或改变阶段判定。
 */

/**
 * 按观测事实生成说明，不把退出码当作用例或门禁结论。
 * @param {{kind: string, code?: number, signal?: number}} outcome 执行库的最终状态。
 * @returns {string} 可直接显示的结果。
 */
function describeProbe(outcome) {
  switch (outcome.kind) {
    case 'exited': return '退出码 ' + outcome.code
    case 'signaled': return '收到信号 ' + outcome.signal
    case 'cancelled': return '已取消'
    case 'timedOut': return '已超时并停止'
    case 'startFailed': return '未能启动子进程'
    default: return '无法确认进程状态'
  }
}

/**
 * 绑定主动运行和取消。浏览器预览不提供运行入口，打开分类时也不会启动进程。
 * @param {Function|undefined} invoke Tauri 命令桥。
 */
function initializeProbe(invoke) {
  if (!invoke) return
  const panel = document.querySelector('#probe')
  const button = document.querySelector('#run-probe')
  const stop = document.querySelector('#cancel-probe')
  const status = document.querySelector('#probe-status')
  const output = document.querySelector('#probe-output')
  const warning = document.querySelector('#probe-warning')
  const history = document.querySelector('#probe-history')
  const records = document.querySelector('#probe-records')
  const summary = document.querySelector('#history-status')
  let active = null

  /**
   * 查询最近五次尝试。查询和运行互斥，避免旧结果覆盖刚完成的执行。
   * @returns {Promise<void>} 更新记录列表或显示读取失败提示。
   */
  async function loadHistory() {
    if (active || history.disabled) return
    history.disabled = button.disabled = true
    records.hidden = true
    records.replaceChildren()
    summary.textContent = '正在读取记录…'
    try {
      const recent = await invoke('probe_history')
      for (const entry of recent) {
        const row = document.createElement('li')
        const label = document.createElement('time')
        const started = new Date(entry.startedMs)
        label.dateTime = started.toISOString()
        label.textContent = '#' + entry.id + ' · ' + started.toLocaleString('zh-CN', {hour12: false})
        const outcome = entry.outcome
          ? describeProbe(entry.outcome) + ' · ' + entry.elapsedMs + ' 毫秒'
          : '中断 · 结果未知'
        row.append(label, outcome)
        records.append(row)
      }
      const interrupted = recent.some(entry => !entry.outcome)
      summary.textContent = !recent.length ? '暂无自检记录。' : interrupted
        ? '发现中断记录。点击运行可重新开始，原记录会保留。'
        : '按启动顺序显示最近 ' + recent.length + ' 次记录。'
      records.hidden = recent.length === 0
    } catch (error) {
      summary.textContent = typeof error === 'string' ? error : '自检记录暂不可用，请重试。'
    } finally {
      history.textContent = '刷新记录'
      history.disabled = button.disabled = false
    }
  }

  /**
   * 同一时刻只发送一次请求。以对象身份隔离迟到的编号通知和取消响应。
   * @returns {Promise<void>} 执行完成或失败后恢复按钮。
   */
  async function start() {
    if (active || button.disabled) return
    history.disabled = true
    warning.hidden = true
    records.hidden = true
    records.replaceChildren()
    summary.textContent = '运行结束后可查看最近五次记录。'
    const request = {id: null}
    active = request
    button.hidden = true
    stop.hidden = false
    stop.disabled = true
    output.hidden = true
    output.textContent = ''
    status.textContent = '正在准备样例…'
    try {
      const onStarted = new window.__TAURI__.core.Channel()
      /** 编号 0 同样有效。只有当前活动请求收到编号时才能取消。 */
      onStarted.onmessage = function acceptRun(id) {
        if (active !== request || request.id !== null) return
        request.id = id
        stop.disabled = false
        status.textContent = '正在运行内置样例…'
      }
      const result = await invoke('run_probe', {onStarted})
      status.textContent = describeProbe(result.outcome) + ' · 耗时 ' + result.elapsedMs + ' 毫秒'
      if (result.saved === false) {
        warning.textContent = '本次结果未能保存，重开后记录将显示为中断。'
        warning.hidden = false
      }
      if (result.stderr) {
        output.textContent = result.stderr
        output.hidden = false
      }
    } catch (error) {
      status.textContent = typeof error === 'string' ? error : '自检未完成，请重试。'
    } finally {
      active = null
      history.disabled = false
      stop.hidden = true
      button.hidden = false
      button.textContent = '重新运行'
    }
  }

  /**
   * 取消意图不能覆盖真实结束状态。命令失败时保留本次编号，允许再次请求。
   * @returns {Promise<void>} 取消请求已送达或提示发送失败，最终结果仍由启动命令返回。
   */
  async function cancel() {
    const request = active
    if (!request || request.id === null || stop.disabled) return
    stop.disabled = true
    status.textContent = '正在请求取消…'
    try {
      const accepted = await invoke('cancel_probe', {id: request.id})
      if (active === request) status.textContent = accepted ? '正在等待进程停止…' : '正在确认运行结果…'
    } catch {
      if (active !== request) return
      status.textContent = '取消请求未送达，请重试或等待结果。'
      stop.disabled = false
    }
  }

  history.addEventListener('click', loadHistory)
  button.addEventListener('click', start)
  stop.addEventListener('click', cancel)
  panel.hidden = false
}
