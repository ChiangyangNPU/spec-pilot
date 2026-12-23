/**
 * 桌面环境检查。只发送固定命令，工具路径完全来自 Rust，用纯文本展示。
 * 结果不写入浏览器存储、设置或项目，避免把一次检查当作长期授权。
 */

/**
 * 装配用户主动触发的本机检查。浏览器继续显示桌面使用说明。
 * @param {Function|undefined} invoke 由偏好模块识别的 Tauri 命令桥。
 */
function initializeEnvironment(invoke) {
  if (!invoke) return
  const button = document.querySelector('#inspect-environment')
  const status = document.querySelector('#environment-status')
  const list = document.querySelector('#environment-list')
  const tools = [
    ['git', 'Git', '请安装 Git，并确认桌面应用能从 PATH 找到它。'],
    ['codex', 'Codex CLI', '请安装 Codex CLI，或将安装目录加入 PATH 后重启应用。'],
    ['docker', 'Docker CLI', '如需容器隔离，请安装 Docker 并检查 PATH。']
  ]

  /**
   * 新建单条结果。路径或提示均不参与 HTML 解析。
   * @param {string} name 检查项名称。
   * @param {string} label 可读的结果状态。
   * @param {string} detail 入口路径或处理建议。
   * @param {boolean} found 是否找到入口或成功写入。
   */
  function addRow(name, label, detail, found) {
    const row = document.createElement('li')
    const title = document.createElement('strong')
    const badge = document.createElement('span')
    const hint = document.createElement('p')
    title.textContent = name
    badge.textContent = label
    if (found) badge.className = 'found'
    hint.textContent = detail
    row.append(title, badge, hint)
    list.append(row)
  }

  /**
   * 分别展示工具发现与存储可写性，缺少可选工具也保留其他结果。
   * @param {{git: ?string, codex: ?string, docker: ?string, storageWritable: boolean}} report 本次快照。
   */
  function render(report) {
    let count = 0
    for (const [key, name, hint] of tools) {
      const path = report[key]
      if (path) count++
      addRow(name, path ? '已找到' : '未找到', path || hint, Boolean(path))
    }
    const writable = report.storageWritable
    addRow('应用配置目录', writable ? '可写入' : '检查失败',
      writable ? '已创建并移除测试文件。' : '请检查本机账户的目录权限和可用磁盘空间。', writable)
    status.textContent = '已找到 ' + count + ' / ' + tools.length + ' 个工具入口。'
    list.hidden = false
  }

  /**
   * 每次点击刷新整份报告，检查进行时拒绝重复点击。失败时不保留旧的成功状态。
   * @returns {Promise<void>} 本次检查已结束，可以重试。
   */
  async function inspect() {
    if (button.disabled) return
    button.disabled = true
    list.hidden = true
    list.replaceChildren()
    status.textContent = '正在检查本机环境…'
    try {
      render(await invoke('inspect_environment'))
    } catch {
      status.textContent = '环境检查未完成，请重试。'
    } finally {
      button.textContent = '重新检查'
      button.disabled = false
    }
  }

  button.addEventListener('click', inspect)
  button.hidden = false
  status.textContent = '检查时会在应用配置目录创建并移除一个空文件。'
}
