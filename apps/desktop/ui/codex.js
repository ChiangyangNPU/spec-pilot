/**
 * 所选执行器的单次检查。使用独立业务命令，不从表单读取路径、密钥或任意提示词。
 * @param {Function|undefined} invoke 桌面命令桥。
 */
function initializeCodex(invoke) {
  if (!invoke) return
  const panel = document.querySelector('#codex-check')
  const status = panel.querySelector('[role=status]')
  const stop = panel.querySelector('#stop-codex')
  const buttons = panel.querySelectorAll('[data-model]')
  const provider = panel.querySelector('#check-provider')
  /** 防止旧版本信息被误认为新选项的结果。 */
  provider.addEventListener('change', function resetCheck() { status.textContent = '请重新检查所选执行器。' })
  let current = null

  /**
   * 通过按钮决定授权种类，只有原生端确认后才出现取消入口。
   * @param {MouseEvent} event 用户点击的检查按钮。
   * @returns {Promise<void>} 返回时释放独占状态。
   */
  async function start(event) {
    if (current) return
    const model = event.currentTarget.dataset.model === 'yes'
    const request = {id: null}
    provider.disabled = true
    current = request
    for (const button of buttons) button.disabled = true
    status.textContent = '请在系统对话框中核对程序和权限。'
    try {
      const onStarted = new window.__TAURI__.core.Channel()
      /** 旧任务的迟到消息不能替换当前编号。 */
      onStarted.onmessage = function started(id) {
        if (current !== request || request.id !== null) return
        request.id = id
        stop.hidden = stop.disabled = false
        status.textContent = model ? '等待固定消息的回复…' : '正在检查本机程序…'
      }
      const result = await invoke('check_codex', {provider: provider.value, model, onStarted})
      const verdict = model ? (result.output ? '固定回复已核对' : '回复与预期不符') : '本机检查通过'
      status.textContent = result.status === 'Completed' ? provider.selectedOptions[0].textContent + ' ' + result.version + ' · ' + verdict
        : result.status === 'Cancelled' ? '已取消' : '未完成检查，请核对权限或服务状态。'
    } catch (error) {
      status.textContent = typeof error === 'string' ? error : '执行器检查中断。'
    } finally {
      provider.disabled = false
      current = null
      stop.hidden = true
      for (const button of buttons) button.disabled = false
    }
  }

  /** 发送取消意图，等待执行器报告最终结果。 */
  async function cancel() {
    const request = current
    if (request?.id == null || stop.disabled) return
    stop.disabled = true
    try {
      await invoke('cancel_codex', {id: request.id})
    } catch {
      if (current === request) {
        status.textContent = '取消请求失败，可重试。'
        stop.disabled = false
      }
    }
  }
  for (const button of buttons) button.addEventListener('click', start)
  stop.addEventListener('click', cancel)
  panel.hidden = false
}
