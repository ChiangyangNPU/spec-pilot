/** 仅编辑声明式节点和依赖，图形布局与宿主的实际调度分开。 */
/** 只描述固定契约，是否停在某个出口由 Rust 根据冻结模板和证据决定。 */
const stageContracts = {
  Requirements:['需求','需求规格','人工确认'],
  Design:['设计','约束、设计、任务与用例','冻结设计'],
  Implementation:['编码','编译、单测与技术审查','按策略放行'],
  Test:['测试','行为断言与测试报告','人工验收']
}

/**
 * 卡片、画布与对比里的只读标签只取问题首行并截断；完整问题保留在编辑框和原生授权框中。
 * @param {string} text 模板中的审批或评审问题。
 * @returns {string} 不含换行的短标签。
 */
function brief(text) {
  const line = String(text).split('\n')[0]
  return line.length > 60 ? line.slice(0, 60) + '…' : line
}

/**
 * 按固定顺序显示根模板中的附加问题，供预演和模板对比共用。
 * @param {object} graph 工作区草稿或冻结模板。
 * @returns {string[]} 问题按纯文本转义，空配置不改变旧摘要。
 */
function describeReviews(graph) {
  const lines = []
  for (const [stage,[name]] of Object.entries(stageContracts)) {
    const review = graph.reviews?.find(item => item.stage === stage)
    if (review) lines.push(name + '附加评审 · ' + JSON.stringify(brief(review.question)))
  }
  return lines
}

/** 固定操作与审阅问题共用只读文案，预演中不解释为任意命令。 */
function actionName(action) {
  return action?.Approval != null ? brief(action.Approval) : ({Check:'代码检查',Build:'构建',Test:'单元测试'})[action]
}
/**
 * 在 IPC 边界同时转换节点和每一条依赖，保持原图不变。
 * @param {object} graph 模板或当前窗口草稿。
 * @param {Function} convert 节点身份转换。
 * @returns {object} 同版本流程。
 */
function convertGraph(graph, convert) {
  return {...graph, steps:graph.steps.map(step => ({...step,kind:convert(step.kind),needs:step.needs.map(convert)}))}
}
/** 空结果表示未触发。出口命中只代表额外条件，不表示测试已通过。 */
function routeDescription(route) {
  const results = route.outcomes.map(([kind, value]) => stepTitle(nodeKey(kind)) + ' ' +
    (value == null ? '跳过' : kind.Approval ? '待确认' : kind.Agent || kind.Command ? '待授权' : ['Execute','Block'].includes(kind) ? '命中' : value ? '通过' : '失败'))
  for (const [slot,version,child] of route.children ?? []) {
    results.push('子流程 '+slot+' · v'+version+'〔'+routeDescription(child)+'〕')
  }
  for (const [i,batch] of (route.batches ?? []).entries()) {
    results.push('第 '+(i+1)+' 批 · '+batch.nodes.join(' + '))
  }
  return (route.allowed ? '可继续核对' : '执行被阻断') + ' · ' + results.join(' / ')
}

/**
 * 创建模板编辑会话，跨项目丢弃迟到响应，版本冲突时保留输入。
 * @param {Function} bridge 仅接受图与选择编号的原生命令。
 * @returns {object} 项目切换与草稿保护方法。
 */
function initializeRecipe(bridge) {
  /** 取出当前编辑器固定控件。 */
  function field(id) { return document.querySelector('#recipe' + (id ? '-' + id : '')) }
  const panel = field()
  const status = field('status')
  const map = field('map')
  const when = field('when')
  const kind = field('kind')

  let view
  /** 提供当前项目会话身份，模板中心据此丢弃过期异步响应。 */
  function currentView() { return view }
  /** 只在明确复制或确认导入成功时替换编辑器，复制仍需用户手工保存。 */
  function applyTemplate(graph, dirty) {
    diagnostics.clear()
    custom.clearInstances()
    view.graph = convertGraph(graph,nodeKey)
    view.focus = 'Execute'
    view.dirty = dirty
    board.reset()
    catalog.reset(true)
    draw()
    status.textContent = dirty ? '已复制为草稿，请核对名称及内容后保存。' : '已导入模板 v'+graph.version+' · 下次新建运行时生效'
  }
  const library = initializeNodeLibrary(field,currentView)
  const board = initializeBoard(field,currentView,draw,bridge)
  const custom = initializeCustom(bridge,currentView,board,draw)
  const diagnostics = initializeDiagnostics(field,currentView,bridge,board.locate,custom.unapplied)
  const catalog = initializeCatalog(bridge,currentView,applyTemplate,board.flush,custom.unapplied)
  for (const [id, label] of Object.entries(conditions)) when.add(new Option(label,id))

  const question = field('review')
  const cards = field('stages')
  let selected = 'Design'

  /** 在同一组卡片间切换，只更新当前问题的编辑位置，不产生模板修改。 */
  function chooseStage(event) {
    if (!view?.graph || view.busy) return
    selected = event.currentTarget.dataset.stage
    renderStages()
  }

  for (const [stage,[name,material,exit]] of Object.entries(stageContracts)) {
    const card = document.createElement('button')
    card.type = 'button'
    card.dataset.stage = stage
    const title = document.createElement('b')
    title.textContent = '0' + (cards.childElementCount + 1) + '  ' + name
    const scope = document.createElement('small')
    scope.textContent = material
    const gate = document.createElement('small')
    gate.textContent = '→ ' + exit
    card.append(title,scope,document.createElement('span'),gate)
    card.addEventListener('click',chooseStage)
    cards.append(card)
  }

  /** 渲染各出口及其完整问题。连续输入期间保留选区与输入法状态。 */
  function renderStages(editing = false) {
    const graph = view?.graph
    field('phases').hidden = !graph
    field('label').textContent = graph ? stageContracts[selected][0] + ' · 附加评审问题' : ''
    if (!editing) question.value = graph?.reviews?.find(item => item.stage === selected)?.question ?? ''
    for (const card of cards.children) {
      const stage = card.dataset.stage
      const review = graph?.reviews?.find(item => item.stage === stage)
      card.setAttribute('aria-pressed',String(selected === stage))
      card.querySelector('span').textContent = review ? '评审 · ' + brief(review.question) : '无需附加评审'
    }
    field('guidance').textContent = selected === 'Implementation'
      ? '添加后，自动流也将在单测完成后等待评审和放行，再进入行为测试。'
      : '通过附加评审后仍需完成原审批。删除问题即可移除该评审，含阶段评审的模板只能作为根模板。'
  }

  /** 按固定阶段顺序写回同一份草稿，空问题删除配置，复用画布的撤销与重做历史。 */
  function changeReview() {
    if (!view?.graph || view.busy) return
    diagnostics.clear()
    board.record('review-' + selected)
    const graph = view.graph
    const entries = new Map((graph.reviews ?? []).map(item => [item.stage,item.question]))
    entries.set(selected,question.value.trim())
    graph.reviews = Object.keys(stageContracts).filter(stage => entries.get(stage)).map(stage => ({stage,question:entries.get(stage)}))
    view.dirty = true
    status.textContent = '基于 v' + graph.version + ' · 尚未保存'
    renderStages(true)
  }
  question.addEventListener('input',changeReview)

  /** 依赖列向右排列。未完成或带环的图也允许点击和修正。 */
  function draw() {
    renderStages()
    field('title').value = view.graph.name ?? ''
    field('parallel').value = String(view.graph.parallel ?? 1)
    const steps = view.graph.steps
    board.refresh()
    const active = steps.find(s => s.kind === view.focus)
    field('edit').hidden = false
    field('library').hidden = false
    library.render(active,view.graph.version)
    custom.render(active)
    diagnostics.refresh()
    when.disabled = mappedKeys(active).length > 0
    if (steps.some(s => mappedKeys(s).includes(active.kind))) field('remove').disabled = true
    when.value = active.when
    field('needs').replaceChildren('依赖')
    for (const s of steps.filter(s => canLink(s.kind) && s !== active)) {
      const label = document.createElement('label')
      const box = document.createElement('input')
      box.type = 'checkbox'
      box.checked = active.needs.includes(s.kind)
      box.disabled = mappedKeys(active).includes(s.kind)
      box.value = s.kind
      label.append(box,instanceTitle(s))
      field('needs').append(label)
    }
  }

  /** 保留草稿直到用户明确允许丢弃，提交过程中不允许切换。 */
  async function discard(leaving = true) {
    const current = view
    if (!current) return true
    if (current.busy || leaving && !await custom.discard()) return false
    if (view !== current || current.busy || (current.dirty || custom.unapplied()) && !await confirmAction('丢弃尚未保存的流水线修改？')) return false
    return (await board.flush() || await confirmAction('布局未能保存，仍要放弃本地布局？')) && view === current
  }

  /** 单一入口更新图模型，删除时同时断开所有引用。 */
  function change(event) {
    if (!view?.graph || view.busy) return
    const graph = view.graph
    const step = graph.steps.find(s => s.kind === view.focus)
    if (event.currentTarget.id === 'recipe-needs' && event.target.checked && circularEdge(graph.steps,event.target.value,step.kind)) {
      event.target.checked = false
      status.textContent = '无法连接，会形成循环依赖。'
      return
    }
    board.record()
    switch (event.currentTarget.id) {
      // 并发数是正整数，上界由宿主字段类型（u8）决定；留空或越界时在这里收敛，保存时由宿主校验非零。
      case 'recipe-parallel': graph.parallel = Math.min(255, Math.max(0, Math.trunc(Number(field('parallel').value)) || 0)); break
      case 'recipe-use': {
        view.positions = {}
        view.groups = []
        graph.parallel = 1
        const mode = field('template').value
        const checks = mode==='basic' ? ['Source'] : mode==='cargo' ? ['Source','Cargo','Cases'] : ['Source','Docs','Trace','Cases']
        graph.steps = checks.map(kind => ({kind,needs:[],when:'Passed'}))
        graph.steps.push({kind:'Execute',needs:[...checks],when:'Passed'})
        if (mode !== 'basic') graph.steps.push({kind:'Block',needs:[...checks],when:'Failed'})
        view.focus = 'Execute'
        break
      }
      case 'recipe-version': step.subflow = Number(field('version').value); break
      case 'recipe-when': step.when = when.value; break
      case 'recipe-needs': step.needs = Array.from(field('needs').querySelectorAll(':checked'), box => box.value); break
      case 'recipe-remove':
        delete view.positions[step.kind]
        for (const g of view.groups) g.members = g.members.filter(k => k !== step.kind)
        view.groups = view.groups.filter(g => g.members.length >= 2)
        graph.steps = graph.steps.filter(s => s !== step)
        for (const s of graph.steps) s.needs = s.needs.filter(dep => dep !== step.kind)
        view.focus = 'Execute'
        break
      case 'recipe-add':
        view.focus = kind.value
        graph.steps.push(newStep(view.focus,graph.version))
        break
    }
    view.dirty = true
    status.textContent = '基于 v' + graph.version + ' · 尚未保存'
    draw()
  }

  /** 只更新当前节点的配置，不重绘画布，保留输入法和撤销记录。 */
  function configure(event) {
    if (!view?.graph || view.busy) return
    const step = view.graph.steps.find(s => s.kind === view.focus)
    const key = event.currentTarget.id.slice(7)
    const value = event.currentTarget.value
    diagnostics.clear()
    board.record(event.currentTarget.matches('textarea,input') ? key : null)
    if (key === 'title') view.graph.name = value.trim()
    else if (key === 'mode' && nodeIndex.get(step.kind).panel === 'Command') step.action = value
    else if (key === 'approval' && nodeIndex.get(step.kind).panel === 'Approval') step.action = {Approval:value}
    else if (step.agent && !step.agent.custom) step.agent[key] = value
    else return
    view.dirty = true
    status.textContent = '基于 v' + view.graph.version + ' · 尚未保存'
  }
  for (const key of ['provider','role','material','task','mode','approval','title']) field(key).addEventListener('input',configure)

  /** 只读查看选中的定义，不覆盖当前父图草稿。超出本项目历史时由宿主拒绝。 */
  async function inspect() {
    const current = view
    if (!current?.graph || current.busy) return
    const version = Number(field('version').value)
    const output = field('history')
    panel.inert = current.busy = true
    output.hidden = false
    output.textContent = '正在读取…'
    try {
      const [graph] = await bridge('recipe',{selection:current.selection,version,draft:null,save:false})
      if (view !== current) return
      output.textContent = describeTemplate(graph)
    } catch (error) {
      if (view===current) output.textContent = typeof error==='string' ? error : '无法读取历史模板。'
    } finally {
      if (view===current) current.busy = panel.inert = false
    }
  }
  field('inspect').addEventListener('click',inspect)

  /** 序列化读取、预演、保存。预演成功仍需显式保存。 */
  async function request(event) {
    const current = view
    if (!current || current.busy || !nodeIndex.size) return
    const save = event?.currentTarget === field('save')
    const read = !event || event.currentTarget === field('reload')
    if (read && !(await discard(false)) || view !== current || current.busy) return
    if (!read && !current.graph) return
    if (!read && custom.unapplied()) {
      status.textContent = custom.unapplied()
      return
    }
    panel.inert = current.busy = true
    try {
      if (!read) await board.flush()
      const layout = save ? board.capture() : null
      const [graph,route,saved] = await bridge('recipe',{selection:current.selection,draft:read ? null : convertGraph(current.graph,nodeKind),save,layout})
      if (view !== current) return
      current.graph = convertGraph(graph,nodeKey)
      current.focus = read ? 'Execute' : current.focus
      if (!route) {
        diagnostics.clear()
        custom.clearInstances()
        current.dirty = false
        board.reset(saved)
        catalog.reset(true)
      }
      status.textContent = '模板 v' + graph.version + ' · ' + (route ? '预演 · '+[...describeReviews(graph),routeDescription(route)].join(' / ') : '下次新建运行时生效')
      draw()
    } catch (error) {
      if (view === current) status.textContent = typeof error === 'string' ? error : '模板暂不可用，请重新加载。'
    } finally {
      if (view === current) panel.inert = current.busy = false
    }
  }
  for (const key of ['add','remove','use']) field(key).addEventListener('click',change)
  for (const key of ['when','needs','version','parallel']) field(key).addEventListener('change',change)
  for (const key of ['save','preview','reload']) field(key).addEventListener('click',request)
  /** 只在进入独立页面且当前项目尚无图时读取，返回时保留草稿、撤销栈和布局。 */
  function enter() {
    if (location.hash === '#designer' && view && !view.graph) request()
  }
  window.addEventListener('hashchange',enter)

  /** 专注模式只折叠阶段设置和使用说明，不卸载控件、不改变草稿与项目布局。 */
  function focusCanvas(focused) {
    panel.classList.toggle('canvas-focus',focused)
    const button = field('focus')
    button.setAttribute('aria-pressed',String(focused))
    button.textContent = focused ? '显示阶段设置' : '专注画布'
  }

  /** 当前窗口按需切换编辑密度，选择另一项目时复位。 */
  field('focus').addEventListener('click',function toggleFocus() {
    focusCanvas(!panel.classList.contains('canvas-focus'))
  })

  /** 清除旧图和输入，不为未选择项目开放模板操作。 */
  function select(selection) {
    diagnostics.clear()
    view = selection == null ? null : {selection}
    selected = 'Design'
    focusCanvas(false)
    renderStages()
    board.reset()
    panel.hidden = !view
    document.querySelector('#designer-empty').hidden = !!view
    panel.inert = false
    catalog.reset(false)
    field('title').value = ''
    field('edit').hidden = true
    field('task').value = field('approval').value = ''
    field('history').textContent = ''
    map.replaceChildren()
    status.textContent = ''
    library.reset()
    custom.reset()
    enter()
  }
  /** 将角色配置作为一次可撤销编辑写入选中的 Agent，保留材料策略和依赖。 */
  function applyProfile(profile,selection) {
    if (view?.selection !== selection || !view.graph || view.busy) return false
    const step = view.graph.steps.find(item => item.kind === view.focus)
    if (!step?.agent || step.agent.custom) return false
    board.record()
    Object.assign(step.agent,{role:profile.role,provider:profile.provider,task:profile.prompt})
    view.dirty = true
    draw()
    status.textContent = '已套用角色“'+profile.name+'” · 核对任务后保存模板'
    return true
  }
  return {select,discard,applyProfile}
}

/** 编辑图和运行图共用同一套条件文案。 */
const conditions = {Passed:'全部通过', Failed:'任一失败', Finished:'全部已执行'}

/**
 * 根据依赖生成可键盘选中的卡片和方向连线，不接触运行或编辑会话。
 * @param {HTMLElement} map 承载独立滚动的图容器。
 * @param {Array} steps 已转换编号的节点列表，编辑中允许临时环。
 * @param {string} focus 当前选中的节点。
 * @param {object} positions 编辑会话覆盖的节点位置，默认自动布局。
 * @param {number} scale 视图显示倍数，运行与回放固定为一。
 * @param {Array} groups 编辑器视觉分组，无执行含义。
 * @returns {Map} 已放置的节点坐标。
 */
function drawGraph(map, steps, focus, positions = {}, scale = 1, groups = []) {
  const points = arrangeGraph(steps,positions,groups)
  const board = document.createElement('div')
  const svg = document.createElementNS('http://www.w3.org/2000/svg','svg')
  board.append(svg)
  for (const step of steps) {
    const {x,y} = points.get(step.kind)
    const button = document.createElement('button')
    button.dataset.kind = step.kind
    button.setAttribute('aria-pressed',String(focus === step.kind))
    button.style.left = x+'px'
    button.style.top = y+'px'
    const hint = document.createElement('small')
    hint.textContent = step.needs.length ? conditions[step.when] : '起点'
    const cluster = groups.find(g => g.members.includes(step.kind))
    if (cluster) {
      button.dataset.group = cluster.name
      hint.textContent = cluster.name+' · '+hint.textContent
      button.title = hint.textContent
    }
    if (step.agent?.custom) button.title = instanceTitle(step)
    button.append(instanceTitle(step)+(step.subflow ? ' · v'+step.subflow : ''),hint)
    board.append(button)
  }
  const width = Math.max(...Array.from(points.values(),p => p.x)) + 152
  const size = Math.max(...Array.from(points.values(),p => p.y)) + 78
  board.style.width = width+'px'
  board.style.height = size+'px'
  for (const s of steps) {
    const to = points.get(s.kind)
    for (const dep of s.needs) {
      const from = points.get(dep)
      const edge = document.createElementNS(svg.namespaceURI,'path')
      edge.setAttribute('d','M'+(from.x+144)+' '+(from.y+30)+' C'+(from.x+214)+' '+(from.y+30)+' '+(to.x-70)+' '+(to.y+30)+' '+to.x+' '+(to.y+30)+' m-6 -4 l6 4 -6 4')
      if (s.when==='Failed') edge.setAttribute('stroke-dasharray','5 3')
      svg.append(edge)
    }
  }
  if (map.id === 'recipe-map') {
    const frame = document.createElement('div')
    frame.style.width = width*scale+'px'
    frame.style.height = size*scale+'px'
    board.style.transform = 'scale('+scale+')'
    frame.append(board)
    map.replaceChildren(frame)
  } else map.replaceChildren(board)
  return points
}
