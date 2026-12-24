/**
 * 运行中心和回放共享只读格式化逻辑。所有输出只能用 textContent 或文本节点呈现。
 * @param {Array<object>} files 从 Rust 返回的有序产物修订。
 * @returns {string} 不截断名称及摘要，便于复制后逐字核对。
 */
function describeArtifacts(files) {
  return files.map(file => file.name + ' · ' + file.bytes + ' 字节\n' + file.revision).join('\n\n')
}

/**
 * 仅显示同一帧中已经提交的身份与证据。旧记录保留原摘要，不猜测操作者。
 * @param {object|null} audit 对应事件的审计对象。
 * @returns {string} 原阶段和实际动作，区分评审意见与本机批准。
 */
function describeAudit(audit) {
  if (!audit) return '旧版记录 · 操作者未知'
  const {actor, action, scope, stage} = audit
  const roles = {General:'通用',Analyst:'需求分析',Architect:'架构设计',Developer:'开发',Tester:'测试'}
  const stages = {Requirements:'需求',Design:'设计',Implementation:'编码',Test:'测试'}
  const actions = {Control:'运行控制', Knowledge:'应用知识', Guidance:'人工指引', Dispatch:'授权派发',
    Review:action.accept?'通过附加评审':'附加评审要求修改', Settlement:'任务结算', Interrupted:'中断恢复', Publication:'发布文件', Decision:action.accept?'批准':'退回'}
  const who = actor.kind === 'Local' ? '本机用户 ' + actor.id :
    actor.kind === 'Agent' ? [actor.provider,roles[actor.role],actor.reviewing?'独立评审':'作者'].join(' · ') : 'Rust 运行服务'
  return [
    stages[stage] + '阶段 · ' + actions[action.kind] + ' · ' + who,
    '项目 ' + scope.project + ' · 冻结模板 v' + scope.template,
    action.question && '评审问题 · ' + action.question,
    action.revision && '输入修订 · ' + action.revision,
    action.files && describeArtifacts(action.files)
  ].filter(Boolean).join('\n')
}
