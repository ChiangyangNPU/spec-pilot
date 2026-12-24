/**
 * 项目预检页。系统选择器管理路径，界面仅展示快照，不保存目录或构造文件请求。
 * 全部文件名与路径使用文本节点，避免项目名被解释为 HTML。
 */

/**
 * 绑定选择和清除按钮。浏览器预览隐藏原生入口。
 * @param {Function|undefined} invoke 桌面命令桥，调用时不传入文件系统参数。
 */
function initializeProject(invoke) {
  const display = initializeHome(invoke)
  display(null)
  if (!invoke) return
  const open = document.querySelector('#home-open')
  const hint = document.querySelector('#home-status')
  const refreshRecents = initializeRecents(invoke, choose)
  open.addEventListener('click', choose)
  let selected
  /** 发布成功后只更新已知的阶段文件条目，其他清单保持上次预检结果。 */
  function published(file = 'docs/01-srs.md') {
    if (!/^docs\/0[1-6]-/.test(file)) return
    const name = file.slice(5)
    if (!selected) return
    if (!selected.documents.includes(name)) selected.documents.push(name)
    selected.missing = selected.missing.filter(file => file !== name)
    render(selected)
  }
  /** 切换分支前核对当前项目的输入，切换成功后重新选择同一代次。 */
  async function canSwitch() {
    return !button.disabled && !team.busy() && await recipe.discard() && await editor.discard() && await pipeline.discard() && await knowledge.discard() && await profiles.discard()
  }
  const gitPanel = initializeGit(invoke, canSwitch, render)
  const recipe = initializeRecipe(invoke)
  const profiles = initializeProfiles(invoke,recipe.applyProfile)
  const knowledge = initializeKnowledge(invoke)
  const pipeline = initializePipeline(invoke, published)
  const editor = initializeEditor(invoke, published)
  const selectApproval = initializeApproval(invoke)
  // 首屏、待办和仪表盘可能在同一导航事件读项目，按发起顺序归还原生项目锁。
  let reads = Promise.resolve()
  /**
   * 仅串行化首页自动读取。写入和其他页面操作保持各自的授权、时效检查及错误反馈。
   * @param {string} command 原生命令名。
   * @param {object} args 含原始选择号的只读参数。
   * @returns {Promise<unknown>} 该次请求的独立结果，失败不会阻断后续查询。
   */
  function homeBridge(command,args) {
    if (command !== 'inbox' && command !== 'dashboard' && !(command === 'workflow' && !args.request)) {
      return invoke(command,args)
    }
    const request = reads.then(() => invoke(command,args))
    reads = request.catch(() => undefined)
    return request
  }
  const inbox = initializeInbox(homeBridge)
  const team = initializeTeam(invoke,inbox.changed)
  const trace = initializeTrace(invoke)
  const selectCenter = initializeCenter(homeBridge, trace.open)
  const selectRuns = initializeRuns(invoke)
  const button = document.querySelector('#choose-project')
  const remove = document.querySelector('#clear-project')
  const status = document.querySelector('#project-status')
  const report = document.querySelector('#project-report')
  const files = document.querySelector('#project-documents')
  const count = document.querySelector('#document-count')
  const path = document.querySelector('#project-path')
  const skipped = document.querySelector('#project-skipped')
  const markers = {directory: '发现 .git 目录', file: '发现 .git 指针文件', absent: '当前目录未识别到 .git'}
  const prompt = '选择项目后可查看已有的开发约束、构建入口和阶段文档。'

  /** 从当前页面移除全部上次选择的结果，不发送命令或删除磁盘内容。 */
  function clear() {
    selected = null
    gitPanel(null)
    recipe.select(null)
    profiles.select(null)
    knowledge.select(null)
    pipeline.select(null)
    editor.select(null)
    display(null)
    hint.textContent = ''
    selectApproval(null)
    team.select(null)
    inbox.select(null)
    trace.select(null)
    selectCenter(null)
    selectRuns(null)
    report.hidden = true
    path.textContent = count.textContent = skipped.textContent = ''
    for (const field of report.querySelectorAll('dd')) field.textContent = ''
    files.replaceChildren()
    status.textContent = prompt
    button.textContent = '选择目录'
  }

  /**
   * 按编号展示既有与缺少的文档，异常路径另列说明。文件存在性不转换为门禁结论。
   * @param {object} snapshot Rust 返回的本次工作区清单。
   */
  function render(snapshot) {
    display(snapshot)
    if (selected !== snapshot) {
      selected = snapshot
      gitPanel(snapshot.selection)
      recipe.select(snapshot.selection)
      profiles.select(snapshot.selection)
      knowledge.select(snapshot.selection)
      pipeline.select(snapshot.selection)
      editor.select(snapshot.selection)
      selectApproval(snapshot.selection)
      team.select(snapshot.selection)
      inbox.select(snapshot.selection)
      trace.select(snapshot.selection)
      selectCenter(snapshot.selection)
      selectRuns(snapshot.selection)
    }
    const {root, git, buildFiles, guidance, changes, documents, missing, skipped: warnings} = snapshot
    const names = [...documents, ...missing].sort()
    path.textContent = root
    document.querySelector('#project-git').textContent = markers[git]
    document.querySelector('#project-build').textContent = buildFiles.join('、') || '未发现常见构建文件'
    document.querySelector('#project-guidance').textContent = guidance.join('、') || '未发现约束或说明文件'
    document.querySelector('#project-changes').textContent = changes ? '发现 docs/changes' : '未发现 docs/changes'
    count.textContent = '阶段文档 · ' + documents.length + ' / ' + names.length
    files.replaceChildren()
    for (const name of names) {
      const row = document.createElement('li')
      const badge = document.createElement('span')
      const present = documents.includes(name)
      badge.textContent = present ? '已发现' : '未确认'
      if (present) badge.className = 'present'
      row.append(name, badge)
      files.append(row)
    }
    skipped.textContent = warnings.length ? '已跳过空文件、异常类型、链接或无法访问的条目，包括 ' + warnings.join('、') : ''
    button.textContent = '更换目录'
    status.textContent = ''
    report.hidden = false
  }

  /**
   * 一次只打开一个系统选择器。取消保留上次结果，失败清除旧状态并允许重试。
   * @returns {Promise<void>} 对话框和本次预检均已结束。
   */
  async function choose(event) {
    const recent = typeof event === 'number' ? event : null
    if (button.disabled || team.busy() || !(await recipe.discard()) || !(await editor.discard()) || !(await pipeline.discard()) || !(await knowledge.discard()) || !(await profiles.discard())) return
    open.disabled = button.disabled = remove.disabled = true
    hint.textContent = '正在等待选择…'
    const previous = status.textContent
    status.textContent = '正在等待目录选择或读取项目清单…'
    try {
      const snapshot = recent == null ? await invoke('choose_project') : await invoke('choose_project', {recent})
      hint.textContent = ''
      if (snapshot) {
        render(snapshot)
        if (snapshot.remembered === false) hint.textContent = '已打开，最近项目记录未能写入。'
        refreshRecents()
      }
      else status.textContent = previous
    } catch (error) {
      if (recent == null) clear()
      hint.textContent = status.textContent = typeof error === 'string' ? error : '无法完成预检，请重新选择目录。'
    } finally {
      open.disabled = button.disabled = remove.disabled = false
    }
  }

  clear()
  button.addEventListener('click', choose)
  /** 清除预检也会撤销编辑授权。 */
  async function forget() {
    if (!team.busy() && await recipe.discard() && await editor.discard() && await pipeline.discard() && await knowledge.discard() && await profiles.discard()) clear()
  }
  remove.addEventListener('click', forget)
  button.hidden = false
}
