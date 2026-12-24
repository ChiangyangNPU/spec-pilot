/** 负责编辑器的自动排布和按版本合并保存。执行图与回放不读取本机布局。 */

/**
 * 在依赖列中为各组分配独立的行区间，手动摆放的卡片优先占位。
 * @param {Array} steps 节点及字符串依赖。
 * @param {object} positions 固定位置，按节点身份索引。
 * @param {Array} groups 名称和成员，最后一组保留给未分组节点。
 * @returns {Map} 未缩放的坐标，临时环中的节点仍可编辑。
 */
function arrangeGraph(steps,positions,groups) {
  const columns = new Map()
  const points = new Map(Object.entries(positions))
  for (let i=0; i<steps.length; i++) {
    for (const s of steps) {
      if (!columns.has(s.kind) && s.needs.every(dep => columns.has(dep))) {
        columns.set(s.kind,Math.max(-1,...s.needs.map(dep => columns.get(dep)))+1)
      }
    }
  }
  let top = 8
  const pending = new Set(steps.map(s => s.kind))
  for (const cluster of [...groups,null]) {
    const lanes = new Map()
    for (const key of pending) {
      if (cluster && !cluster.members.includes(key)) continue
      pending.delete(key)
      const column = columns.get(key) ?? 0
      if (!lanes.has(column)) lanes.set(column,[])
      lanes.get(column).push(key)
    }
    if (!lanes.size) continue
    const height = Math.max(...Array.from(lanes.values(),lane => lane.length))
    let bottom = top+height*78
    for (const [col,lane] of lanes) {
      const x = 8+col*284
      let y = top+(height-lane.length)*39
      for (const key of lane) {
        if (points.has(key)) continue
        while ([...points.values()].some(p => Math.abs(p.x-x)<152 && Math.abs(p.y-y)<68)) y += 78
        points.set(key,{x,y})
        y += 78
        bottom = Math.max(bottom,y)
      }
    }
    top = bottom+18
  }
  return points
}

/**
 * 绑定单个画布，连续拖动和滚动只保留最后一份待写快照。
 * @param {Function} field 解析固定控件。
 * @param {Function} current 当前项目会话。
 * @param {Function} bridge 原生布局写入命令。
 * @returns {object} 初始化、捕获、调度和等待持久化的操作。
 */
function initializeLayout(field,current,bridge) {
  const map = field('map')
  const note = field('persist')
  let state
  let timer

  /** 读取已渲染视口，回弹滚动和小数像素限制为合法整数。 */
  function capture() {
    const view = current()
    const positions = Object.entries(view.positions).map(([key,p]) => [nodeKind(key),p])
    const groups = view.groups.map(g => ({name:g.name,members:g.members.map(nodeKind)}))
    return {positions,groups,zoom:view.zoom,left:Math.max(0,Math.round(map.scrollLeft)),top:Math.max(0,Math.round(map.scrollTop))}
  }

  /** 绑定新修订并还原视口。空回执表示原记录异常，仅允许另存。 */
  function reset(saved = {revision:0}) {
    clearTimeout(timer)
    const view = current()
    const layout = saved?.layout
    state = {revision:saved?.revision,view,version:view?.graph?.version}
    if (view) {
      view.groups = (layout?.groups ?? []).map(g => ({name:g.name,members:g.members.map(nodeKey)}))
      view.positions = Object.fromEntries((layout?.positions ?? []).map(([key,p]) => [nodeKey(key),p]))
      view.zoom = layout?.zoom ?? 100
    }
    note.textContent = saved ? (layout ? '布局已保存' : '') : '布局损坏，已使用自动视图。请恢复备份或另存模板。'
    field('retry').hidden = true
    state.viewport = layout ?? {left:0,top:0}
  }

  /** 渲染后才设置滚动位置，避免被旧版画布尺寸裁剪。 */
  function restoreViewport() {
    if (!state?.viewport) return
    map.scrollLeft = state.viewport.left
    map.scrollTop = state.viewport.top
    state.viewport = null
    state.last = JSON.stringify(capture())
  }

  /** 串行写入并按会话隔离迟到回执，失败保留最新快照供显式重试。 */
  async function drain(active) {
    while (active === state && active.pending) {
      const layout = active.pending
      active.pending = null
      try {
        active.revision = await bridge('save_layout',{selection:active.view.selection,version:active.version,expected:active.revision,layout})
      } catch (error) {
        if (active !== state) return true
        active.pending ??= layout
        note.textContent = typeof error === 'string' ? error : '布局保存失败，请重试。'
        field('retry').hidden = false
        return false
      }
      if (active === state && !active.view.dirty) {
        note.textContent = '布局已保存'
        field('retry').hidden = true
      }
    }
    return true
  }

  /** 等待队列清空。切项目或重载前由调用者处理未落盘的修改。 */
  async function flush() {
    clearTimeout(timer)
    const active = state
    if (!active) return true
    if (active.writing) return active.writing
    if (!active.pending) return true
    active.writing = drain(active)
    try { return await active.writing }
    finally { active.writing = null }
  }

  /** 保存操作时的副本，草稿布局只随新模板提交。关闭面板的滚动复位不参与写入。 */
  function schedule() {
    const view = current()
    if (!view?.graph || view.busy || !map.clientWidth || view !== state.view) return
    if (view.dirty) {
      note.textContent = '草稿布局随新版本保存'
      return
    }
    if (state.revision == null) return
    const layout = capture()
    const serialized = JSON.stringify(layout)
    if (serialized === state.last) {
      if (!state.pending && !state.writing && field('retry').hidden) note.textContent = state.revision ? '布局已保存' : ''
      return
    }
    state.last = serialized
    state.pending = layout
    note.textContent = '布局待保存'
    clearTimeout(timer)
    timer = setTimeout(flush,220)
  }

  field('retry').addEventListener('click',flush)
  return {reset,capture,restoreViewport,schedule,flush}
}
