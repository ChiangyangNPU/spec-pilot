/** 角色中心只编辑项目预设和复制草稿，执行与确认仍由原有 Agent 及流水线控制器负责。 */

/**
 * 将内置模板和已存角色汇合到独立的编辑器，按项目隔离未提交输入。
 * @param {Function} bridge 受限桌面命令。
 * @param {Function} applyNode 写入同项目当前选中的 Agent 节点，不能替用户保存版本。
 * @returns {object} 切换项目和离开检查。
 */
function initializeProfiles(bridge,applyNode) {
  /** 仅按固定后缀读取本页控件。 */
  function field(key) { return document.getElementById('profile-'+key) }
  const panel = document.getElementById('profiles')
  const list = field('list')
  const form = field('form')
  const status = field('status')
  const fields = ['name','provider','role','prompt']
  const examples = [
    ['Analyst','需求澄清','梳理目标和范围，列出尚待用户确认的问题及可验证的验收标准。'],
    ['Architect','接口设计','列出接口契约、数据归属、并发边界、失败处理和兼容策略。'],
    ['Developer','变更规划','按模块给出最小实现步骤、受影响文件和逐步验证命令。'],
    ['Tester','回归测试','根据输入列出正常、异常和边界用例，分别给出前置条件和期望结果。']
  ]
  for (const key of ['provider','role']) {
    for (const option of document.getElementById('agent-'+key).options) field(key).add(option.cloneNode(true))
  }
  let view

  /** 切项目、刷新和选择其他模板都必须先处理未保存输入。 */
  async function discard() {
    const previous = view
    return !previous || (!previous.busy && (!previous.dirty || await confirmAction('丢弃未保存的角色修改？') && previous === view))
  }

  /** 只复制可见值，不接受脚本、路径或令牌配置项。 */
  function draft() {
    return {name:field('name').value.trim(),role:field('role').value,provider:field('provider').value,prompt:field('prompt').value}
  }

  /** 字节数与 Rust 一致（specpilot_core::limits::TASK_LIMIT），错误时禁止保存和应用，但保留用户输入。 */
  function budget() {
    const {name,prompt} = draft()
    const encoder = new TextEncoder()
    const size = encoder.encode(prompt).length
    const length = encoder.encode(name).length
    field('budget').textContent = '名称 '+length+' / 80 · 提示词 '+size+' / 262144 字节'
    for (const key of ['apply','node','save','copy']) field(key).disabled = !name || !prompt.trim() || size>262144 || length>80
  }

  /** 用稳定编号定位项目角色。内置项只生成新草稿，无法覆盖内置内容。 */
  function edit(key) {
    const row = view.rows.find(item => String(item.id) === key)
    const [role,name,prompt] = examples.find(item => item[0] === key) ?? ['General','','']
    const profile = row?.profile ?? {name,prompt,provider:'Codex',role}
    for (const name of fields) field(name).value = profile[name]
    view.row = row
    view.dirty = false
    list.value = view.key = key
    field('copy').hidden = field('delete').hidden = !row
    status.textContent = row ? '项目角色 #'+row.id+' · 修订 '+row.revision : key ? '内置模板 · 保存后生成项目角色' : '新建项目角色'
    budget()
  }

  /** 取消切换时恢复原选项及输入，避免把旧内容误存到新角色。 */
  async function choose() {
    const before = view
    const key = list.value
    list.value = view.key
    if (await discard() && view === before) edit(key)
  }

  /** 串行化目录读写。冲突只反馈错误，保留草稿供复制或另存。 */
  async function request(event) {
    const active = view
    if (!active || active.busy) return
    const key = event?.currentTarget.id
    const row = active.row
    let request = null
    if (key === 'profile-refresh' && !await discard()) return
    if (key === 'profile-delete') {
      if (!row || !await confirmAction('删除“'+row.profile.name+'”并丢弃本页修改？已复制的任务仍会保留。')) return
      request = {kind:'Delete',id:row.id,revision:row.revision}
    } else if (key === 'profile-save' && row) {
      request = {kind:'Update',id:row.id,revision:row.revision,profile:draft()}
    } else if (key === 'profile-save' || key === 'profile-copy') request = {kind:'Create',profile:draft()}
    if (active !== view || active.busy) return
    active.busy = field('refresh').disabled = list.disabled = form.inert = true
    try {
      const rows = await bridge('profiles',{selection:active.selection,request})
      if (active !== view) return
      active.rows = rows
      form.hidden = false
      list.replaceChildren(new Option('＋ 新建角色',''))
      for (const item of rows) list.add(new Option('#'+item.id+' · '+item.profile.name,String(item.id)))
      for (const [role,name] of examples) list.add(new Option('内置 · '+name,role))
      const keep = rows.find(item => item.id === row?.id)
      edit(String((request?.kind === 'Create' ? rows[0] : keep ?? rows[0])?.id ?? ''))
      if (request) status.textContent = request.kind === 'Delete' ? '已删除项目角色。' : '已保存 · '+status.textContent
    } catch (error) {
      if (view === active) status.textContent = typeof error === 'string' ? error : '角色操作失败，请稍后刷新。'
    } finally {
      if (view === active) active.busy = field('refresh').disabled = list.disabled = form.inert = false
    }
  }

  /** 显式替换任务，重置旧交接、目标文件和知识引用。流程编辑器自行记录一次撤销。 */
  async function apply(event) {
    const active = view
    const profile = draft()
    const node = event.currentTarget === field('node')
    const input = document.getElementById('agent-input')
    const provider = document.getElementById('agent-provider')
    const role = document.getElementById('agent-role')
    if (!active || active.busy || provider.disabled) return
    if (node || input.value || document.getElementById('agent-draft').textContent) {
      if (!await confirmAction(node ? '替换已选 Agent 节点的执行器、角色和任务？' : '替换当前任务并清空原交接和引用？')) return
    }
    if (active !== view || active.busy || provider.disabled) return
    if (node) {
      if (!applyNode(profile,active.selection)) {
        status.textContent = '请先在运行中心的流程编辑器中选中一个普通 Agent 节点。自定义实例使用定义中的角色。'
        return
      }
      location.hash = 'designer'
      document.getElementById('recipe-agent').scrollIntoView({block:'center'})
      return
    }
    provider.value = profile.provider
    provider.dispatchEvent(new Event('change'))
    role.value = profile.role
    role.dispatchEvent(new Event('change'))
    input.dataset.target = ''
    input.value = profile.prompt
    input.focus()
    status.textContent = '已填入任务，请核对后手动发送。'
  }

  /** 编辑仅更新提示和未保存标记，不自动写库。 */
  function changed() {
    view.dirty = true
    status.textContent = '角色有未保存的修改。'
    budget()
  }

  /** 项目切换撤销旧响应的展示资格并清空全部草稿。 */
  function select(selection) {
    view = selection == null ? null : {selection}
    panel.hidden = !view
    panel.open = false
    form.hidden = list.disabled = true
    form.inert = field('refresh').disabled = false
    for (const key of fields) field(key).value = ''
    list.replaceChildren()
    status.textContent = field('budget').textContent = ''
  }

  /** 仅首次打开时读库，避免与首页争用项目锁。 */
  function open() { if (panel.open && !view?.rows) request() }
  panel.addEventListener('toggle',open)
  list.addEventListener('change',choose)
  for (const key of fields) field(key).addEventListener('input',changed)
  for (const key of ['apply','node']) field(key).addEventListener('click',apply)
  for (const key of ['refresh','save','copy','delete']) field(key).addEventListener('click',request)
  return {select,discard}
}
