/**
 * 管理当前运行的独立文本任务。每次调用使用一次性通道和编号，拒绝串轮增量。
 * @param {Function} bridge 桌面命令入口。
 * @param {Function} refresh 结算后更新研发事件。
 * @returns {Function} 将运行中心快照投影到输入区。
 */
function initializeAgent(bridge, refresh) {
  const library = initializeReferences(bridge)
  const prompt = document.querySelector('#agent-input')
  const output = document.querySelector('#agent-output')
  const send = document.querySelector('#agent-send')
  const schedule = document.querySelector('#agent-schedule')
  const stop = document.querySelector('#agent-cancel')
  const title = document.querySelector('#agent-run')
  const status = document.querySelector('#agent-status')
  const errorBox = document.querySelector('#agent-error')
  const provider = document.querySelector('#agent-provider')
  /** 各执行器凭证来源的中文说明：宿主环境变量优先，缺失时只读复用本机对应 CLI 或 CC Switch 的当前供应商配置。 */
  const keyHints = {
    Codex: 'OPENAI_API_KEY 或本机 Codex/CC Switch 当前供应商配置（如 DeepSeek）',
    Claude: 'ANTHROPIC_API_KEY 或本机 Claude Code/CC Switch 当前供应商配置',
    Gemini: 'GEMINI_API_KEY 或本机 Gemini CLI/CC Switch 当前供应商配置',
    DeepSeek: 'DEEPSEEK_API_KEY 或本机 DeepSeek Harness 已保存的密钥'
  }
  /**
   * 在实时输出上方展示醒目错误并滚动到反馈区；传入空消息时隐藏横幅。
   * @param {string} message 已脱敏、可直接展示的错误文本。
   */
  function showError(message) {
    errorBox.textContent = message || ''
    errorBox.hidden = !message
    if (message) {
      errorBox.scrollIntoView({block: 'nearest', behavior: 'smooth'})
      status.focus({preventScroll: true})
    }
  }
  /** 改换服务时丢弃旧输出，保留可手工核对的输入。 */
  provider.addEventListener('change', function switchProvider() {
    present(null)
    output.replaceChildren()
    output.dataset.completed = 'false'
    showError('')
    status.textContent = '请核对任务后重新起草。'
    document.querySelector('#agent-key').textContent = keyHints[provider.value]
  })
  const role = document.querySelector('#agent-role')
  const peer = document.querySelector('#agent-peer')
  const revise = document.querySelector('#agent-revise')
  const draft = document.querySelector('#agent-draft')
  const handoff = document.querySelector('#handoff')
  let last
  let current
  let active
  const history = initializeSessions(bridge, capture, restore)
  const activity = initializeActivity('agent', 'Agent')

  /** 选择明确的原任务或当前输入，草稿不隐式保存已勾选引用。 */
  function capture(completed) {
    const data = completed ? last : {role:role.value, task:prompt.value, target:prompt.dataset.target, references:[]}
    if (!data?.task.trim()) return null
    const {task, candidate, feedback, references} = data
    return {provider:provider.value, target:data.target ?? '', job:{role:data.role,task,candidate:candidate ?? null,feedback:feedback ?? null,references}}
  }

  /** 用户确认后只恢复可编辑材料。清空或恢复绝不发送请求。 */
  function restore(preview) {
    const context = preview?.context
    const job = context?.job
    library.reset()
    provider.value = context?.provider ?? 'Codex'
    provider.dispatchEvent(new Event('change'))
    role.value = job?.role ?? 'General'
    prompt.value = job?.task ?? ''
    prompt.dataset.target = preview?.same ? context.target : ''
    if (preview?.resume) present({...job, target:context.target, references:job.references ?? [], author:role.selectedOptions[0].textContent})
    status.textContent = !job ? '当前上下文已清空。' : preview.resume ? '已恢复交接，下一轮仍需授权。' : '仅恢复原任务，请核对输入和引用后起草。'
  }

  /**
   * 把作者结果和评审意见分别投影到纯文本区，空值清除上个阶段的交接。
   * @param {object|null} next 原任务、目标文件、候选和可选评审意见。
   */
  function present(next) {
    last = next
    document.querySelector('#session-save').disabled = !next
    handoff.hidden = !next
    draft.textContent = next?.candidate ?? ''
    draft.dataset.target = next?.target ?? ''
    document.querySelector('#agent-task').textContent = (next?.task ?? '') +
      (next?.references.length ? '\n引用项目知识 · ' + next.references.map(ref => 'v' + ref.seq).join('、') : '')
    document.querySelector('#agent-feedback').textContent = next?.feedback ?? '等待独立评审'
    document.querySelector('#agent-author').textContent = next ? next.author + ' · ' + (next.target || '自由任务') : ''
    peer.hidden = !next || !!next.feedback
    revise.hidden = !next?.feedback
  }

  /** 外部任务期间仍可查看其他页面，避免撤销唯一的取消入口。 */
  function lock(busy) {
    for (const button of document.querySelectorAll('#choose-project,#home-open,#clear-project')) button.disabled = busy
    document.querySelector('#center-panel').inert = busy
    document.querySelector('#pipeline').inert = busy
    document.querySelector('#agent-selected').inert = busy
    document.querySelector('#agent-library').inert = busy
    document.querySelector('#profiles').inert = busy
    history.lock(busy)
    prompt.disabled = provider.disabled = role.disabled = busy
    peer.disabled = revise.disabled = busy || current?.flow?.status !== 'Active'
    schedule.disabled = send.disabled = busy || current?.flow?.status !== 'Active'
    stop.hidden = true
  }

  /** 仅提交用户输入及运行版本。取消后仍要等待进程退出，不能提前释放本次编号。 */
  async function start(event) {
    if (active || send.disabled) return
    const button = event.currentTarget
    const following = button === peer || button === revise
    if (following && !last) return
    const task = following ? last : {
      role: role.value, task: prompt.value, target: prompt.dataset.target, author: role.selectedOptions[0].textContent,
      candidate: null, feedback: null, references: library.chosen()
    }
    if (!task.task.trim()) {
      status.textContent = '请输入任务。'
      return
    }
    if (!following) library.reset()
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
      activity.show('执行中')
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
    activity.show('等待授权')
    output.dataset.completed = 'false'
    output.replaceChildren()
    showError('')
    status.textContent = '请在系统窗口核对发送内容。'
    try {
      const assignment = {provider: provider.value, role: task.role, task: task.task, candidate: task.candidate, feedback: task.feedback, references: task.references}
      if (button === schedule) {
        const group = await bridge('agent_schedule', {selection: current.selection, ticket, assignment, onStarted, onText})
        if (active !== request) return
        if (group.candidate) present({...task, candidate: group.candidate, feedback: group.feedback})
        output.dataset.completed = String(group.completed === 3)
        status.textContent = '连续调度 · ' + group.completed + ' / 3 · ' + (group.stopped || '修订完成，请核对作者候选。')
        return
      }
      const result = await bridge('agent_turn', {selection: current.selection, ticket, assignment, onStarted, onText})
      if (active === request) {
        const done = result.status === 'Completed' && !!result.body?.trim()
        if (done) {
          output.textContent = result.body
          present(button === peer ? {...task, feedback: result.body} : {...task, candidate: result.body, feedback: null})
        }
        output.dataset.completed = String(done)
        const label = {Completed: '任务完成', Cancelled: '已取消', Failed: '任务失败', Denied: '请求被拒绝'}
        status.textContent = (label[result.status] || '会话未完成') + ' · ' + result.status
        if (!done && (result.status === 'Failed' || result.status === 'Denied')) {
          showError(result.status === 'Denied'
            ? '模型请求触发了只读安全边界并被拒绝，请查看实时输出。'
            : '模型任务未成功完成，请查看实时输出、错误横幅或运行时间线。')
        }
      }
    } catch (error) {
      if (active === request) {
        const message = typeof error === 'string' && error.trim()
          ? error
          : '任务中断，请检查运行时间线。'
        status.textContent = '发送未完成 · 原因见下方红色提示'
        showError(message)
      }
    } finally {
      if (active === request) {
        activity.clear()
        active = null
        lock(false)
        schedule.disabled = send.disabled = peer.disabled = revise.disabled = true
        await refresh()
      }
    }
  }

  /** 仅发取消意图，失败可重试。迟到响应不覆盖下轮状态。 */
  async function cancel() {
    const request = active
    if (request?.id == null || stop.disabled) return
    stop.disabled = true
    activity.show('正在取消')
    status.textContent = '正在等待任务停止…'
    try {
      await bridge('cancel_codex', {id: request.id})
    } catch {
      if (active === request) {
        stop.disabled = false
        activity.show('取消失败')
        status.textContent = '取消失败，可重试。'
      }
    }
  }
  for (const button of [send, schedule, peer, revise]) button.addEventListener('click', start)
  stop.addEventListener('click', cancel)
  /** 仅在项目、运行或阶段发生变化时清空输出，刷新同一运行保留最后一轮回复。 */
  return function select(selection, snapshot) {
    const flow = snapshot?.current
    library.select(selection, flow)
    if (current?.selection !== selection || current?.flow?.run !== flow?.run || current?.flow?.stage !== flow?.stage) {
      present(null)
      role.value = 'General'
      prompt.dataset.target = ''
      output.dataset.completed = 'false'
      output.replaceChildren()
      showError('')
      prompt.value = ''
      status.textContent = '等待提交任务'
    }
    if (current?.flow?.knowledge !== flow?.knowledge) present(null)
    current = {selection, flow, version: snapshot?.version}
    history.select(current)
    schedule.disabled = send.disabled = peer.disabled = revise.disabled = !!active || flow?.status !== 'Active'
    title.textContent = flow?.status === 'Active' ? '当前运行 #' + flow.run : '请在运行中心创建或恢复运行。'
  }
}

/**
 * 准备一份可在发送前编辑的任务。未激活运行或拒绝覆盖时不修改原输入。
 * @param {string} prompt 希望用户核对的文本。
 * @param {HTMLElement} status 来源页面的反馈区域。
 * @param {string} role 根据产物建议的角色。
 * @param {string} target 载入回复时必须一致的文件名。
 */
async function prepareAgent(prompt, status, role, target) {
  const input = document.querySelector('#agent-input')
  if (document.querySelector('#agent-send').disabled || document.querySelector('#agent').inert) {
    status.textContent = '请先在运行中心创建或恢复运行，等待已有任务结束。'
    return
  }
  if (input.value && !(await confirmAction('替换 Agent 页已有的任务输入？'))) return
  input.value = prompt
  input.dataset.target = target
  document.querySelector('#agent-role').value = role
  document.querySelector('#agent-role').dispatchEvent(new Event('change'))
  location.hash = 'agent'
}

/**
 * 取得本次运行的已完成文本。调用方只允许将返回值填入未发布编辑区。
 * @param {HTMLElement} status 来源页面的反馈区域。
 * @param {string} target 当前目标文件名。
 * @param {HTMLTextAreaElement} editor 当前未发布输入，确认后仍需一致。
 * @returns {Promise<string|null>} 确认采用时返回原始回复。
 */
async function agentCandidate(status, target, editor) {
  const output = document.querySelector('#agent-draft')
  if (output.dataset.target && output.dataset.target !== target) {
    status.textContent = '候选属于 ' + output.dataset.target + '，请返回对应文件。'
    return null
  }
  if (!output.textContent || document.querySelector('#agent-send').disabled) {
    status.textContent = '请先完成一个 Agent 文本任务。'
    return null
  }
  const before = editor.value
  const value = output.textContent.replace(/\r\n?/g, '\n')
  editor.disabled = true
  try {
    const accepted = await reviewChange(target, before, value, status, false)
    return accepted && editor.value === before && output.textContent.replace(/\r\n?/g, '\n') === value ? value : null
  } finally {
    editor.disabled = false
  }
}
