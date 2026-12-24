/**
 * 运行中心的历史播放器。运行区间由倒序时间线冻结，播放位置不参与任何控制请求。
 * @param {Function} bridge 复用工作流的只读分页查询。
 * @param {Function} describe 将历史 Flow 解释为运行摘要。
 * @returns {object} 重置选择和为运行或单个事件创建回放入口。
 */
function initializeReplay(bridge, describe) {
  /** 按稳定后缀定位回放区的控件。 */
  function field(name) { return document.getElementById('replay-' + name) }
  const panel = document.getElementById('replay')
  const position = field('position')
  const play = field('play')
  const prev = field('prev')
  const next = field('next')
  let project
  let view
  let timer

  /** 清除自动前进，包括即将跨页的定时任务。 */
  function pause() {
    clearTimeout(timer)
    play.textContent = '播放'
    if (view) view.playing = false
  }

  /** 关闭后失效所有在途请求，避免切项目后还能从隐藏元素读到旧帧。 */
  function close() {
    pause()
    view = null
    panel.hidden = true
    for (const key of ['title','status','detail','map']) field(key).replaceChildren()
    field('graph').open = false
  }

  /** 同一项目刷新也更换身份，旧时间线上的按钮不能重新激活旧范围。 */
  function reset(selection) {
    close()
    project = {selection}
  }

  /** 只用该帧的记录构造证据，未生成的证明与失败的命令分别显示。 */
  function display({at, detail, flow, seq, audit}) {
    const codes = Object.entries(flow.proof?.commands ?? {}).map(([name, code]) => name + ' = ' + code)
    field('status').textContent = '#' + seq + ' · ' + new Date(at).toLocaleString('zh-CN') + ' · ' + describe(flow)
    field('detail').textContent = [
      detail, '需求确认 · ' + (flow.confirmed || '未确认'), '设计冻结 · ' + (flow.frozen || '未冻结'),
      '知识版本 ' + (flow.knowledge ?? 0) + ' · 修复事件 ' + (flow.repairs?.length ?? 0),
      '命令退出码 · ' + (codes.join(' / ') || '无证明'), flow.pending && '当时正在执行 · ' + flow.pending,
      describeAudit(audit)
    ].filter(Boolean).join('\n')
    // 运行期间图不可变，保留图内滚动位置。
    field('graph').hidden = !flow.recipe?.steps?.length
    if (!field('graph').hidden && !field('map').firstChild) {
      drawGraph(field('map'), convertGraph(flow.recipe, nodeKey).steps, null)
      for (const node of field('map').querySelectorAll('button')) node.disabled = true
    }
  }

  /** 计时从界面完成呈现开始，慢查询期间不叠加读取。 */
  function advance() {
    if (view?.playing) seek(view.seq + 1)
  }

  /**
   * 定位到固定区间内的事件。窗口内同步切帧，跨页只取目标所在的 30 条。
   * @param {number} seq 目标项目事件序号。
   * @returns {Promise<void>} 失败时清空当前帧并保留原位置供重试。
   */
  async function seek(seq) {
    const target = view
    if (!target || target.busy || seq < target.run || seq > target.end) return
    target.busy = true
    position.disabled = play.disabled = prev.disabled = next.disabled = true
    position.value = seq
    field('title').textContent = '只读回放 · 运行 #' + target.run + ' · ' + (seq-target.run+1) + ' / ' + (target.end-target.run+1)
    try {
      if (!target.page.has(seq)) {
        field('status').textContent = '正在读取历史…'
        field('detail').replaceChildren()
        const first = seq - (seq-target.run) % 30
        const before = Math.min(first+30,target.end+1)
        const {events} = await bridge('workflow', {selection:project.selection, request:null, before})
        if (target !== view) return
        const page = new Map()
        for (let i=0; i<before-first; i++) {
          const entry = events[i]
          if (entry?.seq !== before-1-i || entry.flow.run !== target.run) throw Error('历史不连续')
          page.set(entry.seq, entry)
        }
        target.page = page
      }
      display(target.page.get(seq))
      target.seq = seq
      target.failed = false
      if (seq === target.end) pause()
      else if (target.playing) timer = setTimeout(advance, Number(field('speed').value))
    } catch {
      if (target !== view) return
      pause()
      target.failed = true
      target.seq = seq
      field('status').textContent = '历史缺失或暂不可读，请重试或刷新运行。'
      field('detail').replaceChildren()
      play.textContent = '重试'
    } finally {
      if (target === view) {
        target.busy = position.disabled = false
        prev.disabled = seq === target.run
        next.disabled = seq === target.end
        play.disabled = !target.failed && next.disabled
      }
    }
  }

  /** 手动定位先终止自动播放，避免旧计时器改变用户刚选定的位置。 */
  function move(event) {
    pause()
    seek(event.target === position ? position.valueAsNumber : view.seq + (event.target === prev ? -1 : 1))
  }
  /** 在失败帧仅重试读取，恢复播放需要再次点击。 */
  function toggle() {
    if (view.failed) return seek(view.seq)
    if (view.playing) return pause()
    view.playing = true
    play.textContent = '暂停回放'
    advance()
  }
  /** 隐藏页面后停止播放，并保留失败帧的重试提示。 */
  function suspend() {
    if (view?.playing) pause()
  }
  /** 为时间线创建入口，捕获当时的选择身份和该运行的最新事件上界。 */
  function button({run, end}, seq, label) {
    const owner = project
    const control = document.createElement('button')
    control.textContent = label
    /** 从选定帧打开回放，焦点移到播放器便于键盘操作。 */
    function open() {
      if (project !== owner) return
      close()
      view = {run, end, page:new Map()}
      panel.hidden = false
      position.min = run
      position.max = end
      panel.focus()
      seek(seq)
    }
    control.addEventListener('click', open)
    return control
  }
  field('close').addEventListener('click', close)
  play.addEventListener('click', toggle)
  position.addEventListener('change', move)
  prev.addEventListener('click', move)
  next.addEventListener('click', move)
  window.addEventListener('hashchange', suspend)
  document.addEventListener('visibilitychange', suspend)
  return {button, reset}
}
