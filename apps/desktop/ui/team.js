/**
 * 独立的可选团队空间。进入页面、选择项目和编辑需求均不会自动访问网络。
 * @param {Function} invoke 只传选择代次和用户动作的宿主桥。
 * @param {Function} changed 团队操作完成后刷新已打开的本机待办。
 * @returns {object} 项目切换通知与忙状态查询。
 */
function initializeTeam(invoke,changed) {
  const panel = document.querySelector('#team-panel')
  const shelf = document.querySelector('#team-bookmarks')
  const members = document.querySelector('#team-members')
  const candidates = document.querySelector('#team-candidates')
  const name = document.querySelector('#team-name')
  const list = document.querySelector('#team-list')
  const save = document.querySelector('#team-save')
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
  const discussion = document.querySelector('#team-discussion')
  const comments = document.querySelector('#team-comments')
  const compose = document.querySelector('#team-compose')
  const note = document.querySelector('#team-note')
  const position = document.querySelector('#team-target')
  const bytes = document.querySelector('#team-bytes')
  const send = document.querySelector('#team-send')
  const issue = document.querySelector('#team-issue')
  const issues = document.querySelector('#team-issues')
  const blocked = document.querySelector('#team-blocked')
  const reset = document.querySelector('#team-reset')
  const context = document.querySelector('#team-context')
  const resubmit = document.querySelector('#team-resubmit')
  let citation
  const labels = {Published:'待指派',Assigned:'待评审',Approved:'已通过',Rejected:'已退回',Revoked:'撤权失效'}
  let current

  /** 重连与删除仅传本机编号，已有连接需先显式断开。 */
  function renderShelf() {
    shelf.replaceChildren()
    shelf.hidden = !current?.bookmarks
    if (shelf.hidden) return
    shelf.textContent = current.bookmarks.length ? '重连需重新选择对应文件并确认。' : '本项目还没有书签。'
    for (const item of current.bookmarks) {
      const row = document.createElement('div')
      row.className = 'tools'
      const label = document.createElement('small')
      label.textContent = [item.name,item.member,item.origin,item.space].filter(Boolean).join(' · ')
      const reconnect = document.createElement('button')
      reconnect.textContent = '重连'
      reconnect.hidden = !!current.connected
      reconnect.dataset.bookmark = item.id
      reconnect.addEventListener('click',request)
      const remove = document.createElement('button')
      remove.textContent = '移除书签'
      remove.dataset.bookmark = item.id
      remove.addEventListener('click',bookmarks)
      row.append(label,reconnect,remove)
      shelf.append(row)
    }
  }

  /** 只操作当前本机项目，过期响应不回填，错误不影响当前服务连接。 */
  async function bookmarks(event) {
    const owner = current
    if (!owner || busy()) return
    const button = event.currentTarget
    const action = button === list ? {kind:'List'} : button === save ? {kind:'Save'} : {kind:'Remove',id:Number(button.dataset.bookmark)}
    owner.pending = panel.inert = true
    try {
      owner.bookmarks = await invoke('team_bookmarks',{selection:owner.selection,action})
      if (owner !== current) return
      renderShelf()
      status.textContent = action.kind === 'Save' ? '书签已保存，凭证仍由你保管。' : ''
    } catch (error) {
      if (owner === current) status.textContent = typeof error === 'string' ? error : '书签操作失败。'
    } finally {
      owner.pending = false
      if (owner === current) panel.inert = false
    }
  }
  for (const button of [list,save]) button.addEventListener('click',bookmarks)

  /** 按认证快照展示名单，仅为有效评审人提供快捷输入。 */
  function renderDirectory(workspace) {
    members.replaceChildren()
    candidates.replaceChildren()
    name.textContent = workspace?.directory?.name || workspace?.space || ''
    for (const item of workspace?.directory?.members ?? []) {
      const row = document.createElement('li')
      const review = item.role === 'Reviewer'
      row.textContent = item.name+' · '+(review ? '评审人' : '发布人')+(item.active ? '' : ' · 已停用')
      members.append(row)
      if (review && item.active) candidates.append(new Option(item.name,item.name))
    }
    if (workspace?.directory?.more) members.append('仅显示前 80 名，可手动填写评审人账号。')
  }

  /** 只在原生操作期间阻止切换所选项目。 */
  function busy() {
    return !!current?.pending
  }

  /** 按实际 UTF-8 字节反馈剩余容量。评论可换行分段，与任务共用单份文本上限，服务端复核长度和控制符。 */
  function countBytes() {
    const size = new TextEncoder().encode(note.value.trim()).length
    bytes.textContent = size+' / 262144 字节'
    issue.disabled = send.disabled = size === 0 || size > 262144
  }

  /** 引用锁定目标，取消后允许改选条目。所有标签均作为纯文本呈现。 */
  function quote(item) {
    citation = item
    position.disabled = !!item
    reset.hidden = !item
    issue.hidden = !!item || current?.data?.workspace.role !== 'Reviewer'
    send.textContent = item ? '发送回复' : '发送评论'
    context.textContent = item ? '回复 #'+item.id+' · '+item.member+' · '+item.note.text : ''
    if (item) position.value = item.note.target ?? ''
  }

  /** 保留已输入的文字，取消引用只释放位置绑定。 */
  function cancelQuote() {
    quote(null)
    note.focus()
  }
  reset.addEventListener('click',cancelQuote)

  /** 只对当前发布的根意见提供操作，解决权归当前评审人。 */
  function threadActions(row,item,workspace,resolved) {
    if (compose.hidden || item.parent || item.publication !== workspace.publication) return
    const reply = document.createElement('button')
    reply.textContent = '回复'
    /** 编辑器指向被引用的原文，发送仍需原生确认。 */
    reply.onclick = function selectRoot() {
      quote(item)
      note.focus()
    }
    row.append(reply)
    if (resolved == null || workspace.role !== 'Reviewer') return
    const toggle = document.createElement('button')
    toggle.textContent = resolved ? '重开问题' : '标记解决'
    toggle.dataset.resolve = item.id
    toggle.dataset.resolved = String(!resolved)
    toggle.onclick = request
    row.append(toggle)
  }

  /** 保留同一次指派中尚未发出的意见。换项目、退出或更换任务时销毁。 */
  function renderDiscussion(data) {
    const workspace = data?.workspace
    const head = workspace?.entries[0]
    const items = workspace?.comments ?? []
    const roots = workspace?.issues ?? []
    const count = roots.filter(item => !item.resolved).length
    issues.replaceChildren()
    blocked.textContent = count ? count+' 个阻塞问题待解决，解决后才能通过。' : ''
    approve.disabled = count > 0
    discussion.hidden = !items.length && !roots.length && !data?.targets
    compose.hidden = !data?.targets
    position.replaceChildren(new Option('整份需求',''))
    note.value = ''
    comments.replaceChildren()
    if (current && data && current.draft?.version !== head?.version) current.draft = null
    if (data?.targets) {
      for (const id of data.targets) position.add(new Option(id,id))
      if (current.draft) {
        note.value = current.draft.text
        position.value = current.draft.target
      }
    }
    quote(data?.targets ? current.draft?.citation : null)
    countBytes()
    for (const {root,resolved} of roots) {
      const row = document.createElement('li')
      row.textContent = (resolved ? '已解决' : '待解决')+' #'+root.id+' · '+root.member+' · '+(root.note.target || '整份需求')+' · '+root.note.text+' '
      threadActions(row,root,workspace,resolved)
      issues.append(row)
    }
    for (const item of items) {
      const row = document.createElement('li')
      const meta = document.createElement('small')
      const message = document.createElement('p')
      meta.textContent = (item.publication === workspace.publication ? '当前' : '历史')+'发布 #'+item.publication+' · '+(item.note.target || '整份需求')+' · '+item.member+' · '+new Date(item.at*1000).toLocaleString()
      meta.textContent += ' · #'+item.id+(item.parent ? ' → #'+item.parent : '')+(item.kind === 'Issue' ? ' · 阻塞问题' : '')
      message.textContent = item.note.text
      row.append(meta,message)
      if (item.kind !== 'Issue') threadActions(row,item,workspace)
      comments.append(row)
    }
  }
  note.addEventListener('input',countBytes)

  /** 断开或发生错误后立即收起旧记录，取消所有旧版本对应的写入入口。 */
  function render() {
    const connected = !!current?.connected
    connect.hidden = connected
    refresh.hidden = leave.hidden = !connected
    const data = current?.data
    mode.textContent = connected ? (data ? data.workspace.member : '待重新核对') : '个人离线'
    document.querySelector('#home-team').textContent = data ? (data.workspace.directory?.name || '已连接')+' · '+data.workspace.member : mode.textContent
    document.querySelector('#team-access h2').textContent = connected ? '当前连接' : '连接自托管项目'
    document.querySelector('#team-access p').hidden = connected
    source.textContent = local.textContent = remote.textContent = ''
    commit.textContent = ''
    commit.hidden = true
    history.replaceChildren()
    task.textContent = reviewer.value = material.textContent = ''
    resubmit.hidden = decision.hidden = assignment.hidden = true
    resubmit.textContent = '提交返修'
    renderShelf()
    renderDirectory(data?.workspace)
    renderDiscussion(data)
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
      resubmit.hidden = !author || !data.local || matches || head.kind !== 'Rejected' || head.author !== workspace.member
      if (!resubmit.hidden) resubmit.textContent = (head.commit ? '关联 Git 并' : '')+'提交返修给 '+head.reviewer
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
    if (target.dataset.bookmark) {
      action.kind = 'Reconnect'
      action.id = Number(target.dataset.bookmark)
    }
    if (!compose.hidden && owner.data) {
      owner.draft = {version:owner.data.workspace.entries[0].version,text:note.value,target:position.value,citation}
    }
    if (target.dataset.resolve || [publish,publishGit,resubmit,assign,approve,reject,send,issue].includes(target)) {
      if (!owner.data?.local) return
      action.kind = target === publishGit ? 'PublishGit' : target === publish ? 'Publish' : 'Review'
      if (target === resubmit) {
        action.kind = 'Resubmit'
        action.reviewer = owner.data.workspace.entries[0].reviewer
      }
      if (target === send || target === issue) {
        const draft = {target:position.value || null,text:note.value.trim()}
        if (citation || target === issue) {
          action.kind = 'Discuss'
          action.change = citation ? {kind:'Reply',parent:citation.id,note:draft} : {kind:'Issue',note:draft}
        } else {
          action.kind = 'Comment'
          action.note = draft
        }
      }
      if (target.dataset.resolve) {
        action.kind = 'Discuss'
        action.change = {kind:'Resolve',parent:Number(target.dataset.resolve),resolved:target.dataset.resolved === 'true'}
      }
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
      if (!data || target === send || target === issue) owner.draft = null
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
      if (owner === current) {
        panel.inert = false
        changed()
      }
    }
  }

  /** 选择新目录仅清空内存投影，不查找或复用上个项目的空间。 */
  function select(selection) {
    current = selection == null ? null : {selection}
    panel.hidden = !current
    document.querySelector('#team-empty').hidden = !!current
    panel.inert = false
    status.textContent = ''
    render()
  }
  for (const button of [connect,refresh,publish,publishGit,leave,assign,approve,reject,send,issue,resubmit]) button.addEventListener('click',request)
  return {select,busy}
}
