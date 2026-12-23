/**
 * 管理当前运行的独立文本任务。每次调用使用一次性通道和编号，拒绝串轮增量。
 * @param {Function} bridge 桌面命令入口。
 * @param {Function} refresh 结算后更新研发事件。
 * @returns {Function} 将运行中心快照投影到输入区。
 */
function initializeAgent(bridge, refresh) {
  const prompt = document.querySelector('#agent-input')
  const output = document.querySelector('#agent-output')
  const send = document.querySelector('#agent-send')
  const stop = document.querySelector('#agent-cancel')
  const title = document.querySelector('#agent-run')
  const status = document.querySelector('#agent-status')
  let current
  let active

  /** 外部任务期间仍可查看其他页面，避免撤销唯一的取消入口。 */
  function lock(busy) {
    for (const button of document.querySelectorAll('#choose-project,#home-open,#clear-project')) button.disabled = busy
    document.querySelector('#center-panel').inert = busy
    prompt.disabled = busy
    send.disabled = busy || current?.flow?.status !== 'Active'
    stop.hidden = true
  }

  /** 仅提交用户输入及运行版本。取消后仍要等待进程退出，不能提前释放本次编号。 */
  async function start() {
    if (active || send.disabled) return
    if (!prompt.value.trim()) {
      status.textContent = '请输入任务。'
      return
    }
    const request = {id: null}
    active = request
    const ticket = {command: crypto.randomUUID(), expected: current.version}
    const onStarted = new window.__TAURI__.core.Channel()
    const onText = new window.__TAURI__.core.Channel()
    /** 原生发送编号后才允许取消。编号零是有效值。 */
    onStarted.onmessage = function started(id) {
      if (active !== request || request.id !== null) return
      request.id = id
      stop.hidden = stop.disabled = false
      status.textContent = '任务执行中…'
    }
    /** 只追加当前任务可见文本，保留用户向上翻阅时的位置。 */
    onText.onmessage = function append(chunk) {
      if (active !== request) return
      const follow = output.scrollTop + output.clientHeight >= output.scrollHeight - 8
      output.append(chunk)
      if (follow) output.scrollTop = output.scrollHeight
    }
    lock(true)
    output.replaceChildren()
    status.textContent = '请在系统窗口核对发送内容。'
    try {
      const result = await bridge('agent_turn', {selection: current.selection, ticket, prompt: prompt.value, onStarted, onText})
      if (active === request) status.textContent = result
    } catch (error) {
      if (active === request) status.textContent = typeof error === 'string' ? error : '任务中断，请检查运行时间线。'
    } finally {
      if (active === request) {
        active = null
        lock(false)
        send.disabled = true
        await refresh()
      }
    }
  }

  /** 仅发取消意图，失败可重试。迟到响应不覆盖下轮状态。 */
  async function cancel() {
    const request = active
    if (request?.id == null || stop.disabled) return
    stop.disabled = true
    status.textContent = '正在等待任务停止…'
    try {
      await bridge('cancel_codex', {id: request.id})
    } catch {
      if (active === request) {
        stop.disabled = false
        status.textContent = '取消失败，可重试。'
      }
    }
  }
  send.addEventListener('click', start)
  stop.addEventListener('click', cancel)
  /** 仅在项目或运行发生变化时清空输出，刷新同一运行保留最后一轮回复。 */
  return function select(selection, snapshot) {
    const flow = snapshot?.current
    if (current?.selection !== selection || current?.flow?.run !== flow?.run) {
      output.replaceChildren()
      prompt.value = ''
      status.textContent = '等待提交任务'
    }
    current = {selection, flow, version: snapshot?.version}
    send.disabled = !!active || flow?.status !== 'Active'
    title.textContent = flow?.status === 'Active' ? '当前运行 #' + flow.run : '请在运行中心创建或恢复运行。'
  }
}
