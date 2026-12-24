/**
 * 项目首页只展示原生清单。所有工作台页面接收同一份选择，目录和项目正文不进入偏好。
 * @param {Function|undefined} bridge 原生桥，缺失时禁用目录操作。
 * @returns {Function} 切换选择时重绘首页的函数。
 */
function initializeHome(bridge) {
  const open = document.querySelector('#home-open')
  const summary = document.querySelector('#home-summary')
  const list = document.querySelector('#home-files')
  const name = document.querySelector('#home-name')
  const path = document.querySelector('#home-path')
  const hint = document.querySelector('#home-status')
  const context = document.querySelector('#context')
  open.disabled = !bridge
  if (!bridge) hint.textContent = '请在桌面应用中打开本机项目。'

  /**
   * 显示本次选择快照，清除时同步移除路径与文件。文件存在性不代表验证结果。
   * @param {object|null} snapshot 选择器的扁平结果或未选择状态。
   */
  return function display(snapshot) {
    const root = snapshot?.root
    context.textContent = root?.split(/[\\/]/).filter(Boolean).at(-1) || root || '尚未打开项目'
    context.title = root || ''
    name.textContent = snapshot ? context.textContent : '打开你的研发项目'
    path.textContent = root || '选择一个本机目录，查看阶段文档和项目约束。新项目可以从空目录开始。'
    open.textContent = snapshot ? '切换项目' : '打开项目'
    summary.hidden = document.querySelector('#home-current').hidden = !snapshot
    document.querySelector('#home-links').hidden = !snapshot
    document.querySelector('#home').classList.toggle('has-project',!!snapshot)
    document.querySelector('#home-welcome').hidden = !!snapshot
    list.replaceChildren()
    if (!snapshot) return
    const {documents, missing, guidance, buildFiles, skipped} = snapshot
    document.querySelector('#home-total').textContent = documents.length + ' / ' + (documents.length + missing.length)
    document.querySelector('#home-meta').textContent = [...guidance, ...buildFiles].join(' · ') || '未发现常见约束或构建入口'
    document.querySelector('#home-action').textContent = skipped.length ? '有文件未能读取，请在预检中核对。' :
      missing.length ? '还有 ' + missing.length + ' 份文档待补充。' : '文档已齐，可在预检中核对内容与证据。'
    for (const file of [...documents, ...missing].sort()) {
      const item = document.createElement('li')
      const badge = document.createElement('span')
      badge.textContent = documents.includes(file) ? '已发现' : '未确认'
      if (documents.includes(file)) badge.className = 'found'
      item.append(file, badge)
      list.append(item)
    }
  }
}
