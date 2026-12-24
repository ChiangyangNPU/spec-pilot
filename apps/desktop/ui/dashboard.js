/** 项目首页的只读统计。所有统计口径由 Rust 产生，页面只处理图表、单位和导航。 */

/**
 * 按需绑定当前项目的统计视图，不轮询且不在项目刚打开时争用运行锁。
 * @param {Function} bridge 桌面已有项目命令桥。
 * @returns {object} 为运行中心提供重置及首次查询完成后的通知。
 */
function initializeDashboard(bridge) {
  /** 固定标识读取当前仪表盘的子节点。 */
  function field(name) { return document.getElementById('dash-'+name) }
  const panel = document.getElementById('dashboard')
  const scope = field('scope')
  const button = field('refresh')
  const content = field('content')
  const status = field('status')
  const chart = field('chart')
  const stages = {Requirements:'需求',Design:'设计',Implementation:'编码',Test:'测试'}
  const states = {Active:'进行中',Paused:'已暂停',Stopped:'已停止',Delivered:'已验收'}
  let view

  /** 按当前阶段出口计数展示进度，非活动运行绝不提供审批操作。 */
  function progress(current) {
    field('current').hidden = !current
    if (!current) return
    const {run,stage,status,completed,review} = current
    field('stage').textContent = '运行 #'+run+' · '+stages[stage]+' · '+states[status]+' · '+completed+'/4'
    field('progress').value = completed
    const check = review.Check
    field('check').hidden = !check
    field('review').textContent = check ? check.action+(check.issues ? ' · '+check.issues+' 项阻塞' : ' · 待核对') :
      {Inactive:'当前无待审批事项',Interrupted:'上次任务未结算，请前往运行中心核对',Unavailable:'暂时无法核对当前材料，请刷新'}[review]
  }

  /** 根据失败数统一纵轴。零值有明确标签，无观测时不生成虚构的数据点。 */
  function trend(samples) {
    chart.replaceChildren()
    field('sample').textContent = samples.length ? '' : '该范围暂无行为测试结果。'
    const max = Math.max(1,...samples.map(sample => sample.failed))
    for (const sample of samples) {
      const bar = document.createElement('button')
      const fill = document.createElement('span')
      const caption = '运行 #'+sample.run+' · 事件 #'+sample.event+' · 失败 '+sample.failed+' / '+sample.total+' 项'
      bar.setAttribute('aria-label',caption)
      bar.title = caption
      bar.setAttribute('aria-pressed','false')
      fill.style.height = Math.max(3,Math.round(sample.failed/max*54))+'px'
      if (!sample.failed) fill.className = 'passed'
      bar.append(String(sample.failed),fill)
      /** 选择柱形只显示同一份汇总中的分母和事件编号。 */
      function inspect() {
        for (const other of chart.children) other.setAttribute('aria-pressed',String(other===bar))
        field('sample').textContent = caption
      }
      bar.addEventListener('click',inspect)
      bar.addEventListener('focus',inspect)
      chart.append(bar)
      if (sample === samples.at(-1)) inspect()
    }
  }

  /** 毫秒显示到一位小数，超过一秒展示秒数，零值照常展示。 */
  function duration(ms) {
    if (ms>0 && ms<0.1) return '<0.1 ms'
    return ms>=1000 ? Number((ms/1000).toFixed(2))+' s' : Number(ms.toFixed(1))+' ms'
  }

  /** 展示种类、总计和峰值，所有来自本机记录的标签按纯文本写入。 */
  function render(data) {
    const counts = field('counts')
    counts.replaceChildren()
    for (const [key,title] of Object.entries({runs:'研发运行',delivered:'已验收',active:'进行中',paused:'已暂停',stopped:'已停止'})) {
      const card = document.createElement('div')
      const value = document.createElement('strong')
      value.textContent = String(data[key])
      card.append(title,value)
      counts.append(card)
    }
    progress(data.current)
    trend(data.trend)
    field('rows').replaceChildren()
    for (const item of data.timings) {
      const row = document.createElement('tr')
      for (const value of [item.kind,item.count,duration(item.total_ms),duration(item.total_ms/item.count),duration(item.max_ms)]) {
        const cell = document.createElement('td')
        cell.textContent = String(value)
        row.append(cell)
      }
      field('rows').append(row)
    }
    field('time').hidden = !data.timings.length
    field('note').textContent = (data.timings.length ? '含重试，并行耗时会重叠。' : '暂无计时记录。')+
      '未结算 '+data.unknown+' 项 · 已结算未计时 '+data.untimed+' 项'
    field('version').textContent = '截至研发事件 #'+data.version
    status.textContent = data.runs ? '' : '尚未创建运行，创建后可在这里查看进度。'
    content.hidden = false
  }

  /** 仅在首页可见时查询。若首次运行读取尚未完成，等待其归还项目锁。 */
  async function load() {
    const active = view
    if (!active || !panel.open || document.getElementById('home').hidden) return
    if (!active.ready) {
      status.textContent = '请等待运行记录加载，读取失败可在运行中心刷新。'
      return
    }
    if (active.busy) {
      active.repeat = true
      return
    }
    active.busy = button.disabled = scope.disabled = content.hidden = true
    field('version').textContent = ''
    status.textContent = '正在统计当前项目…'
    try {
      const data = await bridge('dashboard',{selection:active.selection,scope:scope.value})
      if (active === view) render(data)
    } catch (error) {
      if (active === view) status.textContent = typeof error === 'string' ? error : '统计暂不可用，请稍后刷新。'
    } finally {
      if (active === view) {
        active.busy = button.disabled = scope.disabled = false
        if (active.repeat) {
          active.repeat = false
          load()
        }
      }
    }
  }

  /** 切换项目时即刻撤销旧请求并移除缓存文本，下一项目从最近十次开始。 */
  function reset(selection) {
    view = selection == null ? null : {selection}
    panel.open = button.disabled = scope.disabled = false
    panel.hidden = !view
    content.hidden = true
    scope.value = 'Ten'
    for (const key of ['counts','stage','review','chart','sample','rows','note','version','status']) field(key).replaceChildren()
    field('progress').value = 0
  }

  /** 只接纳当前项目首屏或刷新完成的通知，隐藏页到达时再读。 */
  function ready(selection) {
    if (view?.selection !== selection) return
    view.ready = true
    load()
  }

  /** 等待通用导航完成页面切换，避免旧 hidden 状态影响判断。 */
  function enter() { queueMicrotask(load) }
  panel.addEventListener('toggle',load)
  window.addEventListener('hashchange',enter)
  button.addEventListener('click',load)
  scope.addEventListener('change',load)
  return {reset,ready}
}
