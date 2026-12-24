/**
 * 当前窗口的只读运行画布。节点路径与 Rust 调度标识一致，状态仅来自本轮通道。
 * @returns {object} 重置、接收消息和结束本轮观察的入口。
 */
function initializeRunCanvas() {
  const panel = document.querySelector('#pipe-canvas')
  const graphs = document.querySelector('#canvas-graphs')
  const detail = document.querySelector('#canvas-detail')
  const phase = document.querySelector('#canvas-phase')
  const records = new Map()
  const labels = {Pending:'等待',Running:'执行中',Succeeded:'已完成',Reused:'已复用',Failed:'失败',Cancelled:'已取消',Blocked:'未启动',Skipped:'跳过'}
  const inputs = {Source:'入口源码非空',Docs:'开发说明与 README 齐全',Cases:'冻结用例可解析',Trace:'编码任务均有源码标注',Cargo:'使用 Cargo 工程',Block:'命中后停止',Execute:'源码、清单与适用的冻结用例'}
  const materials = {Task:'仅任务',Requirements:'附加正式需求',Design:'附加冻结设计',Upstream:'附加直接上游回复'}
  let active
  let timer

  /** 运行中显示本机近似值，结束以 Rust 反馈为准。 */
  function caption(row) {
    const elapsed = row.ms != null ? row.ms + ' ms' : row.state === 'Running' ? ((performance.now()-row.start)/1000).toFixed(1)+' s' : ''
    return [labels[row.state] ?? row.state, elapsed].filter(Boolean).join(' · ')
  }

  /** 只刷新文字和状态色，保留用户的滚动、键盘焦点和图布局。 */
  function paint(row) {
    row.button.dataset.state = row.state
    row.button.querySelector('small').textContent = caption(row)
    if (active !== row) return
    const message = [row.id+' · '+caption(row),row.input,row.summary,row.output].filter(Boolean).join('\n')
    if (detail.textContent !== message) detail.textContent = message
  }

  /** 允许执行中检查其他节点，选中不会触发重跑。 */
  function select(row) {
    active?.button.setAttribute('aria-pressed','false')
    active = row
    row.button.setAttribute('aria-pressed','true')
    paint(row)
  }

  /** 将运行时标识分配给每个子图实例，未命中路径没有可派发任务。 */
  function build(graph, library, route, prefix) {
    const map = document.createElement('div')
    map.className = 'flow-map'
    if (prefix) {
      const title = document.createElement('small')
      title.textContent = prefix.slice(0,-1)
      graphs.append(title)
    }
    graphs.append(map)
    const steps = convertGraph(graph,nodeKey).steps
    drawGraph(map,steps,null)
    for (const [i,button] of map.querySelectorAll('button').entries()) {
      const step = steps[i]
      const key = step.kind
      const kind = graph.steps[i].kind
      const id = prefix+(typeof kind === 'string' ? key : key.replace(/(\d+)$/, '($1)'))
      const value = route.outcomes.find(item => nodeKey(item[0]) === key)?.[1]
      const depends = step.needs.length ? step.needs.map(dep => stepNames[dep]).join('、')+' · '+conditions[step.when] : '起点'
      const task = step.agent
      const content = task ? [task.provider,task.role,materials[task.material],task.task].join(' · ') :
        step.action ? actionName(step.action) : step.subflow ? '子流程 v'+step.subflow : prefix && key === 'Execute' ? '返回父图' : inputs[key]
      const scheduled = task || step.action || (!prefix && key === 'Execute')
      const state = value == null ? 'Skipped' : scheduled ? 'Pending' : key === 'Block' ? '命中阻断' :
        step.subflow || key === 'Execute' ? value ? '条件命中' : '条件阻断' : value ? '检查通过' : '检查失败'
      const row = {id,button,state,input:depends+'\n输入 · '+content,output:''}
      records.set(id,row)
      /** 卡片仅持有当前图的本地展示对象。 */
      button.onclick = function inspectNode() { select(row) }
      paint(row)
      if (!active || state === '检查失败') select(row)
    }
    for (const [slot,version,child] of route.children ?? []) {
      build(library[version],library,child,prefix+'子流程'+slot+'@v'+version+'/')
    }
  }

  /** 只为当前任务刷新计时，批次汇合前收到耗时就停止递增。 */
  function tick() {
    for (const row of records.values()) if (row.state === 'Running') paint(row)
  }

  /** 清理上次窗口内存，依据本次运行冻结内容重建画布。 */
  function reset(data, running = false) {
    clearInterval(timer)
    records.clear()
    active = null
    graphs.replaceChildren()
    detail.textContent = phase.textContent = ''
    panel.hidden = !data?.graph
    if (panel.hidden) return
    build(data.graph,data.library,data.route,'')
    phase.textContent = 'v'+data.template+' · '+(running ? '本次执行' : '条件预演')
    if (running) timer = setInterval(tick,250)
  }

  /** 仅处理已知路径，主命令输出和角色输出均以纯文本呈现。 */
  function update(message) {
    const [id,value,summary] = message.State ?? message.Detail ?? message.Diagnostic ?? message.Agent ?? ['Execute',message.Command+'\n']
    const row = records.get(id)
    if (!row) return
    if (message.State) {
      row.state = value
      if (value === 'Running') row.start = performance.now()
      if (value === 'Failed') select(row)
    } else if (message.Detail) {
      if (value != null) row.ms = value
      if (summary) row.summary = summary
    } else row.output = (row.output + value).slice(-64000)
    paint(row)
  }

  /** 结算后清除等待标记，失联的在途任务不能推测为成功。 */
  function finish() {
    clearInterval(timer)
    for (const row of records.values()) {
      if (row.state === 'Pending') row.state = 'Blocked'
      if (row.state === 'Running') row.state = '未收齐结果'
      paint(row)
    }
    phase.textContent = phase.textContent.replace('本次执行','本次尝试已结束')
  }
  return {reset,update,finish}
}
