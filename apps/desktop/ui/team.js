/**
 * 项目首页的可选团队连接。展开面板、选择项目和编辑需求均不会自动访问网络。
 * @param {Function} invoke 只传选择代次和用户动作的宿主桥。
 * @returns {object} 项目切换通知与忙状态查询。
 */
function initializeTeam(invoke) {
  const panel = document.querySelector('#team-panel')
  const mode = document.querySelector('#team-mode')
  const status = document.querySelector('#team-status')
  const connect = document.querySelector('#team-connect')
  const refresh = document.querySelector('#team-refresh')
  const leave = document.querySelector('#team-leave')
  const publish = document.querySelector('#team-publish')
  const publishGit = document.querySelector('#team-publish-git')
  const commit = document.querySelector('#team-commit')
  const view = document.querySelector('#team-view')
  const source = document.querySelector('#team-source')
  const local = document.querySelector('#team-local')
  const remote = document.querySelector('#team-remote')
  const history = document.querySelector('#team-history')
  const task = document.querySelector('#team-task')
  const reviewer = document.querySelector('#team-reviewer')
  const assignment = document.querySelector('#team-assignment')
  const assign = document.querySelector('#team-assign')
  const decision = document.querySelector('#team-decision')
  const material = document.querySelector('#team-material')
  const approve = document.querySelector('#team-approve')
  const reject = document.querySelector('#team-reject')
  const labels = {Published:'待指派',Assigned:'待评审',Approved:'已通过',Rejected:'已退回',Revoked:'撤权失效'}
  let current

  /** 只在原生操作期间阻止切换所选项目。 */
  function busy() {
    return !!current?.pending
  }

  /** 断开或发生错误后立即收起旧记录，取消所有旧版本对应的写入入口。 */
  function render() {
    const connected = !!current?.connected
    connect.hidden = connected
    refresh.hidden = leave.hidden = !connected
    const data = current?.data
    mode.textContent = connected ? (data ? data.workspace.member : '待重新核对') : '个人离线'
    source.textContent = local.textContent = remote.textContent = ''
    commit.textContent = ''
    commit.hidden = true
    history.replaceChildren()
    task.textContent = reviewer.value = material.textContent = ''
    decision.hidden = assignment.hidden = true
    view.hidden = !data
    if (!data) return
    const {origin,workspace} = data
    const head = workspace.entries[0]
    const author = workspace.role === 'Publisher'
    source.textContent = (author ? '发布人' : '评审人')+' · '+origin+' · 空间 '+workspace.space+' · 版本 #'+(head?.version ?? 0)
    local.textContent = data.local || '尚未发布正式需求'
    remote.textContent = head?.revision || '尚无分享记录'
    const matches = !!data.local && data.local === head?.revision
    publishGit.hidden = publish.hidden = !author || !data.local || matches
    if (head?.commit) {
      commit.hidden = false
      commit.textContent = '关联提交 '+head.commit+'\n指派或评审前将在本机核验。请先通过 Git 取得该提交。'
    }
    if (head) {
      task.textContent = '上次核对 · '+labels[head.kind]+' · 作者 '+head.author+(head.reviewer ? ' · 评审人 '+head.reviewer : '')
      assignment.hidden = !author || !matches || head.author !== workspace.member || !['Published','Assigned','Revoked'].includes(head.kind)
      decision.hidden = author || !matches || !data.material || head.kind !== 'Assigned' || head.reviewer !== workspace.member
      if (!decision.hidden) material.textContent = data.material
    }
    status.textContent = !data.local ? '请先在本机发布需求。' : !head ? '本次核对未上传需求。' :
      matches ? '本机和空间的需求摘要一致。' : '摘要不同，请先取得原文核对并合并。'
    for (const entry of workspace.entries) {
      const row = document.createElement('li')
      row.textContent = '#'+entry.version+' · '+labels[entry.kind]+' · '+entry.member+(entry.reviewer ? ' · 评审人 '+entry.reviewer : '')+' · '+new Date(entry.at*1000).toLocaleString()+' · '+entry.revision+(entry.commit ? " · Git "+entry.commit : "")
      history.append(row)
    }
  }

  /** 只响应用户点击，错误后强制先刷新。迟到的响应不回填其他项目。 */
  async function request(event) {
    const owner = current
    if (!owner || busy()) return
    const target = event.currentTarget
    const action = {kind:target === connect ? 'Connect' : target === leave ? 'Leave' : 'Refresh'}
    if ([publish,publishGit,assign,approve,reject].includes(target)) {
      if (!owner.data?.local) return
      action.kind = target === publishGit ? 'PublishGit' : target === publish ? 'Publish' : 'Review'
      if (target === assign) action.decision = {kind:'Assign',reviewer:reviewer.value.trim()}
      if (target === approve || target === reject) action.decision = {kind:target === approve ? 'Approve' : 'Reject'}
      action.expected = owner.data.workspace.entries[0]?.version ?? 0
      action.revision = owner.data.local
    }
    owner.pending = true
    panel.inert = true
    status.textContent = '正在处理团队操作…'
    try {
      const data = await invoke('team_sync',{selection:owner.selection,action})
      if (owner !== current) return
      owner.data = data
      owner.connected = !!data
      status.textContent = ''
      render()
    } catch (error) {
      if (owner !== current) return
      owner.data = null
      render()
      status.textContent = typeof error === 'string' ? error : '服务暂不可用，请重新核对。本机内容已保留。'
    } finally {
      owner.pending = false
      if (owner === current) panel.inert = false
    }
  }

  /** 选择新目录仅清空内存投影，不查找或复用上个项目的空间。 */
  function select(selection) {
    current = selection == null ? null : {selection}
    panel.hidden = !current
    panel.open = panel.inert = false
    status.textContent = ''
    render()
  }
  for (const button of [connect,refresh,publish,publishGit,leave,assign,approve,reject]) button.addEventListener('click',request)
  return {select,busy}
}
