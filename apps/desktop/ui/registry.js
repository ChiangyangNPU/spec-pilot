/** 工作台共享 Rust 内置目录。脚本只索引显示信息和复制编辑初值，调度由领域层负责。 */

/** 字符串身份到稳定枚举值和面板说明的只读索引，加载成功后整体替换。 */
let nodeIndex = new Map()

/** 将 Rust 带编号的节点转换为画布和布局使用的稳定键。 */
function nodeKey(kind) { return typeof kind === 'string' ? kind : Object.keys(kind)[0]+Object.values(kind)[0] }

/** 从目录还原实际枚举，无法解析的身份交由 Rust 拒绝。 */
function nodeKind(key) { return nodeIndex.get(key)?.kind ?? key }

/** 目录不可用时，旧运行仍显示稳定标识。 */
function stepTitle(key) { return nodeIndex.get(key)?.title ?? key }

/**
 * 在启用项目操作前加载一次完整目录，失败时仅停用编辑器。
 * @param {Function} bridge 无需项目选择的只读命令。
 */
async function loadRegistry(bridge) {
  if (!bridge) return
  try {
    const entries = new Map()
    for (const definition of await bridge('node_registry')) {
      for (const kind of definition.kinds) {
        const suffix = typeof kind === 'string' ? '' : ' '+Object.values(kind)[0]
        const key = nodeKey(kind)
        if (entries.has(key)) throw new Error('重复节点')
        entries.set(key,{...definition,kind,title:definition.title+suffix})
      }
    }
    if (entries.has('Execute')) nodeIndex = entries
  } catch {
    nodeIndex = new Map()
  }
}

/** 判断能否成为上游，阻断与执行出口只能接收入边。 */
function canLink(key) {
  const entry = nodeIndex.get(key)
  return !!entry && entry.panel !== 'Exit'
}

/** 按目录创建独立草稿，子图默认引用当前已保存版本。 */
function newStep(key,version) {
  const definition = nodeIndex.get(key)
  const step = structuredClone(definition.prototype)
  step.kind = key
  if (definition.panel === 'Subflow') step.subflow = version
  return step
}

/**
 * 从同一目录生成可用节点清单与选中节点的配置面板。
 * @param {Function} field 固定编辑器控件。
 * @param {Function} current 读取当前项目，避免过滤旧图。
 * @returns {object} 项目重置和表单重绘操作。
 */
function initializeNodeLibrary(field,current) {
  const category = field('category')
  const search = field('search')
  const kind = field('kind')
  const categories = new Set(Array.from(nodeIndex.values(),entry => entry.category))
  for (const label of categories) category.add(new Option(label,label))

  /** 按选项说明添加后的材料与权限。无匹配时保持按钮禁用。 */
  function explain() {
    const entry = nodeIndex.get(kind.value)
    field('add').disabled = !entry
    field('description').textContent = entry ? [entry.category,entry.input+' → '+entry.output,entry.permission].join(' · ') : '没有可添加的匹配节点。可清空搜索、切换分类或检查已有节点和模板版本。'
  }

  /** 仅列出首个空闲编号。过滤和切换焦点时尽可能保留当前选择。 */
  function list() {
    const graph = current()?.graph
    if (!graph) return
    const used = new Set(graph.steps.map(step => step.kind))
    const previous = kind.value
    const query = search.value.trim().toLowerCase()
    const shown = new Set()
    kind.replaceChildren()
    for (const [key,item] of nodeIndex) {
      if (used.has(key) || shown.has(item.kinds) || item.panel === 'Subflow' && !graph.version) continue
      shown.add(item.kinds)
      if (category.value && item.category !== category.value) continue
      if (![key,item.title,item.input,item.output,item.permission,item.category].join(' ').toLowerCase().includes(query)) continue
      kind.add(new Option(item.title,key,false,key === previous))
    }
    explain()
  }

  /** 同步已选实例与适用控件，禁止把其他面板的输入带入当前配置。 */
  function render(active,version) {
    const item = nodeIndex.get(active.kind)
    field('name').textContent = instanceTitle(active)
    field('contract').textContent = [item.category,'输入 · '+item.input,'输出 · '+item.output,item.permission].join('   /   ')
    field('remove').disabled = active.kind === 'Execute'
    field('child').hidden = item.panel !== 'Subflow'
    field('history').hidden = true
    field('version').max = version
    field('version').value = active.subflow ?? ''
    field('command').hidden = item.panel !== 'Command'
    field('question').hidden = item.panel !== 'Approval'
    field('mode').value = typeof active.action === 'string' ? active.action : 'Check'
    field('approval').value = active.action?.Approval ?? ''
    field('agent').hidden = item.panel !== 'Agent' || !!active.agent?.custom
    if (active.agent) for (const key of ['provider','role','material','task']) field(key).value = active.agent[key]
    list()
  }

  /** 项目切换清空筛选，目录异常时保留原因并关闭写入口。 */
  function reset() {
    search.value = category.value = ''
    kind.replaceChildren()
    field('library').hidden = true
    field('description').textContent = field('contract').textContent = ''
    if (!nodeIndex.size) {
      field('status').textContent = '内置节点目录不可用，已停用模板编辑。请重启或检查安装包。'
      for (const control of field().querySelectorAll('button:not([data-page]),select,input,textarea')) control.disabled = true
    }
  }

  category.addEventListener('change',list)
  search.addEventListener('input',list)
  kind.addEventListener('change',explain)
  return {render,reset}
}
