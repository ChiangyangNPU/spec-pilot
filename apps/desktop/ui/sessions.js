/**
 * 维护最近项目列表。只传原生记录号，显示路径不构成文件授权。
 * @param {Function} bridge 应用级命令。
 * @param {Function} choose 已包含草稿检查的项目选择入口。
 * @returns {Function} 手动打开或重新选择后刷新排序。
 */
function initializeRecents(bridge, choose) {
  const panel = document.querySelector('#recents')
  const list = document.querySelector('#recent-list')
  const status = document.querySelector('#recent-status')
  let generation = 0

  /** 只应用最后一次读取，删除后不保留过期编号。 */
  async function refresh(remove = null) {
    const id = ++generation
    panel.inert = true
    try {
      const items = await bridge('recent_projects',{remove})
      if (id !== generation) return
      list.replaceChildren()
      for (const item of items) {
        const row = document.createElement('div')
        const open = document.createElement('button')
        const forget = document.createElement('button')
        open.textContent = item.path
        forget.textContent = '移除'
        /** 打开前由原生端再次确认目录和权限。 */
        open.addEventListener('click', function reopen() { choose(item.id) })
        /** 只移除列表行，当前项目保持打开。 */
        forget.addEventListener('click', function removeRecent() { refresh(item.id) })
        row.append(open,forget)
        list.append(row)
      }
      status.textContent = items.length ? '' : '暂无最近项目。'
      panel.hidden = !items.length
    } catch {
      if (id !== generation) return
      panel.hidden = false
      status.textContent = '最近项目记录不可用，仍可通过目录选择器打开。'
    } finally {
      if (id === generation) panel.inert = false
    }
  }
  /** 刷新按钮不携带删除编号。 */
  document.querySelector('#recent-refresh').addEventListener('click', function reload() { refresh() })
  refresh()
  return refresh
}

/**
 * 仅在用户展开历史后读取记录。已保存的明文与模型调用、工作流审批完全分离。
 * @param {Function} bridge 项目命令。
 * @param {Function} capture 从当前编辑器或最近成功交接提取明文副本。
 * @param {Function} restore 更新本地编辑器，不发送任务。
 * @returns {object} 接收项目、阶段及研发版本的选择入口。
 */
function initializeSessions(bridge, capture, restore) {
  /** 获取会话面板的固定元素。 */
  function field(id) { return document.querySelector('#session-' + id) }
  const panel = document.querySelector('#sessions')
  const list = field('list')
  const events = field('events')
  const status = field('status')
  const content = field('content')
  let view
  let dispatching = false

  /** 外部任务和历史读取各自持有禁用状态，迟到历史不能解除发送锁。 */
  function lock(busy) {
    dispatching = busy
    panel.inert = busy || !!view?.busy
  }

  /** 只渲染已选记录的正文，知识仅展示版本号，避免读出停用文本。 */
  function display(data, id) {
    list.replaceChildren()
    events.replaceChildren()
    for (const row of data.items) {
      const button = document.createElement('button')
      button.dataset.id = row.id
      button.textContent = '运行 #' + row.run + ' · ' + new Date(row.at*1000).toLocaleString('zh-CN') + ' · ' + row.title
      button.setAttribute('aria-pressed',String(row.id === id))
      list.append(button)
    }
    for (const [seq,at,label] of data.events) {
      const event = document.createElement('li')
      event.textContent = '#' + seq + ' · ' + new Date(at).toLocaleString('zh-CN') + ' · ' + label
      events.append(event)
    }
    view.selected = id
    const preview = data.preview
    field('preview').hidden = !preview
    content.textContent = ''
    if (preview) {
      const {provider,target,job} = preview.context
      content.textContent = [provider + ' · ' + job.role + ' · ' + (target || '自由任务'), job.task,
        job.candidate && '作者候选\n' + job.candidate, job.feedback && '评审意见\n' + job.feedback,
        job.references?.length && '引用版本 · ' + job.references.map(r => r.seq).join('、')].filter(Boolean).join('\n\n')
      field('restore').textContent = preview.resume ? '恢复完整交接' : '仅恢复原任务'
    }
    return preview
  }

  /** 保存、查看、恢复与删除互斥。恢复前再次核对交接资格，拒绝迟到响应。 */
  async function request(event) {
    const current = view
    if (!current || current.busy || dispatching) return
    const button = event?.target.closest('button')
    if (event && !button) return
    const id = button?.id
    const expected = current.version
    let req = null
    let message = ''
    if (id === 'session-clear') {
      if (!await confirmAction('清空当前输入、知识选择、候选与预览？本机已保存副本仍保留。') || current !== view) return
      restore(null)
      field('preview').hidden = true
      content.textContent = status.textContent = ''
      current.selected = null
      return
    }
    if (id === 'session-save' || id === 'session-draft') {
      const context = capture(id === 'session-save')
      if (!context) {
        status.textContent = '请先填写任务或完成一次起草。'
        return
      }
      req = {kind:'Save',expected,context}
      message = '已保存明文副本。'
    } else if (id === 'session-remove') {
      if (!await confirmAction('移除此项目中的会话副本？运行审计记录不会被删除。')) return
      req = {kind:'Remove',id:current.selected}
      message = '已移除副本。'
    } else if (id === 'session-restore') {
      if (!await confirmAction('用所选会话替换当前输入和候选？不会调用模型，失效的交接只恢复原任务。')) return
      req = {kind:'Read',id:current.selected}
    } else if (button?.dataset.id) {
      req = {kind:'Read',id:Number(button.dataset.id)}
    }
    if (current !== view || current.busy || dispatching) return
    panel.inert = current.busy = true
    status.textContent = '正在核对本地记录…'
    try {
      const data = await bridge('sessions',{selection:current.selection,request:req})
      if (view !== current || dispatching) return
      const preview = display(data,req?.kind === 'Read' ? req.id : null)
      if (preview && id === 'session-restore') {
        restore(preview)
        message = preview.resume ? '交接已恢复，未发送。' : '已恢复输入，请重新核对知识引用。'
      }
      status.textContent = message || (data.items.length ? '已保存 ' + data.items.length + ' / 100' : '暂无已保存的任务。')
    } catch (error) {
      if (view === current) status.textContent = typeof error === 'string' ? error : '历史暂不可用，请刷新。'
    } finally {
      if (view === current) {
        current.busy = false
        panel.inert = dispatching
      }
    }
  }

  /** 活动运行变化时清理历史投影，不能让旧窗口继续展示其他项目正文。 */
  function select(current) {
    if (view && view.selection === current.selection && view.version === current.version) return
    const changed = view?.selection !== current.selection
    view = current.selection == null ? null : {...current}
    panel.hidden = !view
    if (changed) panel.open = false
    panel.inert = dispatching
    field('draft').disabled = current.flow?.status !== 'Active'
    field('preview').hidden = true
    content.textContent = status.textContent = ''
    list.replaceChildren()
    events.replaceChildren()
    if (view && panel.open) request()
  }
  panel.addEventListener('click',request)
  /** 面板折叠时不自动抓取明文。 */
  panel.addEventListener('toggle',function opened() { if (panel.open) request() })
  return {select,lock}
}
