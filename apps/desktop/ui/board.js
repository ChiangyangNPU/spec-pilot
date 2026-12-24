/** 仅在模板编辑器安装指针和历史处理器。布局独立于运行计划和 IPC。 */

/**
 * 判定把 source 加入 target 的前置列表是否形成环，包括直接自连。
 * @param {Array} steps 已转换为字符串编号的草稿。
 * @returns {boolean} 能沿前置关系从起点走回目标时拒绝新增边。
 */
function circularEdge(steps,source,target) {
  const stack = [source]
  const seen = new Set()
  while (stack.length) {
    const kind = stack.pop()
    if (kind === target) return true
    if (seen.has(kind)) continue
    seen.add(kind)
    stack.push(...steps.find(step => step.kind === kind).needs)
  }
  return false
}

/**
 * 将编辑手势绑定到一个可更换的项目会话。历史只含可复制值，不捕获原生权限。
 * @param {Function} field 解析固定控件。
 * @param {Function} current 读取当前会话，以对象身份隔离切换。
 * @param {Function} draw 从模型重新渲染画布及表单。
 * @returns {object} 重置、记录和绘图接口。
 */
function initializeBoard(field,current,draw) {
  const map = field('map')
  const past = []
  const future = []
  const status = field('status')
  let zoom = 100
  let group
  let source
  let drag
  let points

  /** 读取当前可编辑会话。请求期间屏蔽键盘、按钮与迟到的指针事件。 */
  function editable() {
    const view = current()
    return view?.graph && !view.busy ? view : null
  }

  /** 更新工具可用性和提示，出口不提供出边。 */
  function toolbar() {
    field('tools').hidden = !current()?.graph
    field('undo').disabled = !past.length
    field('redo').disabled = !future.length
    field('smaller').disabled = zoom <= 50
    field('larger').disabled = zoom >= 200
    field('zoom').textContent = zoom+'%'
    field('link').disabled = ['Execute','Block'].includes(current()?.focus)
    field('link').setAttribute('aria-pressed',String(!!source))
    field('link').textContent = source ? '取消连线' : '连接或断开'
    field('hint').textContent = source ? '从'+stepNames[source]+'选择目标，已有连线将断开。Esc 取消。' : '拖动节点调整本次布局。连线会修改模板依赖。'
  }

  /** 以原始坐标绘制，外层占位随比例变化，使滚动区域与可见图一致。 */
  function refresh() {
    const view = current()
    points = drawGraph(map,view.graph.steps,view.focus,view.positions,zoom/100)
    toolbar()
    return points
  }

  /** 清除跨版本历史。保存仍可保留当前视口，重新选择时同时清空布局。 */
  function reset(keepLayout = false) {
    past.length = future.length = 0
    source = drag = group = null
    if (!keepLayout) {
      zoom = 100
      map.scrollTop = map.scrollLeft = 0
      if (current()) current().positions = {}
    }
    toolbar()
  }

  /** 深复制正在编辑的图，忙碌状态和选择编号不进入撤销记录。 */
  function snapshot() {
    const {graph,focus,positions,dirty} = current()
    return structuredClone({graph,focus,positions,dirty})
  }

  /** 每项修改前调用。相同文本框的一次连续输入只占一格。 */
  function record(key) {
    source = null
    if (key && key === group) return
    group = key
    past.push(snapshot())
    if (past.length > 80) past.shift()
    future.length = 0
    toolbar()
  }

  /** 在同一会话两栈间移动快照，恢复原脏标记与表单焦点节点。 */
  function restore(redo) {
    const view = editable()
    const from = redo ? future : past
    if (!view || !from.length || drag) return
    source = group = null
    const destination = redo ? past : future
    destination.push(snapshot())
    Object.assign(view,from.pop())
    draw()
    status.textContent = (redo ? '已重做' : '已撤销') + (view.dirty ? ' · 尚未保存' : ' · 与已加载版本一致')
  }

  /** 首次单击选择节点。连线时第二次点击切换依赖，非法请求不污染撤销记录。 */
  function choose(event) {
    const view = editable()
    const target = event.target.closest('[data-kind]')?.dataset.kind
    if (!view || !target) return
    group = null
    if (source) {
      const start = source
      source = null
      const step = view.graph.steps.find(item => item.kind === target)
      const index = step.needs.indexOf(start)
      if (index < 0 && circularEdge(view.graph.steps,start,target)) {
        status.textContent = '无法连接，会形成循环依赖。'
        toolbar()
        return
      }
      record()
      if (index < 0) step.needs.push(start)
      else step.needs.splice(index,1)
      view.dirty = true
      status.textContent = (index < 0 ? '已连接' : '已断开')+' · 尚未保存'
    }
    view.focus = target
    draw()
    map.querySelector('[aria-pressed=true]')?.focus({preventScroll:true})
  }

  /** 记录起始位置，超过阈值后才捕获指针，保留普通点击语义。 */
  function start(event) {
    const view = editable()
    const kind = event.target.closest('[data-kind]')?.dataset.kind
    if (!view || !kind || source || event.button !== 0 || !event.isPrimary) return
    event.target.closest('[data-kind]').setPointerCapture(event.pointerId)
    drag = {view,kind,id:event.pointerId,x:event.clientX,y:event.clientY,left:map.scrollLeft,top:map.scrollTop,origin:points.get(kind)}
  }

  /** 对缩放与滚动做逆变换。只更新临时图和边，未松手时不改草稿。 */
  function move(event) {
    if (!drag || drag.id !== event.pointerId || editable() !== drag.view) return
    const dx = event.clientX-drag.x+map.scrollLeft-drag.left
    const dy = event.clientY-drag.y+map.scrollTop-drag.top
    if (!drag.next && Math.hypot(dx,dy)<4) return
    if (!drag.next) map.setPointerCapture(event.pointerId)
    const {view,kind,origin} = drag
    const x = Math.max(8,Math.round(origin.x+dx*100/zoom))
    const y = Math.max(8,Math.round(origin.y+dy*100/zoom))
    drag.next = {x,y}
    drawGraph(map,view.graph.steps,kind,{...view.positions,[kind]:drag.next},zoom/100)
  }

  /** 完成一次拖动或取消预览。未移动时交由 click 处理选择。 */
  function finish(event) {
    if (drag?.id !== event.pointerId || event.type === 'lostpointercapture' && event.target !== map) return
    const {view,next,kind} = drag
    drag = null
    if (!next || current() !== view) return
    if (event.type === 'pointerup' && editable()) {
      record()
      view.positions[kind] = next
      view.focus = kind
    }
    draw()
  }

  /** 统一处理图工具栏，不在画布外安装全局撤销键。 */
  function command(event) {
    const view = editable()
    if (!view || drag) return
    switch (event.currentTarget.id) {
      case 'recipe-link': source = source ? null : view.focus; toolbar(); return
      case 'recipe-undo': restore(false); return
      case 'recipe-redo': restore(true); return
      case 'recipe-layout': record(); view.positions = {}; break
      case 'recipe-smaller': zoom -= 10; break
      case 'recipe-larger': zoom += 10; break
      case 'recipe-zoom': zoom = 100; break
    }
    refresh()
  }

  /** 输入法和文本编辑保留系统撤销，其他区域支持跨平台快捷键。 */
  function shortcut(event) {
    if (event.isComposing || !editable()) return
    if (event.key === 'Escape' && source) {
      source = null
      toolbar()
    } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase()==='z' && !event.target.matches('input,textarea')) {
      event.preventDefault()
      restore(event.shiftKey)
    }
  }

  /** 离开文本框后结束输入合并，下一次修改可独立撤销。 */
  function separate() { group = null }
  for (const key of ['link','undo','redo','layout','smaller','larger','zoom']) field(key).addEventListener('click',command)
  field().addEventListener('keydown',shortcut)
  field().addEventListener('focusout',separate)
  map.addEventListener('click',choose)
  map.addEventListener('pointerdown',start)
  map.addEventListener('pointermove',move)
  for (const type of ['pointerup','pointercancel','lostpointercapture']) map.addEventListener(type,finish)
  return {reset,record,refresh}
}
