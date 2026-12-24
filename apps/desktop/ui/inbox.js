/**
 * 首页待办只读本机快照。页面将宿主返回的任务映射到已注册入口，不转交审批权。
 * @param {Function} invoke 当前窗口的原生桥。
 * @returns {object} 项目选择通知和团队核对后的失效通知。
 */
function initializeInbox(invoke) {
  const panel = document.getElementById('inbox')
  const refresh = document.getElementById('inbox-refresh')
  const status = document.getElementById('inbox-status')
  const content = document.getElementById('inbox-content')
  const local = document.getElementById('inbox-local')
  const team = document.getElementById('inbox-team')
  const review = document.getElementById('inbox-review')
  const center = document.getElementById('inbox-center')
  const discuss = document.getElementById('inbox-discuss')
  const edit = document.getElementById('inbox-edit')
  const stages = {Requirements:'需求',Design:'设计',Implementation:'编码',Test:'测试'}
  const labels = {Assign:'请选择评审人',Review:'有需求待你评审',Discuss:'评审人已留言，请查看意见',Material:'本机需求与修订不一致或无法读取，请先核对',Revise:'需求已退回，请修改后重新分享'}
  let current

  /** 清除旧任务，防止用户在项目切换或读取失败时继续使用旧入口。 */
  function clear() {
    content.hidden = review.hidden = center.hidden = discuss.hidden = edit.hidden = true
    local.textContent = team.textContent = status.textContent = ''
  }

  /** 用真实检查结果和上次手动核对的事件号分别标示两种来源。 */
  function render(data) {
    const progress = data.local
    const check = progress?.review?.Check
    if (progress) {
      const prefix = '运行 #'+progress.run+' · '+stages[progress.stage]+' · '
      const states = {Inactive:'已暂停，请核对是否恢复',Interrupted:'操作未结算，请核对运行',Unavailable:'检查点暂不可读'}
      local.textContent = prefix+(check ? check.action+(check.issues ? ' · '+check.issues+' 项阻塞' : ' · 待核对') : states[progress.review])
      review.hidden = !check
      center.hidden = !!check
    } else local.textContent = '暂无本机待办'
    const checked = data.team.Checked
    if (checked) {
      team.textContent = '上次核对 #'+checked.version+' · '+(labels[checked.task] ?? '暂无分配给我的任务')
      edit.hidden = checked.task !== 'Revise'
      discuss.hidden = !checked.task
    } else {
      team.textContent = data.team === 'Offline' ? '个人离线 · 未连接团队空间' : '上次操作未完成核对，请手动刷新团队空间'
      discuss.hidden = data.team === 'Offline'
    }
    status.textContent = '刷新只读本机。团队动态请在团队空间重新核对。'
    content.hidden = false
  }

  /** 每次刷新替换读请求标识，确保迟到结果无法恢复已失效的任务。 */
  async function load() {
    clear()
    if (!current || !panel.open || document.getElementById('home').hidden) return
    const owner = current = {selection:current.selection}
    refresh.disabled = true
    status.textContent = '正在核对本机待办…'
    try {
      const data = await invoke('inbox',{selection:owner.selection})
      if (current === owner) render(data)
    } catch (error) {
      if (current === owner) status.textContent = typeof error === 'string' ? error : '无法读取待办，请稍后刷新。'
    } finally {
      if (current === owner) refresh.disabled = false
    }
  }

  /** 在导航处理完可见性后查询，收起面板或离开首页时丢弃在途结果。 */
  function changed() {
    if (current) current = {selection:current.selection}
    refresh.disabled = false
    queueMicrotask(load)
  }

  /** 更换目录后主动收起，首屏展示不争用项目读锁。 */
  function select(selection) {
    current = selection == null ? null : {selection}
    panel.hidden = !current
    panel.open = refresh.disabled = false
    clear()
  }
  panel.addEventListener('toggle',changed)
  refresh.addEventListener('click',load)
  window.addEventListener('hashchange',changed)
  return {select,changed}
}
