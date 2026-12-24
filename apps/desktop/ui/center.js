/**
 * 用一份不可变的查询结果驱动首页与运行中心。选择切换后只接受新会话的回包。
 * @param {Function} bridge 桌面 IPC，不从页面接收状态结论。
 * @param {Function} openTrace 按验收事件打开历史矩阵。
 * @returns {Function} 接收原生选择号或空值的切换函数。
 */
function initializeCenter(bridge, openTrace) {
  const panel = document.querySelector('#center-panel')
  const hint = document.querySelector('#center-status')
  const home = document.querySelector('#home-flow')
  const resume = document.querySelector('#home-continue')
  const homeNext = document.querySelector('#home-next')
  const start = document.querySelector('#new-flow')
  const toggle = document.querySelector('#toggle-flow')
  const stop = document.querySelector('#stop-flow')
  const more = document.querySelector('#flow-more')
  const events = document.querySelector('#flow-events')
  const strategies = {auto: 'Automatic', review: 'StageReview', step: 'SingleStep'}
  const policies = {Automatic: '自动流', StageReview: '逐阶段审批', SingleStep: '手动单步'}
  const stages = {Requirements: '需求', Design: '设计', Implementation: '编码', Test: '测试'}
  const labels = {Active: '待处理', Paused: '已暂停', Stopped: '已停止', Delivered: '已验收'}
  const dashboard = initializeDashboard(bridge)
  const selectAgent = initializeAgent(bridge, update)
  const replay = initializeReplay(bridge, describe)
  const logs = initializeNodeLogs(bridge)
  let session

  /** 按服务端状态生成可复用的运行摘要，缺失时引导首次创建。 */
  function describe(flow) {
    return flow ? '运行 #' + flow.run + ' · ' + stages[flow.stage] + ' · ' + labels[flow.status] + ' · ' + policies[flow.strategy] + ' · 流程 v' + (flow.recipe?.version ?? 0) : '尚未创建研发运行'
  }

  /** 根据快照选择下一页。只设置跳转目标，不替用户恢复运行、请求审批或执行命令。 */
  function suggest(flow) {
    const destinations = {
      Requirements:['editor','继续编辑需求'],
      Design:['pipeline','准备设计与用例'],
      Implementation:['pipeline','核对代码与任务'],
      Test:Object.keys(flow?.proof?.results ?? {}).length ? ['review','查看验收材料'] : ['pipeline','核对测试范围']
    }
    const [page,label] = flow?.status === 'Active' ? destinations[flow.stage] :
      flow?.status === 'Delivered' ? ['center','查看交付记录'] : ['center','前往运行中心']
    resume.textContent = label+' →'
    resume.dataset.page = page
    resume.dataset.panel = flow?.status === 'Delivered' ? 'flow-history' : ''
    resume.hidden = false
    homeNext.textContent = document.querySelector('#flow-next').textContent
  }

  /** 渲染当前状态并追加历史，加载更早事件不能替换当前可操作版本。 */
  function render(snapshot, append) {
    const flow = snapshot.current
    if (!append) {
      logs.reset(session.selection)
      replay.reset(session.selection)
      session.group = null
      session.snapshot = snapshot
      dashboard.ready(session.selection)
      selectAgent(session.selection, snapshot)
      events.replaceChildren()
      const active = ['Active', 'Paused'].includes(flow?.status)
      toggle.hidden = stop.hidden = !active
      toggle.textContent = flow?.status === 'Paused' ? '恢复' : '暂停'
      start.hidden = active
      home.textContent = document.querySelector('#flow-title').textContent = describe(flow)
      for (const [i, node] of document.querySelectorAll('#home .route li').entries()) {
        if (active && Object.keys(stages)[i] === flow.stage) node.setAttribute('aria-current', 'step')
        else node.removeAttribute('aria-current')
      }
      document.querySelector('#flow-next').textContent = !active ? '新建时使用设置中的默认策略。' :
        flow.status === 'Paused' ? '恢复后可继续处理。' : {
          Requirements: '编辑并发布需求，在阶段审批确认正式版本。',
          Design: '在研发流水线准备约束、设计、任务和用例，再到阶段审批冻结。',
          Implementation: '在研发流水线核对代码与任务，执行编译和测试。',
          Test: '核对执行范围和报告，完成测试后进入阶段审批验收。'
        }[flow.stage]
      suggest(flow)
      for (const node of document.querySelectorAll('#stage-line li')) {
        if (active && node.textContent === stages[flow.stage]) node.setAttribute('aria-current', 'step')
        else node.removeAttribute('aria-current')
      }
    }
    for (const entry of snapshot.events) {
      const run = entry.flow.run
      if (run !== session.group?.run) {
        session.group = {run, end: entry.seq}
        const group = document.createElement('div')
        group.className = 'tools run-group'
        group.append('运行 #' + run, replay.button(session.group, run, '从头回放'), logs.button(run))
        events.append(group)
      }
      const detail = document.createElement('details')
      const title = document.createElement('summary')
      const body = document.createElement('p')
      const [headline,...records] = entry.detail.split('\n')
      title.textContent = '#' + entry.seq + ' · 运行 ' + entry.flow.run + ' · ' + headline
      body.textContent = describe(entry.flow) + ' · ' + new Date(entry.at).toLocaleString('zh-CN')
      body.append('\n' + describeAudit(entry.audit))
      detail.append(title, body, replay.button(session.group, entry.seq, "从此事件回放"))
      if (records.length) body.append('\n'+records.join('\n'))
      if (entry.flow.status === 'Delivered') {
        const read = document.createElement('button')
        const archive = document.createElement('pre')
        read.type = 'button'
        read.textContent = '查看验收副本'
        archive.hidden = true
        const selected = session
        /** 只加载用户选择的历史交付，不把当前工作树作为历史后备。 */
        async function loadDelivery() {
          read.disabled = true
          try {
            const text = await bridge('delivery', {selection: selected.selection, event: entry.seq})
            if (selected !== session) return
            archive.hidden = false
            archive.textContent = text
            read.hidden = true
          } catch {
            read.disabled = false
            read.textContent = '无法核对交付副本，重试'
          }
        }
        read.addEventListener('click', loadDelivery)
        const matrix = document.createElement('button')
        matrix.type = 'button'
        matrix.textContent = '查看交付矩阵'
        /** 限定当前项目的验收事件，过期历史按钮不能跳到其他项目。 */
        function inspectMatrix() {
          if (session === selected) openTrace(entry.seq)
        }
        matrix.addEventListener('click', inspectMatrix)
        detail.append(read, matrix, archive)
      }
      events.append(detail)
    }
    session.before = snapshot.events.at(-1)?.seq
    more.hidden = !(session.before > 1)
    hint.textContent = ''
  }

  /**
   * 串行查询和控制。失败后保留可读历史，刷新成功前禁用旧按钮。
   * @param {Event} [event] 为空时自动加载首屏。
   */
  async function update(event) {
    const view = session
    if (!view || view.busy) return
    const target = event?.currentTarget
    if (target === stop && !await confirmAction('停止后不能恢复本次运行。保留事件历史并停止？')) return
    const control = target === start ? {create: strategies[state.strategy]} : target === toggle ?
      (view.snapshot.current.status === 'Paused' ? 'resume' : 'pause') : target === stop ? 'stop' : null
    const request = control ? {expected: view.snapshot.version, command: crypto.randomUUID(), control} : null
    const append = target === more
    view.busy = true
    panel.inert = true
    hint.textContent = '正在核对运行…'
    try {
      const snapshot = await bridge('workflow', {selection: view.selection, request, before: append ? view.before : null})
      if (view === session) render(snapshot, append)
    } catch (error) {
      if (session !== view) return
      start.hidden = toggle.hidden = stop.hidden = more.hidden = true
      resume.hidden = true
      homeNext.textContent = ''
      home.textContent = hint.textContent = typeof error === 'string' ? error : '运行记录暂不可用，请刷新。'
    } finally {
      view.busy = false
      if (view === session) panel.inert = false
    }
  }
  for (const button of panel.querySelectorAll(':scope > .tools button, #flow-more')) button.addEventListener('click', update)

  /** 重置页面与分页游标。选择号 0 也合法，不能用真假值判断。 */
  return function select(selection) {
    logs.reset(selection)
    replay.reset(selection)
    selectAgent(selection, null)
    session = selection == null ? null : {selection}
    dashboard.reset(selection)
    panel.hidden = !session
    document.querySelector('#center-empty').hidden = !!session
    for (const node of document.querySelectorAll('#home [aria-current]')) node.removeAttribute('aria-current')
    resume.hidden = true
    homeNext.textContent = ''
    home.textContent = session ? '正在读取运行…' : ''
    document.querySelector('#flow-title').textContent = document.querySelector('#flow-next').textContent = ''
    events.replaceChildren()
    for (const node of document.querySelectorAll('#stage-line li')) node.removeAttribute('aria-current')
    start.hidden = toggle.hidden = stop.hidden = more.hidden = true
    if (session) update()
  }
}
