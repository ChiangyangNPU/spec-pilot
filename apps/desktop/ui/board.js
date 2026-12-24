/** 仅在模板编辑器安装指针和历史处理器。布局经独立接口持久化。 */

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
 * @param {Function} bridge 项目布局存储接口。
 * @returns {object} 重置、记录和绘图接口。
 */
function initializeBoard(field,current,draw,bridge) {
  const map = field('map')
  const past = []
  const future = []
  const status = field('status')
  const layout = initializeLayout(field,current,bridge)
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
    const zoom = current()?.zoom ?? 100
    field('smaller').disabled = zoom <= 50
    field('larger').disabled = zoom >= 200
    field('zoom').textContent = zoom+'%'
    field('link').disabled = !canLink(current()?.focus)
    field('link').setAttribute('aria-pressed',String(!!source))
    field('link').textContent = source ? '取消连线' : '连接或断开'
    field('hint').textContent = source ? '从'+stepTitle(source)+'选择目标，已有连线将断开。Esc 取消。' : '拖动组内节点可整体移动。连线会修改模板依赖。'
  }

  /** 以原始坐标绘制，外层占位随比例变化，使滚动区域与可见图一致。 */
  function refresh() {
    const view = current()
    points = drawGraph(map,view.graph.steps,view.focus,view.positions,view.zoom/100,view.groups)
    layout.restoreViewport()
    renderGroups(view)
    toolbar()
    return points
  }

  /** 分组成员只在当前图中选择，已编组节点需要先解组才能加入其他组。 */
  function renderGroups(view) {
    const members = field('members')
    const selected = new Set(Array.from(members.querySelectorAll(':checked'),box => box.value))
    members.replaceChildren()
    for (const step of view.graph.steps) {
      const {kind} = step
      const owner = view.groups.find(g => g.members.includes(kind))
      const label = document.createElement('label')
      const box = document.createElement('input')
      box.type = 'checkbox'
      box.value = kind
      box.disabled = !!owner
      box.checked = !owner && selected.has(kind)
      label.append(box,instanceTitle(step)+(owner ? ' · '+owner.name : ''))
      members.append(label)
    }
    field('ungroup').disabled = !view.groups.some(g => g.members.includes(view.focus))
  }

  /** 检查组名冲突和人数后记录一次历史。无效选择保留以便更正。 */
  function createGroup(view) {
    const name = field('cluster').value.trim()
    const members = Array.from(field('members').querySelectorAll(':checked'),box => box.value)
    if (!name || /[\u0000-\u001f\u007f-\u009f]/.test(name) || members.length < 2 || view.groups.some(g => g.name === name)) {
      status.textContent = '请选至少两个未分组节点并输入唯一的单行组名。'
      return false
    }
    record()
    view.groups.push({name,members})
    view.focus = members[0]
    field('cluster').value = ''
    return true
  }

  /** 切换项目或模板时重建布局队列和历史，清空临时选择。 */
  function reset(saved) {
    past.length = future.length = 0
    source = drag = group = null
    field('groups').open = false
    field('members').replaceChildren()
    field('cluster').value = ''
    layout.reset(saved)
    toolbar()
  }

  /** 深复制正在编辑的图，忙碌状态和选择编号不进入撤销记录。 */
  function snapshot() {
    const {graph,focus,positions,groups,dirty} = current()
    return structuredClone({graph,focus,positions,groups,dirty})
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
    layout.schedule()
    status.textContent = (redo ? '已重做' : '已撤销') + (view.dirty ? ' · 尚未保存' : ' · 与已加载版本一致')
  }

  /**
   * 诊断定位只改变焦点。直接消费连线模式，避免模拟单击时意外增删边。
   * @param {string} key 当前根图中的节点键。
   */
  function locate(key) {
    const view = editable()
    if (!view || drag || !view.graph.steps.some(step => step.kind === key)) return
    source = group = null
    view.focus = key
    draw()
    const button = map.querySelector('[aria-pressed=true]')
    button?.focus({preventScroll:true})
    button?.scrollIntoView({block:'center',inline:'center'})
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
      if (mappedKeys(step).includes(start)) {
        status.textContent = '这条连线用于输入映射，请在节点配置中调整。'
        toolbar()
        return
      }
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
    const members = view.groups.find(g => g.members.includes(kind))?.members ?? [kind]
    const origins = members.map(key => [key,points.get(key)])
    drag = {view,kind,id:event.pointerId,x:event.clientX,y:event.clientY,left:map.scrollLeft,top:map.scrollTop,origins}
  }

  /** 对缩放与滚动做逆变换。只更新临时图和边，未松手时不改草稿。 */
  function move(event) {
    if (!drag || drag.id !== event.pointerId || editable() !== drag.view) return
    const dx = event.clientX-drag.x+map.scrollLeft-drag.left
    const dy = event.clientY-drag.y+map.scrollTop-drag.top
    if (!drag.next && Math.hypot(dx,dy)<4) return
    if (!drag.next) map.setPointerCapture(event.pointerId)
    const {view,kind,origins} = drag
    /** 同轴统一裁剪位移，靠近边界时保留组内相对距离。 */
    function delta(axis,amount) {
      const values = origins.map(([,p]) => p[axis])
      return Math.max(8-Math.min(...values),Math.min(16000-Math.max(...values),Math.round(amount*100/view.zoom)))
    }
    const x = delta('x',dx)
    const y = delta('y',dy)
    drag.next = {}
    for (const [key,p] of origins) drag.next[key] = {x:p.x+x,y:p.y+y}
    drawGraph(map,view.graph.steps,kind,{...view.positions,...drag.next},view.zoom/100,view.groups)
  }

  /** 完成一次拖动或取消预览。未移动时交由 click 处理选择。 */
  function finish(event) {
    if (drag?.id !== event.pointerId || event.type === 'lostpointercapture' && event.target !== map) return
    const {view,next,kind} = drag
    drag = null
    if (!next || current() !== view) return
    if (event.type === 'pointerup' && editable()) {
      record()
      Object.assign(view.positions,next)
      view.focus = kind
    }
    draw()
    layout.schedule()
  }

  /** 统一处理图工具栏，不在画布外安装全局撤销键。 */
  function command(event) {
    const view = editable()
    if (!view || drag) return
    switch (event.currentTarget.id) {
      case 'recipe-link': source = source ? null : view.focus; toolbar(); return
      case 'recipe-undo': restore(false); return
      case 'recipe-redo': restore(true); return
      case 'recipe-group': if (!createGroup(view)) return; break
      case 'recipe-ungroup': record(); view.groups = view.groups.filter(g => !g.members.includes(view.focus)); break
      case 'recipe-layout': record(); view.positions = {}; break
      case 'recipe-smaller': view.zoom -= 10; break
      case 'recipe-larger': view.zoom += 10; break
      case 'recipe-zoom': view.zoom = 100; break
    }
    draw()
    layout.schedule()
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
  for (const key of ['link','undo','redo','group','ungroup','layout','smaller','larger','zoom']) field(key).addEventListener('click',command)
  field().addEventListener('keydown',shortcut)
  field().addEventListener('focusout',separate)
  map.addEventListener('click',choose)
  map.addEventListener('pointerdown',start)
  map.addEventListener('pointermove',move)
  for (const type of ['pointerup','pointercancel','lostpointercapture']) map.addEventListener(type,finish)
  /** 指针预览时的临时滚动不写入已保存版本。 */
  function scrolled() { if (!drag) layout.schedule() }
  map.addEventListener('scroll',scrolled)
  return {reset,record,refresh,locate,capture:layout.capture,flush:layout.flush}
}
