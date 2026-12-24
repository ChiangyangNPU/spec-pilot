/**
 * 只展示本轮原生调试记录。操作仅释放指定暂停，不提供指令、内容或授权。
 * @param {Function} bridge 当前窗口的桌面命令桥。
 * @param {object} activity 可返回执行页面的全局任务提示。
 * @returns {object} 冻结计划绑定、启动、接收增量与终态清理入口。
 */
function initializeDebugger(bridge,activity) {
  const enable = document.querySelector('#debug-enable')
  const options = document.querySelector('#debug-options')
  const points = document.querySelector('#debug-points')
  const panel = document.querySelector('#debug-inspector')
  const status = document.querySelector('#debug-status')
  const step = document.querySelector('#debug-step')
  const resume = document.querySelector('#debug-continue')
  const picker = document.querySelector('#debug-node')
  const input = document.querySelector('#debug-input')
  const output = document.querySelector('#debug-output')
  const records = new Map()
  let scope
  let current
  let waiting

  /** 节点内容按纯文本显示。浏览历史不会更换当前暂停位置。 */
  function display() {
    const record = records.get(picker.value)
    input.textContent = record?.input || '无新输入'
    output.textContent = record?.output || '尚无输出'
  }

  /** 仅回收本窗口的临时正文与票据，无需更改项目库。 */
  function clear() {
    records.clear()
    picker.replaceChildren()
    current = waiting = null
    status.textContent = input.textContent = output.textContent = ''
    step.disabled = resume.disabled = panel.hidden = true
  }

  /** 冻结修订变化或离开项目时丢弃断点。结算时保留刚完成的输出供核对。 */
  function configure(data,settling) {
    const paths = [...(data?.route?.batches ?? []).flatMap(batch => batch.nodes),'Execute']
    const key = data && JSON.stringify([data.run,data.revision,data.template,paths])
    if (!data || key !== scope) {
      scope = key
      if (!settling) clear()
      options.hidden = true
      enable.checked = false
      points.replaceChildren()
      if (!data) return
      for (const id of paths) {
        const label = document.createElement('label')
        const box = document.createElement('input')
        box.type = 'checkbox'
        box.value = id
        label.append(box,' '+id)
        points.append(label)
      }
    }
  }

  /** 普通执行清除先前预览，启用时只传所选路径，空集合也会暂停首步。 */
  function begin(attempt) {
    clear()
    if (!enable.checked) return null
    current = attempt
    return {points:[...points.querySelectorAll(':checked')].map(box => box.value)}
  }

  /** 分离调试事件与通用日志，返回真表示专属消息已消费。 */
  function receive(message) {
    const debug = message.Inspect || message.Result
    if (!current) return !!debug
    const values = debug || message.Detail || message.State
    if (!values) return false
    const [id,text,pause] = values
    if (!debug && !records.has(id)) return false
    if (!records.has(id)) {
      records.set(id,{})
      picker.add(new Option(id,id))
    }
    const row = records.get(id)
    panel.hidden = false
    if (message.Inspect) {
      row.input = text
      picker.value = id
      if (pause != null) {
        waiting = {pause}
        step.disabled = resume.disabled = false
        status.textContent = '已暂停 · '+id
        activity.show('调试暂停')
        if (location.hash === '#pipeline') step.focus()
      }
    } else if (message.Result) {
      row.output = text
    } else if (message.Detail && pause) {
      row.output = pause
    } else if (message.State && text === 'Reused') {
      row.input = '已复核并复用本机断点'
    } else if (message.State && !row.output && ['Blocked','Cancelled','Failed'].includes(text)) {
      row.output = {Blocked:'未执行',Cancelled:'已取消',Failed:'执行失败'}[text]
    }
    display()
    return !!debug
  }

  /** 一次性暂停控制。旧响应不可覆盖新暂停，通讯异常允许在同一暂停上重试。 */
  async function proceed(event) {
    const ticket = waiting
    if (!ticket || current?.id == null || step.disabled) return
    step.disabled = resume.disabled = true
    try {
      const ok = await bridge('debug_resume',{run:current.id,pause:ticket.pause,step:event.currentTarget === step})
      if (waiting !== ticket) return
      waiting = null
      status.textContent = ok ? '继续执行中' : '暂停已失效，等待执行结果。'
      activity.show('调试中')
    } catch {
      if (waiting !== ticket) return
      status.textContent = '控制未确认，可重试或取消本轮。'
      step.disabled = resume.disabled = false
    }
  }

  /** 清除控制权，保留可见结果，选择其他项目或新一轮启动时销毁。 */
  function finish() {
    if (!current) return
    current = waiting = null
    step.disabled = resume.disabled = true
    status.textContent = '本轮已结束'
  }

  /** 未授权调试时隐藏断点表，普通运行不会发送断点。 */
  enable.addEventListener('change',function toggle() { options.hidden = !enable.checked })
  picker.addEventListener('change',display)
  step.addEventListener('click',proceed)
  resume.addEventListener('click',proceed)
  return {configure,begin,receive,finish}
}
