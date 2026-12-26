/**
 * 只按宿主快照中的序号请求 Git 动作。原生复核实际仓库、选择号与一次性票据。
 * @param {Function} bridge 桌面命令。
 * @param {Function} canSwitch 在换分支前检查未保存草稿。
 * @param {Function} renderProject 切换成功后刷新预检与其他项目页。
 * @returns {Function} 清空过期预览并绑定项目。
 */
function initializeGit(bridge, canSwitch, renderProject) {
  /** 获取固定面板元素。 */
  function el(id) { return document.querySelector('#git-' + id) }
  const panel = el('panel')
  const status = el('status')
  const files = el('files')
  let view

  /** 提交说明经命令行传给 Git 的字节上限，与宿主的 ARGUMENT_LIMIT 相同。 */
  const MESSAGE_LIMIT = 30 * 1024
  const encoder = new TextEncoder()

  /** 只允许已核对全部暂存区且提交说明非空的动作。 */
  function enable() {
    const text = el('message').value
    // 每个字符至多三个字节：只有字符数可能越界时才按 UTF-8 计字节。
    const bytes = text.length > MESSAGE_LIMIT / 3 ? encoder.encode(text).length : 0
    el('commit').disabled = !view?.staged || !el('reviewed').checked || !text.trim() || bytes > MESSAGE_LIMIT
    status.textContent = bytes > MESSAGE_LIMIT ? '提交说明共 '+bytes+' 字节，超过命令行可容纳的 30 KiB。' : view?.message ?? status.textContent
  }

  /** 每次读取都撤销勾选并重建可选条目，正文只作为文本节点显示。 */
  function show(data) {
    const s = data.snapshot
    view.token = data.token
    view.message = data.message
    view.staged = Boolean(s.staged)
    el('head').textContent = s.branch + ' · ' + s.head.slice(0,12)
    el('branches').replaceChildren()
    for (const [i,branch] of s.branches.entries()) {
      if (branch !== s.branch) el('branches').add(new Option(branch,i))
    }
    el('switch').disabled = !!s.files.length || !el('branches').options.length
    el('create').disabled = !!s.files.length
    el('trees').textContent = s.worktrees
    el('staged').textContent = s.staged || '暂无暂存改动'
    el('unstaged').textContent = s.unstaged || '暂无已跟踪文件差异'
    files.replaceChildren()
    if (!s.files.length) files.textContent = '工作区干净'
    for (const [index,[code,name]] of s.files.entries()) {
      const row = document.createElement('div')
      const path = document.createElement('code')
      path.textContent = code + '  ' + name
      row.append(path)
      if (!code.endsWith(' ')) {
        const stage = document.createElement('button')
        stage.textContent = '暂存'
        stage.dataset.index = index
        row.append(stage)
      }
      files.append(row)
    }
    el('reviewed').checked = false
    enable()
    el('body').hidden = false
    status.textContent = data.message
  }

  /** 单次命令独占当前面板。拒绝、失败和超时后必须重新检查，避免重放未知结果。 */
  async function request(event) {
    const current = view
    const button = event.target.closest('button')
    if (!current || current.busy || !button || button.disabled || document.querySelector('#home-open').disabled) return
    const name = el('name').value.trim()
    const action = { 'git-switch':{Switch:Number(el('branches').value)}, 'git-create':{Create:name},
      'git-tree':{Worktree:name}, 'git-commit':{Commit:el('message').value.trim()} }[button.id] ??
      (button.dataset.index == null ? null : {Stage:Number(button.dataset.index)})
    if (action && ('Switch' in action || 'Create' in action) && !await canSwitch()) return
    if (current !== view || current.busy) return
    panel.inert = current.busy = true
    status.textContent = '请核对原生授权窗口…'
    try {
      const result = await bridge('git_workspace',{selection:current.selection,token:action ? current.token : null,action})
      if (view !== current) return
      if (result.report) renderProject({...result.report,selection:current.selection})
      if (action?.Commit) el('message').value = ''
      show(result)
    } catch (error) {
      if (view !== current) return
      status.textContent = (typeof error === 'string' ? error : 'Git 操作中断。') + ' 请重新检查。'
      el('body').hidden = true
      el('head').textContent = ''
    } finally {
      if (current === view) panel.inert = current.busy = false
    }
  }
  panel.addEventListener('click',request)
  el('message').addEventListener('input',enable)
  el('reviewed').addEventListener('change',enable)

  /** 换项目清空旧路径、差异、说明与票据。 */
  return function select(selection) {
    if (view && view.selection === selection) return
    view = selection == null ? null : {selection}
    panel.hidden = !view
    panel.inert = panel.open = false
    el('body').hidden = true
    el('message').value = el('name').value = ''
    for (const id of ['trees','files','head','staged','unstaged','branches']) el(id).replaceChildren()
    status.textContent = '仅检查可信仓库。修改需要单独确认，不会自动推送。'
  }
}
