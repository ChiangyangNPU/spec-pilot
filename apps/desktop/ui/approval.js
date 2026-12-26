/**
 * 每次进入重新读取检查点。审批只发送意见和版本，禁止用隐藏状态代签。
 * @param {Function} bridge 原生调用。
 * @returns {Function} 项目切换时清除全部材料。
 */
function initializeApproval(bridge) {
  const panel = document.querySelector('#review-body')
  const status = document.querySelector('#review-status')
  const title = document.querySelector('#review-title')
  const revision = document.querySelector('#review-version')
  const evidence = document.querySelector('#review-evidence')
  const identity = document.querySelector('#review-identity')
  const count = document.querySelector('#review-count')
  const files = document.querySelector('#review-files')
  const material = document.querySelector('#review-material')
  const issues = document.querySelector('#review-issues')
  const note = document.querySelector('#review-note')
  const question = document.querySelector('#review-question')
  const revise = document.querySelector('#revise-review')
  const accept = document.querySelector('#approve-stage')
  const reject = document.querySelector('#reject-stage')
  const refresh = document.querySelector('#review-refresh')
  const names = {Requirements: '需求确认', Design: '设计、任务与用例冻结', Implementation: '编码审查', Test: '交付验收'}
  let view

  /** 隐藏或换项目时移除整个审阅快照，避免旧正文和身份残留在 DOM 中。 */
  function clear() {
    title.textContent = note.value = revision.textContent = material.textContent = issues.textContent = ''
    identity.textContent = count.textContent = files.textContent = ''
    question.textContent = ''
    question.hidden = revise.hidden = true
    evidence.open = false
    panel.hidden = true
  }

  /** 显示宿主核对结论。退回允许在缺少文件时提出。 */
  function show(point) {
    panel.hidden = !point
    if (!point) {
      clear()
      status.textContent = '没有可处理的检查点，请在运行中心创建或恢复运行。'
      return
    }
    title.textContent = '运行 #' + point.run + ' · ' + names[point.stage]
    revision.textContent = '输入修订 · ' + point.revision
    count.textContent = '审阅范围 · ' + point.files.length + ' 份文件 · 冻结模板 v' + point.scope.template
    identity.textContent = '项目 ' + point.scope.project + '\n本机用户 ' + point.operator
    files.textContent = describeArtifacts(point.files)
    material.textContent = point.material
    issues.textContent = point.issues.slice(0, 40).join('\n')
    status.textContent = point.issues.length ? '有 ' + point.issues.length + ' 项待处理，最多显示前 40 项。' : '请逐项核对正式版与环境。审批意见将保存在本机。'
    accept.textContent = point.action
    question.hidden = revise.hidden = !point.review
    question.textContent = point.review ? '附加评审 · ' + point.review + '\n通过后仍需单独确认阶段决定。' : ''
    if (point.stage === 'Test' && !point.review && !point.issues.length) status.textContent = '确认后将把八份文档和源码原文保存在本机项目库，请核对验收范围。'
    revise.disabled = reject.disabled = false
    accept.disabled = point.issues.length > 0
  }

  /** 用当前所见版本提交一次，刷新失败不允许点击旧批准，但保留意见。 */
  async function review(event) {
    const current = view
    if (!current || current.busy) return
    const target = event?.currentTarget
    const voting = target === accept || target === reject || target === revise
    if (voting && !note.value.trim()) {
      status.textContent = '请先填写审阅意见。'
      note.focus()
      return
    }
    const seen = current.point
    const opinion = note.value.trim()
    // maxlength 按字符计数，汉字占三个字节，提交前再按宿主的字节预算核对一次。
    if (voting && new TextEncoder().encode(opinion).length > 262144) {
      status.textContent = '审阅意见超过 256 KiB，请精简后重试。'
      note.focus()
      return
    }
    if (voting) {
      if (!seen || !await confirmAction('确认执行「' + target.textContent + '」并记入当前运行？')) return
      // 原生确认期间可能发生切换或刷新。禁止把旧确认转交给新材料。
      if (current !== view || current.busy || current.point !== seen || target.disabled || opinion !== note.value.trim()) return
    }
    const vote = voting ? {command: crypto.randomUUID(), scope: seen.scope, expected: seen.version, revision: seen.revision, accept: target === accept, note: opinion} : null
    if (vote && seen.review && target !== reject) vote.review = seen.review
    current.busy = refresh.disabled = panel.inert = true
    status.textContent = '核对输入版本中…'
    try {
      const point = await bridge('checkpoint', {selection: current.selection, vote})
      if (view !== current) return
      if (vote || point?.version !== current.point?.version || point?.revision !== current.point?.revision) note.value = ''
      current.point = point
      show(point)
      if (vote) {
        document.querySelector('#refresh-flow').click()
        status.textContent = '已记录决定。' + (point ? status.textContent : '请在运行中心查看历史。')
      }
    } catch (error) {
      if (view !== current) return
      accept.disabled = revise.disabled = reject.disabled = true
      status.textContent = typeof error === 'string' ? error : '审批不可用，请刷新。'
    } finally {
      current.busy = false
      if (view === current) refresh.disabled = panel.inert = false
    }
  }

  /** 主动访问审批时读取正式文件。 */
  function enter() {
    if (location.hash === '#review') review()
  }
  for (const button of [accept, revise, reject, refresh]) button.addEventListener('click', review)
  window.addEventListener('hashchange', enter)
  /** 更换项目清除已读正文和未提交的意见。 */
  return function select(selection) {
    view = selection == null ? null : {selection}
    clear()
    panel.inert = false
    refresh.disabled = !view
    status.textContent = '请先打开项目并创建运行。'
    enter()
  }
}
