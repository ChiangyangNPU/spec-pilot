/**
 * 在当前窗口比较两份内存文本。Rust 计算区段，页面负责分页与用户决定。
 * 比较不持久化，关闭时清空涉及源代码的 DOM 内容和事件引用。
 */

/**
 * textarea 内部统一使用 LF，写入时沿用原始文档的单一 CRLF 风格。
 * @param {string} original 磁盘读取的原始正文。
 * @param {string} value 编辑区当前值。
 * @returns {string} 供审阅与发布共同使用的唯一文本。
 */
function publicationText(original, value) {
  return original.includes('\r\n') && !/(^|[^\r])\n/.test(original) ? value.replaceAll('\n', '\r\n') : value
}

/**
 * 展示完整差异并等待明确确认，失败和无变化均不发出写入意图。
 * @param {string} name 宿主快照中的文件名。
 * @param {string} before 基线。
 * @param {string} after 候选。
 * @param {HTMLElement} status 来源反馈区。
 * @param {boolean|'batch'|'template'} publish 发布、整组内审阅、只读模板比较或仅载入候选。
 * @returns {Promise<boolean>} 本次对话框明确批准。
 */
async function reviewChange(name, before, after, status, publish) {
  const dialog = document.querySelector('#decision')
  const section = document.querySelector('#changes')
  const lines = document.querySelector('#changes-lines')
  const back = document.querySelector('#changes-back')
  const next = document.querySelector('#changes-next')
  const jump = document.querySelector('#changes-jump')
  const accept = dialog.querySelector('[value=accept]')
  if (before === after || !after.trim()) {
    status.textContent = '正文为空或没有变化，请核对内容。'
    return false
  }
  if (dialog.open || section.dataset.busy) return false
  section.dataset.busy = 'true'
  try {
    const result = await preferences.invoke('compare_text', {before, after})
    if (dialog.open || !status.isConnected) return false
    /** 按换行符切分，末尾无换行的最后一行不丢弃。 */
    function split(text) {
      return text.match(/[^\n]*\n|[^\n]+$/g) ?? []
    }
    const old = split(before)
    const fresh = split(after)
    const size = 100
    let left = 0
    let right = 0
    let total = 0
    const changes = []
    for (const span of result.spans) {
      Object.assign(span, {left, right, start: total})
      if (span.kind !== 'Same') changes.push(Math.floor(total / size))
      total += span.length
      if (span.kind !== 'Add') left += span.length
      if (span.kind !== 'Remove') right += span.length
    }
    if (!changes.length || left !== old.length || right !== fresh.length) throw new Error('比较结果不完整')
    const pages = Math.ceil(total / size)
    let page = changes[0]
    /** 分页定位只遍历有界区段，正文用纯文本插入，正负号兼顾非颜色辨识。 */
    function paint() {
      const start = page * size
      lines.replaceChildren()
      for (const span of result.spans) {
        const removed = span.kind === 'Remove'
        const added = span.kind === 'Add'
        const end = Math.min(span.length, start + size - span.start)
        for (let i = Math.max(0, start - span.start); i < end; i++) {
          const row = document.createElement('div')
          const nums = document.createElement('span')
          const content = document.createElement('code')
          const raw = removed ? old[span.left + i] : fresh[span.right + i]
          const tag = raw.endsWith('\r\n') ? 'CRLF' : raw.endsWith('\n') ? 'LF' : '无换行'
          row.className = removed ? 'old' : added ? 'new' : ''
          nums.textContent = String(added ? '' : span.left + i + 1).padStart(7) + ' ' +
            String(removed ? '' : span.right + i + 1).padStart(7) + (added ? ' +' : removed ? ' −' : '  ')
          content.textContent = raw.replace(/\r?\n$/, '').replaceAll('\r', '␍')
          const mark = document.createElement('small')
          mark.textContent = tag
          row.append(nums, content, mark)
          lines.append(row)
        }
      }
      back.disabled = page === 0
      next.disabled = page + 1 === pages
      jump.disabled = changes.every(value => value === page)
      document.querySelector('#changes-page').textContent = (page + 1) + ' / ' + pages
      lines.scrollTop = 0
    }
    /** 按页浏览，最后一处变化之后回到首个变化页。 */
    function navigate(event) {
      if (event.currentTarget === jump) page = changes.find(value => value > page) ?? changes[0]
      else page += event.currentTarget === next ? 1 : -1
      paint()
    }
    for (const button of [back, next, jump]) button.onclick = navigate
    document.querySelector('#changes-count').textContent = '+' + result.added + '  −' + result.removed +
      (result.coarse ? ' · 大范围修改按整段显示' : '')
    document.querySelector('#decision-title').textContent = name
    accept.textContent = publish === 'template' ? '关闭对比' : publish === 'batch' ? '通过此份审阅' : publish ? '确认写入' : '仅载入编辑区'
    section.hidden = false
    paint()
    if (publish === 'template') {
      await confirmAction('只读对比 · 左侧版本到右侧版本。关闭不会修改当前草稿。')
      return false
    }
    if (publish === 'batch') return await confirmAction('本次只审阅这份差异。全部审阅后再确认整组写入。')
    return await confirmAction(publish ? '磁盘原文 → 待发布版本。确认后写入当前项目，已有审批需重新核对。' : '当前编辑内容 → 作者候选。载入会替换编辑区内容，磁盘文件保持不变。')
  } catch {
    status.textContent = '无法完整比较，请检查文件大小及桌面连接。'
    return false
  } finally {
    delete section.dataset.busy
    section.hidden = true
    lines.replaceChildren()
    for (const button of [back, next, jump]) button.onclick = null
    accept.textContent = '确认'
    document.querySelector('#decision-title').textContent = '确认操作'
  }
}
