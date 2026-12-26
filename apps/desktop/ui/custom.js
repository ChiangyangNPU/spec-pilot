/** 项目自定义节点编辑器。定义写入目录，实例通过 Rust 编译后才作为可撤销修改进入图。 */

/** 返回由材料映射维护的前置节点，供表单、连线和删除保护共用。 */
function mappedKeys(step) {
  return (step.agent?.custom?.bindings ?? []).map(b => nodeKey({Agent:b.slot}))
}

/** 画布与依赖列表使用图中的冻结名称，保留稳定编号便于对照日志。 */
function instanceTitle(step) {
  const instance = step.agent?.custom
  return instance ? stepTitle(step.kind)+' · '+instance.blueprint.name : stepTitle(step.kind)
}

/** 取完整文本回复的端口，普通角色沿用默认的 reply。 */
function outputName(step) { return step.agent.custom?.blueprint.output ?? 'reply' }

/** 拼出运行或预演时的映射摘要，明确材料名与源节点。 */
function mappingSummary(custom) {
  const names = custom.bindings.map(b => b.input+' ← Agent '+b.slot+'.'+b.output)
  return [...names,'输出 · '+custom.blueprint.output].join(' / ')
}

/**
 * 动态构造实参和端口选项。输入以文本发送，类型和预算由 Rust 复核。
 * @param {HTMLElement} form 当前实例或新增区域。
 * @param {object} instance 声明、已设置的值和映射。
 * @param {Array} steps 当前图的节点列表。
 * @param {string} [target] 更新实例时排除自身和可能成环的来源。
 */
function instanceForm(form,instance,steps,target) {
  const {blueprint,values,bindings} = instance
  form.replaceChildren()
  const types = {Text:'文本',Integer:'整数',Boolean:'布尔'}
  for (const parameter of blueprint.parameters) {
    const label = document.createElement('label')
    const input = document.createElement(parameter.kind === 'Boolean' ? 'select' : 'input')
    input.dataset.parameter = parameter.name
    if (parameter.kind === 'Boolean') {
      for (const value of ['','true','false']) input.add(new Option(value || '请选择',value))
    } else {
      // 与 Rust 的 specpilot_core::limits::TASK_LIMIT（256 KiB）一致；按字符计数的上限不会比字节上限更严。
      input.maxLength = 262144
      input.placeholder = parameter.fallback ?? '必填'
    }
    input.value = Object.hasOwn(values,parameter.name) ? values[parameter.name] : parameter.fallback ?? ''
    label.append(parameter.name+' · '+types[parameter.kind]+' ',input)
    form.append(label)
  }
  for (const name of blueprint.inputs) {
    const label = document.createElement('label')
    const select = document.createElement('select')
    select.dataset.port = name
    select.add(new Option('请选择上游输出',''))
    const saved = bindings.find(b => b.input === name)
    for (const step of steps) {
      if (!step.agent || target && circularEdge(steps,step.kind,target)) continue
      const slot = nodeKind(step.kind).Agent
      const output = outputName(step)
      const option = new Option(instanceTitle(step)+'.'+output,String(slot))
      option.dataset.output = output
      option.selected = saved?.slot === slot && saved.output === output
      select.add(option)
    }
    label.append('输入 '+name+' ',select)
    form.append(label)
  }
}

/** 取得表单实参和有序映射，不从窗口接收任何运行材料正文。 */
function readInstance(form,blueprint) {
  const values = Object.create(null)
  const bindings = []
  for (const input of form.querySelectorAll('[data-parameter]')) {
    if (input.value) values[input.dataset.parameter] = input.value
  }
  for (const select of form.querySelectorAll('[data-port]')) {
    if (select.value) bindings.push({input:select.dataset.port,slot:Number(select.value),output:select.selectedOptions[0].dataset.output})
  }
  return {blueprint,values,bindings}
}

/**
 * 管理项目目录与实例配置。异步操作共享编辑器锁，切项目丢弃旧结果。
 * @param {Function} bridge 桌面命令入口。
 * @param {Function} current 取得当前项目身份和模板草稿。
 * @param {object} board 提供历史记录和布局队列。
 * @param {Function} draw 按图刷新，保留尚未提交的定义。
 * @returns {object} 会话重置、重绘与未保存保护。
 */
function initializeCustom(bridge,current,board,draw) {
  /** 限定到编辑器内部的固定标识。 */
  function field(id) { return document.getElementById('custom'+(id ? '-'+id : '')) }
  const editor = document.getElementById('recipe')
  const list = field('list')
  const status = field('status')
  const parameters = field('parameters')
  let rows = []
  let selected
  let loaded = false
  let dirty = false
  /** 尚未应用的参数按实例保存，切换焦点时保留，变更实例或模板基准后丢弃。 */
  const pending = new Map()
  let editing
  let previous

  for (const id of ['provider','role']) {
    const options = document.getElementById('recipe-'+id).options
    for (const option of options) field(id).add(new Option(option.text,option.value))
  }

  /** 标记定义表单有未保存编辑，不改变模板本身的脏状态。 */
  function changed() {
    dirty = true
    field('add').disabled = true
    status.textContent = '定义有修改，请先保存或刷新。'
  }

  /** 构造一项可移除的参数声明，默认值留空表示必填。 */
  function parameter(item = {}) {
    const row = document.createElement('div')
    row.className = 'tools'
    const name = document.createElement('input')
    name.placeholder = '参数名'
    name.setAttribute('aria-label','参数名')
    name.maxLength = 32
    name.value = item.name ?? ''
    const kind = document.createElement('select')
    kind.setAttribute('aria-label','参数类型')
    for (const [value,label] of Object.entries({Text:'文本',Integer:'整数',Boolean:'布尔'})) kind.add(new Option(label,value))
    kind.value = item.kind ?? 'Text'
    const fallback = document.createElement('input')
    fallback.placeholder = '默认值（可选）'
    fallback.setAttribute('aria-label','默认值')
    fallback.maxLength = 262144
    fallback.value = item.fallback ?? ''
    const remove = document.createElement('button')
    remove.textContent = '移除参数'
    /** 删除当前声明并恢复新增额度，保留其余输入。 */
    remove.onclick = function removeParameter() {
      row.remove()
      field('param').disabled = false
      changed()
    }
    row.append(name,kind,fallback,remove)
    parameters.append(row)
    field('param').disabled = parameters.childElementCount >= 8
  }

  /** 收集声明的保存快照，保留参数和输入的用户排列顺序。 */
  function definition() {
    const items = []
    for (const row of parameters.children) {
      const [name,kind,fallback] = row.children
      items.push({name:name.value.trim(),kind:kind.value,fallback:fallback.value || null})
    }
    const ports = field('inputs').value.trim()
    return {name:field('name').value.trim(),provider:field('provider').value,role:field('role').value,
      template:field('template').value,parameters:items,inputs:ports ? ports.split(/[,，]/).map(name => name.trim()) : [],output:field('output').value.trim()}
  }

  /** 返回选中实例，普通节点没有实例编辑权限。 */
  function focused() {
    const view = current()
    return view?.graph?.steps.find(step => step.kind === view.focus)
  }

  /** 找到注册中心中首个空闲 Agent 身份。 */
  function available() {
    const used = new Set(current().graph.steps.map(s => s.kind))
    for (const [key,item] of nodeIndex) if (item.panel === 'Agent' && !used.has(key)) return key
  }

  /** 记录中间输入，保存模板前必须先通过 Rust 编译或明确放弃。 */
  function stageInstance() {
    const active = focused()
    if (!active?.agent?.custom) return
    const draft = readInstance(field('values'),active.agent.custom.blueprint)
    pending.set(active.kind,{signature:editing,draft})
    field('feedback').textContent = '参数尚未应用，请应用或还原后再保存模板。'
    field('cancel').hidden = false
  }

  /** 回到最近应用的配置，不修改图、目录或历史。 */
  function cancelInstance() {
    const active = focused()
    pending.delete(active.kind)
    editing = null
    render(active)
  }

  /** 清空旧模板的未提交实例配置。 */
  function clearInstances() {
    pending.clear()
    previous = editing = null
  }

  /** 仅在草稿仍存在时提示准确的实例编号。 */
  function unapplied() {
    const key = pending.keys().next().value
    return key ? '请先选中 '+stepTitle(key)+'，应用或还原参数与映射。' : ''
  }

  /** 刷新映射选项时保留仍适用的输入。实例变更或撤销时按冻结值重建。 */
  function render(active) {
    const steps = current().graph.steps
    const instance = active.agent?.custom
    for (const [key,item] of pending) {
      const step = steps.find(s => s.kind === key)
      if (JSON.stringify([key,step?.agent?.custom]) !== item.signature) pending.delete(key)
    }
    const signature = JSON.stringify([active.kind,instance])
    const form = field('values')
    field('instance').hidden = !instance
    if (instance) {
      const draft = pending.get(active.kind)?.draft ?? instance
      instanceForm(form,draft,steps,active.kind)
      field('preview').textContent = [instance.blueprint.name,active.agent.provider,active.agent.role,mappingSummary(instance)].join(' · ')+'\n'+active.agent.task
    } else form.replaceChildren()
    field('cancel').hidden = !pending.has(active.kind)
    if (signature !== editing) field('feedback').textContent = pending.has(active.kind) ? '参数尚未应用。' : ''
    editing = signature
    field('use').hidden = !selected
    if (selected) {
      const args = field('arguments')
      const blueprint = selected.blueprint
      const draft = previous === selected ? readInstance(args,blueprint) : {blueprint,values:{},bindings:[]}
      instanceForm(args,draft,steps)
      field('summary').textContent = [blueprint.provider,blueprint.role,'输出 · '+blueprint.output,'只读调用，逐次授权'].join(' / ')
      field('add').disabled = dirty || !available()
      field('add').textContent = available() ? '添加自定义节点' : 'Agent 编号已用完'
    }
    previous = selected
  }

  /** 将目录中的指定修订或本地副本装入定义表单，不修改已存在的实例。 */
  function show(entry,copy) {
    selected = entry
    const source = copy ?? entry?.blueprint
    dirty = !!copy
    status.textContent = copy ? '已复制，请核对名称后保存。' : ''
    list.value = entry ? String(entry.id) : ''
    field('name').value = source?.name ?? ''
    field('provider').value = source?.provider ?? 'Codex'
    field('role').value = source?.role ?? 'General'
    field('template').value = source?.template ?? ''
    field('inputs').value = source?.inputs.join(', ') ?? ''
    field('output').value = source?.output ?? 'reply'
    parameters.replaceChildren()
    field('param').disabled = false
    for (const p of source?.parameters ?? []) parameter(p)
    field('definition').hidden = !loaded
    field('new').disabled = !loaded
    field('definition').open = !entry
    if (!entry) field('arguments').replaceChildren()
    field('delete').disabled = field('copy').disabled = !entry
    field('save').textContent = entry ? '更新定义' : '保存定义'
    if (current()?.graph) render(focused())
  }

  /** 仅切项目清除目录和输入，保存新模板保留未提交的节点定义。 */
  function reset() {
    rows = []
    loaded = false
    clearInstances()
    field().open = false
    list.replaceChildren(new Option('等待读取目录',''))
    field('arguments').replaceChildren()
    field('values').replaceChildren()
    field('preview').textContent = field('summary').textContent = field('feedback').textContent = ''
    show(null)
  }

  /** 目录切换或离开项目前，请用户决定是否保留尚未保存的定义。 */
  async function discard() {
    return !dirty || await confirmAction('丢弃尚未保存的自定义节点定义？')
  }

  /** 将服务端完整目录替换为当前选择，更新后以稳定编号恢复选中项。 */
  function received(result,id) {
    rows = result
    loaded = true
    list.replaceChildren(new Option('新定义',''))
    for (const row of rows) list.add(new Option(row.blueprint.name+' · r'+row.revision,String(row.id)))
    show(rows.find(row => row.id === id) ?? rows[0])
  }

  /** 绑定图中选定的上游并一次性写入可撤销历史，保留额外的控制依赖。 */
  async function apply(view,update) {
    const step = update ? focused() : null
    const custom = step?.agent?.custom
    const key = update ? step.kind : available()
    if (!key || update && !custom || !update && (!selected || dirty)) return
    const form = field(update ? 'values' : 'arguments')
    const instance = readInstance(form,update ? custom.blueprint : selected.blueprint)
    if (instance.bindings.length !== instance.blueprint.inputs.length) throw '请为每个输入选择上游输出。'
    const agent = await bridge('compile_instance',{instance})
    if (current() !== view) return
    const target = step ?? newStep(key,view.graph.version)
    const previousKeys = mappedKeys(target)
    const needs = new Set(target.needs.filter(dep => !previousKeys.includes(dep)))
    for (const binding of instance.bindings) {
      const source = nodeKey({Agent:binding.slot})
      if (circularEdge(view.graph.steps,source,key)) throw '映射会形成循环依赖。'
      needs.add(source)
    }
    board.record()
    target.agent = agent
    target.needs = [...needs]
    if (instance.bindings.length) target.when = 'Passed'
    if (!update) view.graph.steps.push(target)
    view.focus = key
    view.dirty = true
    pending.delete(key)
    editing = null
    draw()
    document.getElementById('recipe-status').textContent = '已配置 '+instanceTitle(target)+' · 尚未保存模板'
    field(update ? 'feedback' : 'status').textContent = update ? '已应用到草稿。' : '已加入画布，请连接后续节点。'
  }

  /** 同一时刻只处理一个用户意图，冲突和校验失败保留原始表单。 */
  async function perform(action) {
    const view = current()
    if (!view?.graph || view.busy) return
    const feedback = field(['apply','reuse'].includes(action) ? 'feedback' : 'status')
    editor.inert = view.busy = true
    try {
      if (['new','list','refresh','reuse'].includes(action) && !await discard()) {
        list.value = selected ? String(selected.id) : ''
        return
      }
      if (current() !== view) return
      if (action === 'list') return show(rows.find(row => String(row.id) === list.value))
      if (action === 'new') return show(null)
      if (action === 'apply' || action === 'add') return await apply(view,action === 'apply')
      await board.flush()
      const {id,revision} = selected ?? {}
      let request = null
      if (action === 'delete') {
        if (!selected || !await confirmAction('删除选中的定义及当前表单修改？已加入模板的实例会保留。')) return
        request = {kind:'Delete',id,revision}
      } else if (action === 'save' || action === 'copy') {
        const blueprint = definition()
        request = selected && action === 'save' ? {kind:'Update',id,revision,blueprint} : {kind:'Create',blueprint}
      }
      if (current() !== view) return
      const result = await bridge('blueprints',{selection:view.selection,request})
      if (current() !== view) return
      received(result,request?.kind === 'Update' ? id : undefined)
      if (action === 'reuse') {
        const copy = structuredClone(focused().agent.custom.blueprint)
        copy.name = Array.from(copy.name).slice(0,36).join('')+' 副本'
        show(null,copy)
        field().open = true
        field().scrollIntoView({block:'nearest'})
      } else if (request) status.textContent = action === 'delete' ? '定义已删除，实例仍保留。' : '已保存定义，可重复添加。'
    } catch (error) {
      if (view === current()) feedback.textContent = typeof error === 'string' ? error : '自定义节点操作未完成，请检查输入后重试。'
    } finally {
      if (view === current()) editor.inert = view.busy = false
    }
  }

  /** 事件只携带固定操作名，目录正文由当前表单取得。 */
  function command(event) { perform(event.currentTarget.id.slice(7)) }
  /** 按需读取项目目录，避免打开模板时并发争用同一个项目锁。 */
  function openPanel() {
    if (field().open && !loaded && !dirty) {
      status.textContent = '正在读取项目定义…'
      perform('refresh')
    }
  }
  /** 加入一个空声明，不隐式修改任务模板。 */
  function addParameter() { parameter(); changed() }
  field('values').addEventListener('input',stageInstance)
  field('cancel').addEventListener('click',cancelInstance)
  field('definition').addEventListener('input',changed)
  field('param').addEventListener('click',addParameter)
  field().addEventListener('toggle',openPanel)
  list.addEventListener('change',command)
  for (const key of ['save','copy','delete','new','refresh','add','apply','reuse']) field(key).addEventListener('click',command)
  return {reset,render,discard,clearInstances,unapplied}
}
