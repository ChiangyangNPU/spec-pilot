/**
 * 缺陷状态的只读呈现和本机演练。演练与真实项目使用不同的命令和容器。
 */

/**
 * 把 Rust 计算的调度状态翻译成行动提示，页面不计算剩余预算。
 * @param {object} state 当前修复投影。
 * @returns {string} 用户可读的原因。
 */
function repairLabel(state) {
  const labels = {
    Ready: '可准备下一轮修复',
    Pending: '等待补齐证据或补跑',
    Paused: state.oscillating ? '评审确认趋势波动，等待新指引' : '连续两轮根因相同，等待新指引',
    Tripped: '已熔断，等待新指引',
    Closed: '回归通过，缺陷已关闭'
  }
  return '失败 ' + state.failures + ' 轮 · ' + (labels[state.phase] ?? '状态未知')
}

/**
 * 使用临时投影展示每一轮的决定。不会调用项目操作。
 * @param {Function|undefined} invoke 桌面桥。
 */
function initializeRepairPreview(invoke) {
  if (!invoke) return
  const panel = document.querySelector('#repair-preview')
  const list = panel.querySelector('ol')
  const buttons = panel.querySelectorAll('button')

  /**
   * 只从固定选项读取场景名，异步返回后按顺序呈现。
   * @param {MouseEvent} event 场景按钮。
   */
  async function replay(event) {
    for (const button of buttons) button.disabled = true
    list.replaceChildren()
    try {
      const states = await invoke('preview_repair', {scenario: event.currentTarget.dataset.scenario})
      for (const [index, state] of states.entries()) {
        const row = document.createElement('li')
        row.textContent = (index ? '第 ' + index + ' 轮' : '首次发现') + ' · ' + repairLabel(state)
        list.append(row)
      }
    } catch {
      list.textContent = '演练未完成，请重试。'
    } finally {
      for (const button of buttons) button.disabled = false
    }
  }
  for (const button of buttons) button.addEventListener('click', replay)
  panel.hidden = false
}

/**
 * 渲染真实的活动缺陷组。只在暂停或熔断时收集明确的新指引。
 * @param {HTMLElement} container 当前项目专属的活动记录区。
 * @param {Array} groups Rust 重放后的活动缺陷组。
 * @param {Function} send 提交绑定运行和版本的指导语。
 */
function renderRepairs(container, groups, send) {
  container.replaceChildren()
  for (const group of groups) {
    const section = document.createElement('div')
    const state = group.state
    const title = document.createElement('strong')
    title.textContent = '运行 ' + group.run + ' · 周期 ' + state.cycle + ' · ' + repairLabel(state)
    const records = document.createElement('p')
    records.textContent = [...group.rounds, '仍失败的用例 ' + (state.failed.join('、') || '暂无') + ' · 未判定 ' + state.unresolved].join('\n')
    section.append(title, records)
    if (['Paused', 'Tripped'].includes(state.phase)) {
      const text = document.createElement('textarea')
      text.maxLength = 256
      text.placeholder = '新指引只保存在本机，请勿填写密钥'
      text.setAttribute('aria-label', '运行 ' + group.run + ' 的新指引')
      const submit = document.createElement('button')
      submit.type = 'button'
      submit.textContent = '保存指引并开启新周期'
      submit.disabled = true
      /** 不允许空输入。服务端还会检查版本和重复指引。 */
      function validate() {
        submit.disabled = !text.value.trim()
      }
      /** 指导语不能携带通过状态或重置计数。 */
      async function guide() {
        if (submit.disabled) return
        submit.disabled = text.disabled = true
        await send({run: group.run, expected: state.version, command: crypto.randomUUID(), text: text.value.trim()})
        text.disabled = false
        validate()
      }
      text.addEventListener('input', validate)
      submit.addEventListener('click', guide)
      section.append(text, submit)
    }
    container.append(section)
  }
}
