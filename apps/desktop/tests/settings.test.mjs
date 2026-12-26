/**
 * 设置页的浏览器回归。每个测试单独创建上下文，模拟 IPC 只用于检查界面契约。
 * 真实文件的版本、并发和持久化由 Rust 临时目录测试覆盖。
 */
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'

/** 浏览器使用和 Rust 编译产物相同的内置声明，避免测试另维护一份节点表。 */
const registry = JSON.parse(readFileSync(new URL('../../../crates/specpilot-core/src/registry.json',import.meta.url),'utf8'))
import {test, before, after} from 'node:test'
import {chromium} from 'playwright'

const url = new URL('../ui/index.html', import.meta.url).href
let browser

/** 启动一次浏览器进程。开发机可指定已安装的 Chrome，CI 默认使用 Chromium。 */
async function launchBrowser() {
  browser = await chromium.launch(process.env.BROWSER_CHANNEL ? {channel: process.env.BROWSER_CHANNEL} : {})
}

/** 释放浏览器进程，即使启动阶段失败也允许清理钩子执行。 */
async function closeBrowser() {
  await browser?.close()
}

before(launchBrowser)
after(closeBrowser)

/**
 * 启动隔离的设置页，等待初始偏好应用完毕，并在用例结束时检查未捕获异常。
 * @param {import('node:test').TestContext} t 本次测试的生命周期。
 * @param {Function} [setup] 在页面脚本之前执行的环境初始化函数。
 * @param {object} [options] 序列化到浏览器上下文的模拟参数。
 * @returns {Promise<import('playwright').Page>} 使用浅色系统偏好的页面。
 */
async function open(t, setup, options) {
  const page = await browser.newPage({colorScheme: 'light', timezoneId: options?.timezoneId})
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  /** 销毁测试页面后报告异步异常，避免通过部分 DOM 断言掩盖启动失败。 */
  async function cleanup() {
    await page.close()
    assert.deepEqual(errors, [])
  }
  t.after(cleanup)
  page.setDefaultTimeout(5000)
  if (setup) await page.addInitScript(setup,setup === installDesktop ? {...options,registry} : options)
  await page.goto(url)
  await page.waitForSelector('body:not([inert])')
  if (!options?.home) await page.click('#settings-open')
  return page
}

/**
 * 在浏览器初始化脚本中模拟桌面桥。调用记录保留入参副本，便于检查比较基准。
 * @param {object} config 可配置旧键、文件内容、失败次数或需要延迟的操作。
 */
function installDesktop(config = {}) {
  if (config.legacy) localStorage.setItem('specpilot.settings.v1', JSON.stringify(config.legacy))
  window.calls = []
  window.initials = []
  window.writes = []
  window.disk = config.disk ?? null
  window.checks = 0
  window.installs = []
  window.inspections = 0
  window.projects = []
  window.runCalls = []
  window.controls = []
  window.timeline = {version: 0, current: null, events: []}
  window.historyQueries = 0
  window.codex = []
  window.probes = []
  window.cancelled = []
  window.frontendLogs = []
  window.openedLogs = 0
  window.externalLinks = []

  /**
   * 按命令模拟异步响应。首个请求可由测试主动释放，避免依赖机器执行速度。
   * @param {string} name 桌面命令名称。
   * @param {object} args 对应的命令参数。
   * @returns {Promise<unknown>} 对应 Rust 接口的模拟结果。
   */
  async function invoke(name, args = {}) {
    switch (name) {
      case 'blueprints': {
        window.blueprints ??= []
        const req = args.request
        if (req && config.customError) throw '自定义节点已更新或移除，请保留输入并刷新。'
        if (req?.kind === 'Create') window.blueprints.unshift({id:window.blueprints.length+1,revision:1,blueprint:req.blueprint})
        if (req?.kind === 'Delete') window.blueprints = window.blueprints.filter(row => row.id !== req.id)
        if (req?.kind === 'Update') {
          const row = window.blueprints.find(item => item.id === req.id)
          row.blueprint = req.blueprint
          row.revision++
        }
        return structuredClone(window.blueprints)
      }
      case 'compile_instance': {
        const custom = structuredClone(args.instance)
        window.compiled = custom
        const {provider,role,template} = custom.blueprint
        return {custom,provider,role,task:template.replace('{{limit}}',custom.values.limit ?? '3'),material:custom.bindings.length ? 'Upstream' : 'Task'}
      }
      case 'node_registry':
        if (config.noRegistry) throw '目录不可用'
        return structuredClone(config.registry)
      case 'check_codex':
        window.codex.push(args.model)
        window.codexProvider = args.provider
        args.onStarted.onmessage(0)
        if (args.model) return {version: '0.180.0', status: 'Completed', output: true}
        return new Promise(resolve => { window.codexDone = resolve })
      case 'change_impact':
        window.impactRequest = args
        if (window.deferImpact) return new Promise(resolve => {window.answerImpact=resolve})
        if (args.base === 99) throw '基线不是可核验的交付事件。'
        return {event:args.event,base:args.base ?? 4,revision:args.revision,...config.impact}
      case 'trace_matrix':
        window.traceRequest = args
        if (window.traceFailure) throw '无法核验交付副本。'
        return {...config.trace, event: args.event}
      case 'compare_text': {
        window.comparison = args
        const removed = args.before.match(/[^\n]*\n|[^\n]+$/g)?.length ?? 0
        const added = args.after.match(/[^\n]*\n|[^\n]+$/g)?.length ?? 0
        return {removed, added, spans: [{kind: 'Remove', length: removed}, {kind: 'Add', length: added}].filter(span => span.length)}
      }
      case 'git_workspace': {
        window.gitCalls ??= []
        window.gitCalls.push(args)
        if (args.action?.Commit) throw '暂存内容已改变。'
        const staged = args.action?.Stage === 0
        return {token:window.gitCalls.length,message:'已检查',snapshot:{branch:'main',head:'123456789abcdef',
          branches:['main','topic'],files:[[staged?'A ':'??','<b>文件']],worktrees:'worktree /demo',staged:staged?'+<img>':'',unstaged:''}}
      }
      case 'template_page':
        return structuredClone(Object.values(window.versions).reverse().filter(v => !args.before || v.version < args.before))
      case 'export_template':
        window.exported = args
        return !config.cancelFile
      case 'preview_template':
        if (config.cancelFile) return null
        return [0,[{...window.graph,name:'外部 <img>',version:args.expected+1}]]
      case 'import_template':
        window.imported = args
        if (config.importConflict) throw '项目模板已变化，请重新加载并导入。'
        window.graph = {...window.graph,name:'外部 <img>',version:window.graph.version+1}
        window.versions[window.graph.version] = structuredClone(window.graph)
        return structuredClone(window.graph)
      case 'save_layout': {
        if (config.layoutError) throw '布局或模板已更新，请重新加载。'
        if (args.version !== window.graph.version || args.expected !== (window.layout?.revision ?? 0)) throw '视图已变化'
        window.layout = {revision:args.expected+1,layout:structuredClone(args.layout)}
        return window.layout.revision
      }
      case 'diagnose_recipe':
        window.diagnosticCalls ??= []
        window.diagnosticCalls.push(structuredClone(args))
        if (window.diagnosticError) throw '模板已在其他窗口修改，请重新加载。'
        return config.diagnosis
      case 'recipe': {
        window.graph ??= {version:0,steps:[{kind:'Source',needs:[],when:'Passed'},{kind:'Execute',needs:['Source'],when:'Passed'}]}
        window.versions ??= {}
        if (args.version != null) return structuredClone([window.versions[args.version],null])
        if (args.save) {
          window.layout = {revision:1,layout:structuredClone(args.layout)}
          window.graph = {...args.draft,version:window.graph.version+1}
          window.versions[window.graph.version] = structuredClone(window.graph)
        }
        const preview = config.preview ?? {allowed:false,outcomes:[['Cargo',false]]}
        return structuredClone([args.save ? window.graph : args.draft ?? window.graph,args.draft && !args.save ? preview : null,window.layout ?? {revision:0}])
      }
      case 'draft_stage':
        window.draftRequest = args.request
        args.onStarted.onmessage(0)
        args.onText.onmessage('<b>临时流</b>')
        if (config.draftStop) return new Promise((_,reject) => {window.codexDone=() => reject('已取消')})
        window.drafted = true
        return {version:10,changes:[{index:8,revision:'first',body:'新源码'},{index:5,revision:'first',body:'开发说明'}]}
      case 'pipeline':
        if (args.changes) window.batch = args.changes
        if (args.change) window.change = args.change
        if (config.cargo) return config.cargo
        return {...config.frozen,version: window.drafted ? 10 : 4, run: 1, stage: 'Implementation', revision: window.change || window.drift || window.drafted && config.draftDrift ? 'second' : 'first',
          names: ['约束', '需求', '设计', '任务', '用例', '说明', '报告', 'README.md', 'src/main.rs'],
          files: ['', '', '', '', '', '', '', '', window.change?.body ?? ''], editable: [5, 7, 8],
          tasks: ['T1'], repair: {phase: 'Empty', failed: []}, behavior: true}
      case 'debug_resume':
        window.lastControl = args
        return true
      case 'run_pipeline':
        window.debugPlan = args.debug
        window.lastReview = args.review
        args.onStarted.onmessage(0)
        window.pipeStream = args.onText
        args.onText.onmessage({Command:'<b>命令</b>'})
        return new Promise((resolve, reject) => { window.cancelExecution = reject })
      case 'cancel_pipeline':
        if (args.id === 0) window.cancelExecution('已取消')
        return true
      case 'preview_knowledge':
        if (config.documentError) throw '无法读取 UTF-8 文本。'
        return config.document ?? null
      case 'knowledge_revision':
        return structuredClone(window.knowledgeRecords.find(e => e.seq === args.seq))
      case 'knowledge': {
        window.knowledgeRecords ??= []
        const {request} = args
        if (['Save','Import'].includes(request?.kind)) {
          const seq = window.knowledgeRecords.length + 1
          const item = window.knowledgeRecords.find(e => e.seq === request.previous)?.item ?? seq
          window.knowledgeRecords.push({seq, item, hash: 'hash' + seq, material: request.material, previous:request.previous})
        }
        const flow = window.timeline.current
        if (request?.kind === 'Apply') {
          window.timeline.version++
          flow.knowledge = request.version
        }
        const baseline = flow?.knowledge ?? 0
        /** 模拟项目序号上界的最新可见修订，禁用规则另由 Rust 验证。 */
        function entries(version) {
          const visible = new Map()
          for (const revision of window.knowledgeRecords.slice(0, version)) visible.set(revision.item, revision)
          return [...visible.values()].sort((a,b) => b.seq - a.seq)
        }
        return structuredClone({version: window.knowledgeRecords.length, expected:window.timeline.version, run: flow?.run,
          baseline, items:entries(window.knowledgeRecords.length), pinned:entries(baseline).filter(e => e.material.enabled)})
      }
      case 'profiles': {
        window.profileRecords ??= []
        const action = args.request
        if (action && window.profileConflict) throw '角色已更新或删除，请保留输入并刷新。'
        if (action?.kind==='Create') window.profileRecords.unshift({id:window.profileRecords.length+1,revision:1,profile:action.profile})
        if (action?.kind==='Delete') window.profileRecords = window.profileRecords.filter(item => item.id !== action.id)
        if (action?.kind==='Update') Object.assign(window.profileRecords.find(item => item.id === action.id),{profile:action.profile,revision:action.revision+1})
        return structuredClone(window.profileRecords)
      }
      case 'agent_schedule':
        window.queued = (window.queued ?? 0) + 1
        args.onStarted.onmessage(0)
        args.onText.onmessage('起草 → 评审')
        return {completed: 2, candidate: '完整初稿', feedback: '需要修订', stopped: '已放弃授权'}
      case 'agent_turn':
        window.assignment = args.assignment
        args.onStarted.onmessage(0)
        window.stream = args.onText
        window.stream.onmessage('<b>回复</b>')
        return new Promise(resolve => { window.codexDone = resolve })
      case 'cancel_codex':
        window.codex.push(args.id)
        window.codexDone({status: 'Cancelled'})
        return true
      case 'probe_history':
        if (++window.historyQueries === 2) throw '其他窗口正在使用自检记录。'
        return config.history ?? []
      case 'run_probe':
        window.probes.push(Object.keys(args))
        if (config.probeError) throw '已有自检正在运行，请稍后重试。'
        args.onStarted.onmessage(window.probes.length - 1)
        return new Promise(resolve => { window.finishProbe = resolve })
      case 'cancel_probe':
        window.cancelled.push(args.id)
        if (config.cancelError && window.cancelled.length === 1) throw '发送失败'
        if (config.pauseCancel) return new Promise(resolve => { window.finishCancel = resolve })
        return true
      case 'preview_repair':
        return [{phase: 'Ready', failures: 0}, {phase: 'Tripped', failures: 5}]
      case 'inbox':
        window.inboxCalls = (window.inboxCalls ?? 0)+1
        if (window.waitInbox) await new Promise(resolve => { window.finishInbox = resolve })
        return window.inboxSnapshot ?? config.inbox ?? {local:null,team:'Offline'}
      case 'team_bookmarks':
        window.bookmarkRequest = args
        return args.action.kind === 'Remove' ? [] : [{id:7,name:'研发',member:'alice',space:'a'.repeat(32),origin:'https://example.org'}]
      case 'team_sync':
        window.teamCalls ??= []
        window.teamCalls.push(args)
        if (args.action.kind === 'Leave') return null
        if (window.conflict) throw '空间冲突，请重新核对。'
        return config.team
      case 'forget_project': return true
      case 'requirement_revision': return '旧版'
      case 'requirement':
        window.edit = args.edit
        // 超过窗口可编辑上限的需求文档：宿主不送入正文，只报告字节数。
        if (config.oversizedRequirement && !args.edit) return {base: 'old', generation: 0, text: '', draft: null, versions: [1], oversized: config.oversizedRequirement}
        return {base: 'old', generation: args.edit ? 1 : 0, text: args.edit?.publish ? args.edit.text : '', draft: args.edit?.publish ? null : args.edit?.text, versions: [1]}
      case 'checkpoint':
        window.vote = args.vote
        if (config.review) {
          const done = args.vote?.review && args.vote.accept
          return {scope:{project:'sample',run:1,template:1},version:args.vote ? 2 : 1,run:1,stage:'Design',
            review:done ? null : config.review,action:done ? '冻结设计' : '通过附加评审',issues:[],revision:'xyz',files:[],operator:'local',material:'设计'}
        }
        return {scope:{project:'sample',run:1,template:3},operator:'local',files:[{name:'docs/01-srs.md',bytes:12,revision:'a'.repeat(64)}],
          version: 1, run: 1, stage: args.vote ? 'Design' : 'Requirements', revision: 'abc', material: '<b>内容</b>', action: '确认', issues: args.vote ? ['缺少设计'] : []}
      case 'dashboard':
        window.dashRequest = args
        if (window.dashFail) throw '统计失败，请刷新。'
        if (window.dashPending) return new Promise(resolve => {window.resolveDash=resolve})
        return config.stats ?? {runs:0,delivered:0,active:0,paused:0,stopped:0,version:0,trend:[],timings:[],unknown:0,untimed:0}
      case 'node_logs':
        window.lastFilter = args
        if (window.logsFail) throw '项目正在操作，请稍后重试。'
        return args.filter.before ? config.logsTail : config.logs
      case 'workflow': {
        const timeline = window.timeline
        if (args.request) {
          window.controls.push(args.request)
          const control = args.request.control
          timeline.version++
          timeline.current = control.create ? {run: timeline.version, status: 'Active', strategy: control.create, stage: 'Requirements'} :
            {...timeline.current, status: control === 'pause' ? 'Paused' : control === 'stop' ? 'Stopped' : 'Active'}
          timeline.events.unshift({seq: timeline.version, flow: timeline.current, detail: '操作', at: 1})
        }
        const events = timeline.events.filter(entry => args.before == null || entry.seq < args.before).slice(0,30)
        return structuredClone({...timeline, events})
      }
      case 'project_runs': {
        window.runCalls.push(args)
        const seq = args.action ? 4 : 2
        return {version: seq, repairs: args.guidance ? [] : config.repairs, events: [{seq, run: 1, node: 'inventory', attempt: seq / 2, kind: args.action ? 'finished' : 'interrupted', at: 1, detail: '<b>记录</b>'}]}
      }
      case 'recent_projects':
        window.recent ??= config.recent ?? []
        window.recent = window.recent.filter(item => item.id !== args.remove)
        return structuredClone(window.recent)
      case 'sessions': {
        window.saves ??= config.sessions ?? []
        const req = args.request
        window.sessionRequest = req
        const record = window.saves[req?.id-1]
        if (req?.kind === 'Save') window.saves.push({context:structuredClone(req.context),title:req.context.job.task,run:1,revision:0})
        if (req?.kind === 'Organize' || req?.kind === 'Remove') {
          if (req.expected !== record.revision) throw '会话已更改或移除，请刷新历史。'
          if (req.kind === 'Remove') window.saves[req.id-1] = null
          else {
            record.title = req.change.Rename ?? record.title
            record.pinned = req.change.Pin ?? record.pinned
            record.archived = req.change.Archive ?? record.archived
            record.revision++
          }
        }
        const items = window.saves.map((e,i) => e && {id:i+1,title:e.title,run:e.run,revision:e.revision,at:2,
          pinned:!!e.pinned,archived:!!e.archived}).filter(Boolean).sort((a,b) => b.pinned-a.pinned || b.id-a.id)
        const context = record?.context
        return {items,events:[],preview:req?.kind === 'Read' ? {context,same:true,resume:!!context.job.candidate} : null}
      }
      case 'choose_project':
        window.projects.push(args)
        if (window.projects.length === 2) return null
        if (window.projects.length === 3) throw '无法读取该项目，请重新选择。'
        return config.project
      case 'inspect_environment':
        window.inspections++
        if (window.inspections === 2) throw new Error('temporary failure')
        return config.environment
      case 'update_info':
        if (config.infoError) throw '无法读取应用版本。'
        return {version: '0.0.1', supported: config.supported ?? true, restriction: config.restriction, build: config.build}
      case 'check_update':
        window.checks++
        if (config.checkError) throw '检查更新失败，请检查网络。'
        return config.candidate ?? null
      case 'install_update':
        window.installs.push(args.version)
        args.onProgress.onmessage(35)
        await new Promise(resolve => { window.finishDownload = resolve })
        args.onProgress.onmessage(100)
        if (config.installError) throw '更新包签名或版本校验失败。'
        return
      case 'load_settings':
        if (config.readError) throw '不支持此设置版本。'
        return structuredClone(window.disk)
      case 'save_settings':
        window.writes.push(structuredClone(args))
        if (config.pauseWrite && window.writes.length === 1) {
          await new Promise(resolve => { window.finishWrite = resolve })
        }
        if (config.failFirst && window.writes.length === 1) throw '无法写入设置。'
        window.disk = structuredClone(args.settings)
        return
      case 'set_appearance':
        window.initials.push(args.initial)
        if (config.pauseDark && args.mode === 'dark') {
          await new Promise(resolve => { window.finishDark = resolve })
        }
        window.calls.push(args.mode)
        if (config.themeError && !args.initial) throw '未能同步原生主题。'
        return args.mode === 'system' ? config.systemMode : args.mode
      case 'preview_strategy':
        if (config.pauseAuto && args.strategy === 'auto') {
          await new Promise(resolve => { window.finishOld = resolve })
        }
        return ['confirm', args.strategy, args.strategy, 'accept']
      case 'report_frontend_log':
        // 前端错误上报是 fire-and-forget，记录但不产生可见副作用。
        window.frontendLogs.push({level: args.level, message: args.message, context: args.context ?? null})
        return null
      case 'open_logs_dir':
        window.openedLogs++
        if (config.openLogsError) return false
        return true
      case 'open_external':
        window.externalLinks.push(args.url)
        if (config.externalOpenError) throw '无法调用系统打开程序。'
        return null
      default:
        throw new Error('未知命令 ' + name)
    }
  }
  window.__TAURI__ = {core: {invoke, Channel: class {}}}
}

/** 从编辑器打开设置不触发导航。关闭时应恢复光标、选区和未发布的正文。 */
test('settings preserve editor state and return focus without changing routes', async function panel(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#editor"]')
  await page.fill('#srs', '尚未发布的草稿')
  await page.locator('#srs').evaluate(input => input.setSelectionRange(1, 4))
  const route = page.url()
  await page.keyboard.press('Control+,')
  await page.waitForSelector('#settings-heading:focus')
  await page.click('a[href="#reading"]')
  await page.waitForSelector('#reading')
  assert.equal(page.url(), route)
  assert.equal(await page.isVisible('#editor'), true)
  await page.keyboard.press('Escape')
  await page.waitForSelector('#srs:focus')
  assert.equal(await page.inputValue('#srs'), '尚未发布的草稿')
  assert.deepEqual(await page.locator('#srs').evaluate(el => [el.selectionStart, el.selectionEnd]), [1, 4])
  await page.click('#settings-open')
  await page.waitForSelector('#appearance')
  await page.click('#settings-close')
  assert.equal(await page.isVisible('#settings-dialog'), false)
  assert.deepEqual(await page.evaluate(() => window.writes), [])
})

/** 设置面板可按标题栏拖动：位置跟随指针但标题栏不会离开视口，关闭后重新打开恢复居中。 */
test('settings panel moves by its title bar and recenters after closing', async function dragging(t) {
  const page = await open(t)
  const dialog = page.locator('#settings-dialog')
  const initial = await dialog.boundingBox()

  // 在标题文字右侧按下并拖动：面板随指针平移同样的距离。
  const bar = await page.locator('.settings-bar').boundingBox()
  await page.mouse.move(bar.x + 60, bar.y + bar.height / 2)
  await page.mouse.down()
  await page.mouse.move(bar.x + 180, bar.y + bar.height / 2 - 20, {steps: 4})
  await page.mouse.up()
  const moved = await dialog.boundingBox()
  assert.ok(Math.abs(moved.x - initial.x - 120) <= 1, `面板应右移 120px，实际 x=${moved.x}`)
  assert.ok(Math.abs(moved.y - initial.y + 20) <= 1, `面板应上移 20px，实际 y=${moved.y}`)

  // 继续拖出窗口：面板被限制在视口内，右缘贴住窗口、上缘贴住顶部，关闭按钮仍可见。
  const viewport = page.viewportSize()
  await page.mouse.move(moved.x + 60, moved.y + bar.height / 2)
  await page.mouse.down()
  await page.mouse.move(viewport.width - 20, 10, {steps: 4})
  await page.mouse.up()
  const confined = await dialog.boundingBox()
  assert.ok(Math.abs(confined.x + confined.width - viewport.width) <= 1,
    `拖到窗口外后右缘应贴住窗口，实际 right=${confined.x + confined.width}`)
  assert.equal(confined.y, 0)

  // 窗口缩小时已拖动的面板被重新限制，仍然完整留在视口内。
  await page.setViewportSize({width: 700, height: 500})
  await page.waitForFunction(() => {
    const box = document.querySelector('#settings-dialog').getBoundingClientRect()
    return box.right <= document.documentElement.clientWidth + 1
  })
  const shrunk = await dialog.boundingBox()
  assert.ok(shrunk.x >= 0 && shrunk.x + shrunk.width <= 700 + 1, `缩小窗口后面板应在视口内，实际 x=${shrunk.x}`)
  assert.equal(shrunk.y, 0)

  // 关闭按钮是交互元素：在它上面按下再移开，面板不移动。
  await page.setViewportSize({width: 1280, height: 720})
  await page.waitForFunction(() => document.documentElement.clientWidth === 1280)
  const beforeButton = await dialog.boundingBox()
  const close = await page.locator('#settings-close').boundingBox()
  await page.mouse.move(close.x + close.width / 2, close.y + close.height / 2)
  await page.mouse.down()
  await page.mouse.move(close.x - 300, close.y + 80, {steps: 3})
  await page.mouse.up()
  assert.deepEqual(await dialog.boundingBox(), beforeButton)

  // 关闭后重新打开恢复居中；仅在标题栏单击（位移不足）不算拖动，缩放窗口后仍跟随居中。
  await page.click('#settings-close')
  await page.click('#settings-open')
  await page.waitForSelector('#appearance')
  const reopened = await dialog.boundingBox()
  assert.ok(Math.abs(reopened.x - (1280 - reopened.width) / 2) <= 1, `重新打开应水平居中，实际 x=${reopened.x}`)
  assert.ok(Math.abs(reopened.y - (720 - reopened.height) / 2) <= 1, `重新打开应垂直居中，实际 y=${reopened.y}`)
  const again = await page.locator('.settings-bar').boundingBox()
  await page.mouse.move(again.x + 60, again.y + again.height / 2)
  await page.mouse.down()
  await page.mouse.up()
  await page.setViewportSize({width: 1000, height: 600})
  const centered = await dialog.boundingBox()
  assert.ok(Math.abs(centered.x - (1000 - centered.width) / 2) <= 1, `单击后缩放窗口仍应水平居中，实际 x=${centered.x}`)
  assert.ok(Math.abs(centered.y - (600 - centered.height) / 2) <= 1, `单击后缩放窗口仍应垂直居中，实际 y=${centered.y}`)
})

/** 旧地址仍可打开面板。隐藏后出现的写入错误与可用更新在工作台上仍有入口。 */
test('settings retain legacy links, update badges and late save errors', async function settingsFeedback(t) {
  const page = await open(t, installDesktop, {
    home: true, pauseWrite: true, failFirst: true, candidate: {version:'0.0.2'}
  })
  await page.evaluate(() => { location.hash = 'about' })
  await page.click('#check-update')
  await page.waitForSelector('#release')
  await page.check('[name=autoCheck]')
  await page.waitForFunction(() => typeof window.finishWrite === 'function')
  await page.click('#settings-close')
  await page.evaluate(() => window.finishWrite())
  await page.locator('#notice').filter({hasText:'仅在当前窗口'}).waitFor()
  assert.equal(await page.isVisible('#settings-open.has-update'), true)
  await page.click('#settings-open')
  assert.match(await page.textContent('#settings-notice'), /仅在当前窗口/)
  assert.equal(await page.evaluate(() => window.checks), 1)
})

/** 系统变化应实时生效，手动选择、配色和对比度应跨刷新保留。 */
test('system changes are live while manual mode and palette survive reload', async t => {
  const page = await open(t)
  assert.equal(await page.locator('html').getAttribute('data-mode'), 'light')
  await page.emulateMedia({colorScheme: 'dark'})
  await page.waitForSelector('html[data-mode=dark]')
  await page.locator('[name=mode][value=light]').check()
  await page.locator('[name=palette][value=indigo]').check()
  await page.locator('[name=contrast]').check()
  await page.reload()
  await page.click('#settings-open')
  assert.equal(await page.locator('html[data-mode=light][data-palette=indigo].contrast').count(), 1)
  await page.locator('[name=mode][value=system]').check()
  assert.equal(await page.locator('html').getAttribute('data-mode'), 'dark')
})

/** 六张新色卡复用现有保存队列。固定明暗与配色一次落盘，其他主题不得改变用户的明暗策略。 */
test('TMD choices persist one snapshot per action and preserve independent settings', async function presets(t) {
  const disk = {mode:'system', palette:'sand', compact:true, size:'large', strategy:'step', contrast:false, autoCheck:false, logging:true}
  const page = await open(t, installDesktop, {disk, systemMode:'dark'})
  assert.equal(await page.locator('[name=palette]').count(), 9)
  assert.equal(await page.isChecked('[name=palette][value=sand]'), true)
  const changes = [
    ['sepia', 'system', 'sepia', 'rgb(43, 38, 32)'],
    ['default', 'light', 'default', 'rgb(255, 255, 255)'],
    ['green', 'light', 'green', 'rgb(204, 232, 207)'],
    ['dark', 'dark', 'default', 'rgb(30, 33, 39)'],
    ['glass', 'dark', 'glass', 'rgb(31, 34, 41)'],
    ['liquid', 'dark', 'liquid', 'rgb(31, 34, 41)']
  ]
  let previous = disk
  for (const [index, [card, mode, palette, background]] of changes.entries()) {
    await page.check('[name=palette][value=' + card + ']')
    await page.waitForSelector('html[data-palette=' + palette + '][data-mode=' + (mode === 'system' ? 'dark' : mode) + ']')
    assert.equal(await page.locator('body').evaluate(el => getComputedStyle(el).backgroundColor), background)
    const settings = {...disk, mode, palette}
    const writes = await page.evaluate(() => window.writes)
    assert.equal(writes.length, index + 1)
    assert.deepEqual(writes[index], {expected:previous, settings})
    previous = settings
  }
  assert.deepEqual(await page.evaluate(() => window.calls), ['system', 'light', 'dark'])
  await page.click('#reset')
  // 外观页恢复出厂默认：跟随系统 + 简约白基础色板；阅读与策略分类的字段保留 disk 值。
  assert.deepEqual(await page.evaluate(() => window.disk), {...disk, mode:'system', palette:'default'})
})

/** 跟随系统的基础色卡要响应媒体变化，也要允许点击已选卡固定明暗，重复点击不再保存。 */
test('system base palette tracks effective color and can be pinned in place', async function pinPreset(t) {
  const page = await open(t, installDesktop)
  // 出厂默认已是 system + default（简约白），先显式切到松石制造非默认起点，
  // 再走“选简约白 → 外观页恢复跟随系统”的路径，保证每次点击都是真实变更。
  await page.check('[name=palette][value=pine]')
  await page.check('[name=palette][value=default]')
  await page.click('#settings-close')
  // 页面头部的快捷下拉已移除，“跟随系统”统一在设置 → 外观中选择。
  await page.click('#settings-open')
  await page.check('[name=mode][value=system]')
  await page.emulateMedia({colorScheme:'dark'})
  await page.waitForSelector('html[data-mode=dark]')
  assert.equal(await page.isChecked('[name=palette][value=dark]'), true)
  assert.equal(await page.isChecked('[name=mode][value=system]'), true)
  assert.equal(await page.evaluate(() => window.writes.length), 3)
  await page.click('[name=palette][value=dark]', {clickCount:2})
  assert.equal(await page.isChecked('[name=mode][value=dark]'), true)
  assert.deepEqual(await page.evaluate(() => [window.writes.length, window.disk.mode, window.disk.palette]), [4,'dark','default'])
  await page.check('[name=mode][value=system]')
  await page.emulateMedia({colorScheme:'light'})
  await page.waitForSelector('html[data-mode=light]')
  await page.click('[name=palette][value=default]')
  assert.deepEqual(await page.evaluate(() => [window.writes.length, window.disk.mode]), [6,'light'])
})

/** 过期的深色响应不可造成短暂换色。关闭设置仍应保留最后一次色卡选择和编辑中的正文。 */
test('queued appearance changes never paint a stale preset over the editor', async function pendingPreset(t) {
  const page = await open(t, installDesktop, {home:true, project:sampleProject(), pauseDark:true})
  await page.click('#home-open')
  await page.click('a[href="#editor"]')
  await page.fill('#srs', '正在编辑的正文')
  await page.keyboard.press('Control+,')
  await page.check('[name=palette][value=dark]')
  await page.waitForFunction(() => typeof window.finishDark === 'function')
  await page.check('[name=palette][value=default]')
  await page.check('[name=palette][value=green]')
  // 原生外观请求排队期间界面保留出厂默认（简约白基础板），过期深色响应落地前不得提前换色。
  assert.equal(await page.locator('html[data-mode=light][data-palette=default]').count(), 1)
  await page.keyboard.press('Escape')
  await page.evaluate(() => window.finishDark())
  await page.waitForSelector('html[data-mode=light][data-palette=green]')
  assert.equal(await page.inputValue('#srs'), '正在编辑的正文')
  assert.deepEqual(await page.evaluate(() => [window.disk.mode, window.disk.palette]), ['light','green'])
  assert.deepEqual(await page.evaluate(() => window.initials), [true, false, false])
})

/** 浏览器重载必须恢复玻璃主题。辅助显示和打印禁用透明效果，不得改动已选色卡。 */
test('glass themes reload with a solid fallback for contrast, transparency and print', async function glass(t) {
  const page = await open(t)
  const session = await page.context().newCDPSession(page)
  /** 读取实际样式，防止仅更新表单值而未禁用工作台和浮层滤镜。 */
  function hasGlass() {
    const panel = document.querySelector('#settings-dialog')
    return [
      getComputedStyle(document.body).backgroundImage,
      getComputedStyle(document.querySelector('aside')).backdropFilter,
      getComputedStyle(panel).backdropFilter,
      getComputedStyle(panel, '::backdrop').backdropFilter
    ].map(value => value !== 'none')
  }
  for (const palette of ['glass','liquid']) {
    await page.check('[name=palette][value=' + palette + ']')
    await page.reload()
    await page.click('#settings-open')
    assert.equal(await page.isChecked('[name=palette][value=' + palette + ']'), true)
    assert.deepEqual(await page.evaluate(hasGlass), [true,true,true,true])
    await page.check('[name=contrast]')
    assert.deepEqual(await page.evaluate(hasGlass), [false,false,false,false])
    await page.uncheck('[name=contrast]')
    await session.send('Emulation.setEmulatedMedia', {features:[{name:'prefers-reduced-transparency', value:'reduce'}]})
    assert.deepEqual(await page.evaluate(hasGlass), [false,false,false,false])
    await session.send('Emulation.setEmulatedMedia', {features:[], media:'print'})
    assert.deepEqual(await page.evaluate(hasGlass), [false,false,false,false])
    await session.send('Emulation.setEmulatedMedia', {features:[], media:'screen'})
    assert.deepEqual(await page.evaluate(hasGlass), [true,true,true,true])
    assert.equal(await page.locator('html').getAttribute('data-palette'), palette)
  }
})

/** 同色互切与慢写入不得重写页面颜色、移动内容或再次请求显示原生窗口。 */
test('system and matching manual mode preserve the page during slow writes', async t => {
  for (const mode of ['light', 'dark']) {
    const page = await open(t, installDesktop, {pauseWrite: true, systemMode: mode})
    await page.emulateMedia({colorScheme: mode})
    await page.waitForSelector('html[data-mode=' + mode + ']')
    await page.setViewportSize({width: 640, height: 540})
    const section = page.locator('#appearance')
    const before = await section.boundingBox()
    await page.evaluate(() => {
      window.modeWrites = 0
      /** 捕获相同值的冗余赋值，单纯检查最终颜色会遗漏这些写入。 */
      function countWrites(records) { window.modeWrites += records.length }
      new MutationObserver(countWrites).observe(document.documentElement, {attributeFilter: ['data-mode']})
    })
    await page.locator('[name=mode][value=' + mode + ']').check()
    await page.waitForSelector('#saving:not(:empty)')
    assert.deepEqual(await section.boundingBox(), before)
    assert.equal(await page.locator('#settings-form').getAttribute('aria-busy'), 'true')
    await page.locator('[name=mode][value=system]').check()
    await page.waitForFunction(() => window.calls.length === 3)
    assert.deepEqual(await section.boundingBox(), before)
    await page.evaluate(() => window.finishWrite())
    await page.waitForFunction(() => window.disk?.mode === 'system')
    assert.equal(await page.locator('#saving').textContent(), '')
    assert.deepEqual(await section.boundingBox(), before)
    assert.equal(await page.evaluate(() => window.modeWrites), 0)
    assert.deepEqual(await page.evaluate(() => window.initials), [true, false, false])
  }
})

/** 原生返回优先于滞后的 WebView 媒体值。同步失败仍显示用户选择并允许再切换。 */
test('switching back to system resolves the native mode before media catches up', async t => {
  const page = await open(t, installDesktop, {systemMode: 'dark'})
  await page.waitForSelector('html[data-mode=dark]')
  await page.locator('[name=mode][value=light]').check()
  await page.waitForSelector('html[data-mode=light]')
  await page.locator('[name=mode][value=system]').check()
  await page.waitForSelector('html[data-mode=dark]')
  // 等到浏览器真正派发深色事件再切回浅色，避免两次模拟操作在同一帧被合并。
  await page.evaluate(() => {
    window.mediaReady = new Promise(resolve => {
      matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => resolve(true), {once: true})
    })
  })
  await page.emulateMedia({colorScheme: 'dark'})
  await page.waitForFunction(() => window.mediaReady)
  await page.emulateMedia({colorScheme: 'light'})
  await page.waitForSelector('html[data-mode=light]')
  const error = await open(t, installDesktop, {themeError: true})
  await error.locator('[name=mode][value=dark]').check()
  await error.waitForSelector('html[data-mode=dark]')
  assert.match(await error.locator('#notice').textContent(), /原生窗口/)
})

/** 最小窗口宽度下不应横向溢出，阅读页重置不得覆盖外观与策略。 */
test('reset is scoped to the open section and previews fit the minimum window', async t => {
  const page = await open(t)
  await page.setViewportSize({width: 640, height: 540})
  await page.locator('[name=palette][value=sand]').check()
  await page.locator('a[href="#reading"]').click()
  await page.locator('[name=size][value=large]').check()
  await page.locator('[name=compact]').check()
  assert.equal(await page.locator('html.compact[data-size=large]').count(), 1)
  await page.locator('#reset').click()
  assert.equal(await page.locator('html[data-size=normal][data-palette=sand]:not(.compact)').count(), 1)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 640)
  await page.locator('a[href="#strategy"]').click()
  await page.locator('[name=strategy][value=review]').check()
  await page.reload()
  assert.equal(await page.locator('[name=strategy][value=review]').isChecked(), true)
})

/** 浏览器的损坏 JSON 应触发可见提示，并保留默认显示。 */
test('invalid local preferences fall back to a usable window', async t => {
  const page = await open(t, () => localStorage.setItem('specpilot.settings.v1', '{'))
  assert.equal(await page.locator('html[data-mode=light][data-palette=default]').count(), 1)
  assert.match(await page.locator('#notice').textContent(), /默认/)
})

/** 深色同步尚未返回时再改为浅色，最终原生模式必须和界面一致。 */
test('rapid changes leave the last selection in the native bridge', async t => {
  const page = await open(t, installDesktop, {pauseDark: true})
  await page.locator('[name=mode][value=dark]').check()
  await page.waitForFunction(() => typeof window.finishDark === 'function')
  assert.equal(await page.locator('html').getAttribute('data-mode'), 'light')
  await page.locator('[name=mode][value=light]').check()
  await page.evaluate(() => window.finishDark())
  await page.waitForFunction(() => window.calls.length === 3)
  assert.deepEqual(await page.evaluate(() => window.calls), ['system', 'dark', 'light'])
})

/** 旧的自动流预览迟到时，不得覆盖最新的手动单步结果。 */
test('a late policy response cannot replace a newer selection', async t => {
  const page = await open(t, installDesktop, {pauseAuto: true})
  await page.locator('a[href="#strategy"]').click()
  await page.waitForFunction(() => typeof window.finishOld === 'function')
  await page.locator('[name=strategy][value=step]').check()
  await page.waitForFunction(() => document.querySelectorAll('#policy dd')[1].textContent === 'step')
  await page.evaluate(() => window.finishOld())
  assert.deepEqual(await page.locator('#policy dd').allTextContents(), ['confirm', 'step', 'step', 'accept'])
})

/** 浏览器限制写入时，应能继续预览并获知重开后会丢失本次修改。 */
test('a storage write failure still applies preferences and shows a warning', async t => {
  const page = await open(t, () => {
    /** 模拟隐私模式或浏览器策略禁止存储的失败。 */
    Storage.prototype.setItem = () => { throw new DOMException('blocked', 'SecurityError') }
  })
  await page.locator('[name=mode][value=dark]').check()
  assert.equal(await page.locator('html').getAttribute('data-mode'), 'dark')
  assert.match(await page.locator('#notice').textContent(), /仅在当前窗口生效/)
})

/** 首次桌面导入只接受合法字段，成功后才清除旧键。 */
test('desktop migrates valid legacy fields only when the file is absent', async t => {
  const legacy = {mode: 'dark', palette: 'fake', compact: true, contrast: 'yes', unused: 1, autoCheck: true}
  const page = await open(t, installDesktop, {legacy})
  // 非法 palette 回退出厂默认 default，合法的 dark 模式与 compact 保留，联网授权不从旧键迁移。
  const snapshot = {mode: 'dark', palette: 'default', size: 'normal', contrast: false, compact: true, strategy: 'auto', autoCheck: false, logging: true}
  assert.deepEqual(await page.evaluate(() => window.writes), [{expected: null, settings: snapshot}])
  assert.equal(await page.evaluate(() => localStorage.getItem('specpilot.settings.v1')), null)
  assert.deepEqual(await page.evaluate(() => window.calls), ['dark'])
})

/** 迁移中断保留旧键，下次正常写入仍以空磁盘为基准，成功后清理。 */
test('desktop migration can retry without losing the legacy record', async t => {
  const page = await open(t, installDesktop, {legacy: {mode: 'dark'}, failFirst: true})
  assert.match(await page.locator('#notice').textContent(), /仅在当前窗口/)
  assert.match(await page.evaluate(() => localStorage.getItem('specpilot.settings.v1')), /dark/)
  await page.locator('[name=contrast]').check()
  await page.waitForFunction(() => window.disk?.contrast)
  assert.equal(await page.evaluate(() => window.writes[1].expected), null)
  assert.equal(await page.evaluate(() => localStorage.getItem('specpilot.settings.v1')), null)
  assert.equal(await page.locator('#notice').textContent(), '')
})

/** 原生文件优先于旧键，快速编辑按快照顺序保存，基准随上一次写入成功推进。 */
test('native settings win and pending writes advance their baseline in order', async t => {
  const disk = {mode: 'dark', palette: 'sand', size: 'large', contrast: false, compact: true, strategy: 'review', autoCheck: false, logging: true}
  const page = await open(t, installDesktop, {disk, legacy: {mode: 'light'}, pauseWrite: true})
  assert.equal(await page.locator('html.compact[data-mode=dark][data-size=large]').count(), 1)
  assert.deepEqual(await page.evaluate(() => window.writes), [])
  await page.locator('[name=contrast]').check()
  await page.waitForFunction(() => typeof window.finishWrite === 'function')
  await page.locator('[name=palette][value=pine]').check()
  assert.equal(await page.evaluate(() => window.writes.length), 1)
  await page.evaluate(() => window.finishWrite())
  await page.waitForFunction(() => window.disk.palette === 'pine')
  const first = {...disk, contrast: true}
  assert.deepEqual(await page.evaluate(() => window.writes), [
    {expected: disk, settings: first},
    {expected: first, settings: {...first, palette: 'pine'}}
  ])
})

/** 读取异常必须保留用户原件，不从旧缓存恢复，也不在后续调整时意外写盘。 */
test('an unreadable desktop file cannot be overwritten by fallback or edits', async t => {
  const page = await open(t, installDesktop, {legacy: {mode: 'dark'}, readError: true})
  assert.deepEqual(await page.evaluate(() => window.calls), ['system'])
  assert.match(await page.locator('#notice').textContent(), /版本/)
  await page.locator('[name=mode][value=dark]').check()
  assert.equal(await page.locator('html').getAttribute('data-mode'), 'dark')
  assert.match(await page.locator('#notice').textContent(), /仅在当前窗口/)
  assert.deepEqual(await page.evaluate(() => window.writes), [])
})

/** 浏览器无更新按钮。桌面默认不联网，可手动检查和保存下次启动的偏好。 */
test('update checks are desktop-only and opt-in', async t => {
  const web = await open(t)
  await web.locator('a[href="#about"]').click()
  assert.equal(await web.locator('#updates').isVisible(), false)
  assert.equal(await web.locator('#build-info').isVisible(), false)
  assert.equal(await web.locator('#diagnostics').isVisible(), false)
  const page = await open(t, installDesktop)
  await page.locator('a[href="#about"]').click()
  assert.equal(await page.locator('#version').textContent(), 'v0.0.1')
  assert.equal(await page.evaluate(() => window.checks), 0)
  await page.locator('#check-update').click()
  assert.match(await page.locator('#update-status').textContent(), /未发现更高的发布版本/)
  await page.locator('[name=autoCheck]').check()
  assert.equal(await page.evaluate(() => window.disk.autoCheck), true)
  assert.equal(await page.evaluate(() => window.checks), 1)
})

/** 日志开关随偏好即时落盘；打开目录调用原生命令；未捕获错误经 IPC 上报且不打断页面。 */
test('logging switch persists, logs folder opens, renderer errors are reported', async t => {
  const page = await open(t, installDesktop)
  await page.locator('a[href="#about"]').click()
  const logging = page.locator('[name=logging]')
  assert.equal(await logging.isVisible(), true)
  assert.equal(await logging.isChecked(), true)
  await logging.uncheck()
  await page.waitForFunction(() => window.disk?.logging === false)
  assert.equal(await page.evaluate(() => window.writes.at(-1).settings.logging), false)
  await logging.check()
  await page.waitForFunction(() => window.disk.logging === true)
  await page.click('#open-logs-dir')
  await page.waitForFunction(() => window.openedLogs === 1)
  assert.match(await page.locator('#diagnostics-status').textContent(), /已在系统文件管理器中打开日志文件夹/)
  await page.evaluate(() => window.dispatchEvent(new ErrorEvent('error', {message: 'boom-test'})))
  await page.waitForFunction(() => window.frontendLogs.some(entry => entry.message.includes('boom-test')))
  assert.equal(await page.evaluate(() => window.frontendLogs.at(-1).level), 'error')
})

/** 原生打开失败时在状态行给出提示，按钮恢复可点。 */
test('open logs directory surfaces a native failure and re-enables the button', async t => {
  const page = await open(t, installDesktop, {openLogsError: true})
  await page.locator('a[href="#about"]').click()
  await page.click('#open-logs-dir')
  await page.waitForFunction(() => document.querySelector('#diagnostics-status')?.textContent.includes('无法打开'))
  assert.equal(await page.locator('#open-logs-dir').isDisabled(), false)
})

/** 关于页固定展示 GitHub/Gitee 仓库与邮箱；桌面端点击经 open_external 转交系统程序且不离开当前页。 */
test('about panel exposes repository and email links through native opener', async t => {
  const page = await open(t, installDesktop)
  await page.locator('a[href="#about"]').click()
  const hrefs = await page.locator('#about-links a[data-external]').evaluateAll(nodes =>
    nodes.map(anchor => anchor.getAttribute('href')))
  assert.deepEqual(hrefs, [
    'https://github.com/ChiangyangNPU/spec-pilot',
    'https://gitee.com/chiangyangNPU/spec-pilot',
    'mailto:chiangyangnpu@163.com'
  ])
  await page.click('#about-links a[href="https://github.com/ChiangyangNPU/spec-pilot"]')
  await page.click('#about-links a[href="https://gitee.com/chiangyangNPU/spec-pilot"]')
  await page.click('#about-links a[href="mailto:chiangyangnpu@163.com"]')
  await page.waitForFunction(() => window.externalLinks.length === 3)
  assert.deepEqual(await page.evaluate(() => window.externalLinks), [
    'https://github.com/ChiangyangNPU/spec-pilot',
    'https://gitee.com/chiangyangNPU/spec-pilot',
    'mailto:chiangyangnpu@163.com'
  ])
  assert.match(page.url(), /\/index\.html$/)
})

/** 普通浏览器没有桌面桥：链接仍以真实 href 渲染，点击保持浏览器原生导航语义。 */
test('about panel links keep native anchors in browser preview', async t => {
  const page = await open(t)
  await page.locator('a[href="#about"]').click()
  const links = page.locator('#about-links a[data-external]')
  assert.equal(await links.count(), 3)
  assert.equal(await links.first().getAttribute('target'), null)
  assert.equal(await page.locator('#about-links a[href^="mailto:"]').count(), 1)
})

/** 无在线更新能力的平台仍可核对发行构建，窄窗口完整显示本地时间且不修改偏好。 */
test('offline build details remain readable without an update source', async function checkOfflineBuild(t) {
  const build = {commit: 'a123456789'.repeat(4), modified: false, builtAt: 1798761600, profile: 'release'}
  const page = await open(t, installDesktop, {build, supported: false, timezoneId: 'Asia/Shanghai'})
  await page.setViewportSize({width: 640, height: 540})
  await page.locator('a[href="#about"]').click()
  await page.locator('#build-info').waitFor({state: 'visible'})
  assert.equal(await page.textContent('#build-commit'), build.commit.slice(0, 12))
  assert.equal(await page.getAttribute('#build-commit', 'title'), build.commit)
  assert.equal(await page.textContent('#build-changes'), '')
  assert.equal(await page.textContent('#build-profile'), 'Release')
  assert.match(await page.textContent('#build-time'), /^2027-01-01 08:00:00 \S+/)
  assert.equal(await page.locator('#build-info').evaluate(el => el.scrollWidth <= el.clientWidth), true)
  assert.equal(await page.isDisabled('#check-update'), true)
  assert.deepEqual(await page.evaluate(() => [window.checks, window.writes]), [0, []])
})

/** 区分本地修改、未知工作树和无 Git 的源码包，时间无效时不显示启动时间。 */
test('build provenance distinguishes modified and unavailable sources', async function checkBuildFallbacks(t) {
  const commit = 'b'.repeat(64)
  for (const [revision, modified, message] of [
    [commit, true, '含未提交修改'], [commit, null, '状态未知'], [null, null, '']
  ]) {
    const build = {commit: revision, modified, builtAt: null, profile: 'debug'}
    const page = await open(t, installDesktop, {build})
    await page.locator('a[href="#about"]').click()
    await page.locator('#build-info').waitFor({state: 'visible'})
    assert.equal(await page.textContent('#build-commit'), revision?.slice(0, 12) ?? '未知')
    assert.equal(await page.textContent('#build-changes'), message)
    assert.equal(await page.textContent('#build-time'), '未知')
    assert.equal(await page.textContent('#build-profile'), 'Debug')
  }
})

/**
 * 关于页按层分组：构建信息紧随版本且独立于更新区，两个开关各归属带操作按钮的分组标题；
 * 分组之间与分组内部都有可见间距和横线，分组标题大于组内行标题，不出现标题紧贴上一行的情况。
 */
test('about page groups build facts and preferences under explicit section headings', async function aboutGrouping(t) {
  const page = await open(t, installDesktop)
  await page.locator('a[href="#about"]').click()
  await page.locator('#build-info').waitFor({state: 'visible'})
  const layout = await page.evaluate(() => {
    const node = selector => document.querySelector(selector)
    const autoCheck = node('[name=autoCheck]').closest('label')
    const logging = node('[name=logging]').closest('label')
    const precedes = (a, b) => Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING)
    const gap = (upper, lower) => Math.round(lower.getBoundingClientRect().top - upper.getBoundingClientRect().bottom)
    const rule = target => parseFloat(getComputedStyle(target).borderTopWidth)
    return {
      buildFirst: precedes(node('#build-info'), node('#about-links')) && !node('#updates').contains(node('#build-info')),
      switchesOwned: node('#updates').contains(autoCheck) && node('#diagnostics').contains(logging),
      buttonsInHeadings: node('#updates .update-header').contains(node('#check-update'))
        && node('#diagnostics .update-header').contains(node('#open-logs-dir')),
      gaps: {
        productToBuild: gap(node('#about .product'), node('#build-info')),
        linksToUpdates: gap(node('#about-links'), node('#updates')),
        statusToAutoCheck: gap(node('#update-status'), autoCheck),
        updatesToDiagnostics: gap(autoCheck, node('#diagnostics')),
        logsToLogging: gap(node('#diagnostics-status'), logging)
      },
      rules: [node('#updates'), autoCheck, node('#diagnostics'), logging].map(rule),
      headingSize: parseFloat(getComputedStyle(node('#update-heading')).fontSize),
      rowTitleSize: parseFloat(getComputedStyle(autoCheck.querySelector('strong')).fontSize)
    }
  })
  assert.equal(layout.buildFirst, true)
  assert.equal(layout.switchesOwned, true)
  assert.equal(layout.buttonsInHeadings, true)
  for (const [name, gap] of Object.entries(layout.gaps)) assert.ok(gap >= 16, `${name} 仅间隔 ${gap}px`)
  assert.ok(layout.gaps.linksToUpdates >= 24 && layout.gaps.updatesToDiagnostics >= 24)
  assert.ok(layout.rules.every(width => width > 0))
  assert.ok(layout.headingSize > layout.rowTitleSize)
})

/** 读取版本失败时提示重新打开应用，空的构建卡与更新区都不显示，仓库链接仍然可用。 */
test('unreadable version hides build facts and updates behind the reopen hint', async t => {
  const page = await open(t, installDesktop, {infoError: true})
  await page.locator('a[href="#about"]').click()
  await page.waitForFunction(() => document.querySelector('#browser-hint').textContent.includes('无法读取应用版本'))
  for (const selector of ['#build-info', '#updates']) assert.equal(await page.locator(selector).isVisible(), false)
  assert.equal(await page.locator('#about-links').isVisible(), true)
})

/** 使用可控时钟验证启动延时和手动优先。自动检查只能产生提示。 */
test('startup checks run once and never install without approval', async t => {
  const disk = {mode: 'system', palette: 'pine', size: 'normal', contrast: false, compact: false, strategy: 'auto', autoCheck: true, logging: true}
  for (const action of ['startup', 'manual', 'disable']) {
    const page = await open(t, installDesktop, {disk, candidate: {version: '0.0.2'}})
    await page.clock.install()
    await page.reload()
    await page.click('#settings-open')
    await page.locator('a[href="#about"]').click()
    if (action === 'manual') await page.locator('#check-update').click()
    if (action === 'disable') await page.locator('[name=autoCheck]').uncheck()
    await page.clock.fastForward(6000)
    assert.equal(await page.evaluate(() => window.checks), action === 'disable' ? 0 : 1)
    assert.deepEqual(await page.evaluate(() => window.installs), [])
    assert.equal(await page.locator('#update-confirm').isVisible(), false)
  }
})

/** 说明是纯文本。稍后不会下载，确认后使用原版本并显示进度，验签失败可重试。 */
test('installation requires confirmation and surfaces progress and errors', async t => {
  const candidate = {version: '0.0.2', notes: '<b>更新说明</b>'}
  const page = await open(t, installDesktop, {candidate, installError: true})
  await page.locator('a[href="#about"]').click()
  await page.locator('#check-update').click()
  assert.equal(await page.locator('#release-notes').textContent(), candidate.notes)
  await page.locator('#install-update').click()
  await page.locator('#update-confirm button[value=cancel]').click()
  assert.deepEqual(await page.evaluate(() => window.installs), [])
  await page.locator('#install-update').click()
  await page.locator('#update-confirm button[value=install]').click()
  await page.waitForSelector('#update-progress[value="35"]')
  assert.deepEqual(await page.evaluate(() => window.installs), ['0.0.2'])
  await page.evaluate(() => window.finishDownload())
  assert.match(await page.locator('#update-status').textContent(), /校验失败/)
  assert.equal(await page.locator('#check-update').isEnabled(), true)
  await page.locator('#check-update').click()
  assert.equal(await page.evaluate(() => window.checks), 2)
})

/** 偏好尚未成功写盘时不得重启，即便用户已明确同意安装。 */
test('failed preference writes block installation', async t => {
  const page = await open(t, installDesktop, {candidate: {version: '0.0.2'}, failFirst: true})
  await page.locator('a[href="#about"]').click()
  await page.locator('[name=autoCheck]').check()
  await page.locator('#check-update').click()
  await page.locator('#install-update').click()
  await page.locator('#update-confirm button[value=install]').click()
  await page.locator('#update-status').filter({hasText: '尚未保存'}).waitFor()
  assert.deepEqual(await page.evaluate(() => window.installs), [])
  assert.equal(await page.locator('[name=autoCheck]').isEnabled(), true)
  await page.keyboard.press('Control+,')
  await page.waitForSelector('#appearance')
})

/** 安装先等待正在进行的保存。确认、写盘与下载期间不能用快捷键或历史导航修改设置。 */
test('installation waits for saved settings and locks navigation until failure', async t => {
  const page = await open(t, installDesktop, {
    candidate: {version: '0.0.2'}, pauseWrite: true, installError: true
  })
  await page.locator('a[href="#about"]').click()
  await page.locator('[name=autoCheck]').check()
  await page.waitForFunction(() => typeof window.finishWrite === 'function')
  await page.locator('#check-update').click()
  await page.locator('#install-update').click()
  await page.keyboard.press('Meta+,')
  await page.keyboard.press('Control+k')
  assert.equal(await page.isVisible('#quick-dialog'),false)
  assert.equal(new URL(page.url()).hash, '')
  assert.equal(await page.isVisible('#about'), true)
  await page.locator('#update-confirm button[value=install]').click()
  await page.locator('#update-status').filter({hasText: '正在确认设置已保存'}).waitFor()
  assert.deepEqual(await page.evaluate(() => window.installs), [])
  assert.equal(await page.locator('[name=autoCheck]').isDisabled(), true)
  await page.keyboard.press('Control+,')
  await page.keyboard.press('Meta+k')
  assert.equal(await page.isVisible('#quick-dialog'),false)
  assert.equal(new URL(page.url()).hash, '')
  assert.equal(await page.isVisible('#about'), true)
  await page.evaluate(() => window.finishWrite())
  await page.waitForSelector('#update-progress[value="35"]')
  assert.equal(await page.evaluate(() => window.disk.autoCheck), true)
  assert.deepEqual(await page.evaluate(() => window.installs), ['0.0.2'])
  await page.evaluate(() => { location.hash = 'strategy' })
  await page.waitForFunction(() => !location.hash)
  await page.keyboard.press('Escape')
  assert.equal(await page.isDisabled('#settings-close'), true)
  assert.equal(await page.isVisible('#about'), true)
  assert.equal(await page.locator('#reset').isVisible(), false)
  assert.equal(await page.getByRole('progressbar').isVisible(), true)
  await page.evaluate(() => window.finishDownload())
  await page.locator('#update-status').filter({hasText: '校验失败'}).waitFor()
  await page.locator('a[href="#reading"]').click()
  assert.equal(await page.locator('#reset').isEnabled(), true)
})

/** 开发环境能看到版本与说明，不能确认安装。服务失败也不能误报已是最新。 */
test('development restrictions and check failures are visible', async t => {
  const dev = await open(t, installDesktop, {candidate: {version: '0.0.2'}, restriction: '开发模式'})
  await dev.locator('a[href="#about"]').click()
  await dev.locator('#check-update').click()
  assert.equal(await dev.locator('#release').isVisible(), true)
  assert.equal(await dev.locator('#install-update').isVisible(), false)
  const offline = await open(t, installDesktop, {checkError: true})
  await offline.locator('a[href="#about"]').click()
  await offline.locator('#check-update').click()
  assert.match(await offline.locator('#update-status').textContent(), /检查网络/)
  assert.equal(await offline.locator('#check-update').isEnabled(), true)
})

/** 仅用户主动检查才读取环境。缺项和长路径按文本显示，失败后清空旧结果并允许重试。 */
test('environment checks are local, explicit and recoverable', async t => {
  const web = await open(t)
  await web.locator('a[href="#environment"]').click()
  await web.waitForSelector('#environment')
  assert.equal(await web.locator('#inspect-environment').isVisible(), false)
  const environment = {git: '/tools/' + 'long'.repeat(40) + '/<b>git</b>', codex: null, docker: null, storageWritable: false}
  const page = await open(t, installDesktop, {environment})
  await page.setViewportSize({width: 640, height: 540})
  await page.locator('a[href="#environment"]').click()
  await page.waitForSelector('#environment')
  assert.equal(await page.evaluate(() => window.inspections), 0)
  assert.equal(await page.locator('#reset').isVisible(), false)
  const button = page.locator('#inspect-environment')
  await button.click()
  assert.equal(await page.locator('#environment-list li').count(), 4)
  assert.equal(await page.locator('#environment-list p').first().textContent(), environment.git)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 640)
  assert.deepEqual(await page.locator('#environment-list span').allTextContents(), ['已找到', '未找到', '未找到', '检查失败'])
  await button.click()
  assert.equal(await page.locator('#environment-list').isVisible(), false)
  assert.match(await page.locator('#environment-status').textContent(), /重试/)
  await button.click()
  assert.equal(await page.locator('#environment-list').isVisible(), true)
  assert.deepEqual(await page.evaluate(() => window.writes), [])
})

/** 原生选择不接收页面路径。取消保留原结果，出错和清除移除旧路径，不能触发偏好写入。 */
test('project preflight preserves cancellation and clears stale results', async t => {
  const web = await open(t, undefined, {home: true})
  await web.locator('a[href="#project"]').click()
  await web.waitForSelector('#project')
  assert.equal(await web.locator('#choose-project').isVisible(), false)
  const project = {
    root: '/project/' + '目录'.repeat(80) + '/<b>demo</b>', git: 'file', buildFiles: ['Cargo.toml'],
    guidance: ['AGENTS.md'], changes: true, documents: ['02-design.md'],
    missing: ['01-srs.md', '03-tasks.md'], skipped: ['03-tasks.md']
  }
  const page = await open(t, installDesktop, {home: true, project})
  await page.setViewportSize({width: 640, height: 540})
  await page.locator('a[href="#project"]').click()
  const button = page.locator('#choose-project')
  await button.click()
  const readPath = page.locator('#project-path')
  assert.equal(await readPath.textContent(), project.root)
  assert.equal(await page.locator('#project-path b').count(), 0)
  assert.match(await page.locator('#project-git').textContent(), /指针/)
  assert.match(await page.locator('#document-count').textContent(), /1 \/ 3/)
  assert.match(await page.locator('#project-documents li').first().textContent(), /01-srs.md未确认/)
  assert.match(await page.locator('#project-skipped').textContent(), /03-tasks/)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 640)
  await button.click()
  assert.equal(await readPath.textContent(), project.root)
  await button.click()
  assert.equal(await readPath.textContent(), '')
  assert.match(await page.locator('#project-status').textContent(), /重新选择/)
  await button.click()
  await page.locator('#clear-project').click()
  assert.equal(await readPath.textContent(), '')
  assert.equal(await page.locator('#project-report').isVisible(), false)
  assert.deepEqual(await page.evaluate(() => window.projects), [{}, {}, {}, {}])
  assert.deepEqual(await page.evaluate(() => window.writes), [])
})

/** 运行只能由桌面用户触发，错误输出按文本展示，重试期间不残留上轮结果。 */
test('probe collects observed status and keeps the command outside the page', async t => {
  const preview = await open(t)
  await preview.locator('a[href="#environment"]').click()
  assert.equal(await preview.locator('#probe').isVisible(), false)
  const page = await open(t, installDesktop)
  await page.locator('a[href="#environment"]').click()
  assert.deepEqual(await page.evaluate(() => window.probes), [])
  await page.locator('#run-probe').click()
  await page.waitForSelector('#cancel-probe:enabled')
  assert.deepEqual(await page.evaluate(() => window.probes), [['onStarted']])
  await page.evaluate(() => window.finishProbe({outcome: {kind: 'exited', code: 2}, elapsedMs: 2013, stderr: '<b>换行</b>'}))
  await page.waitForSelector('#probe-output')
  assert.equal(await page.locator('#probe-status').textContent(), '退出码 2 · 耗时 2013 毫秒')
  assert.equal(await page.locator('#probe-output').textContent(), '<b>换行</b>')
  assert.equal(await page.locator('#probe-output b').count(), 0)
  await page.locator('#run-probe').click()
  assert.equal(await page.locator('#probe-output').textContent(), '')
  await page.evaluate(() => window.finishProbe({outcome: {kind: 'timedOut'}, elapsedMs: 8001}))
  await page.waitForSelector('#run-probe')
  assert.match(await page.locator('#probe-status').textContent(), /超时/)
})

/** 首次取消失败仍可重试。迟到的取消回执不能覆盖新请求，编号零也可以取消。 */
test('probe cancels the matching run and ignores a late acknowledgement', async t => {
  const page = await open(t, installDesktop, {pauseCancel: true, cancelError: true})
  await page.locator('a[href="#environment"]').click()
  await page.locator('#run-probe').click()
  await page.locator('#cancel-probe').click()
  await page.waitForSelector('#cancel-probe:enabled')
  assert.match(await page.locator('#probe-status').textContent(), /未送达/)
  await page.locator('#cancel-probe').click()
  assert.deepEqual(await page.evaluate(() => window.cancelled), [0, 0])
  await page.evaluate(() => window.finishProbe({outcome: {kind: 'cancelled'}, elapsedMs: 120}))
  await page.waitForSelector('#run-probe')
  assert.match(await page.locator('#probe-status').textContent(), /已取消/)
  await page.locator('#run-probe').click()
  await page.evaluate(() => window.finishCancel(true))
  assert.match(await page.locator('#probe-status').textContent(), /正在运行/)
  await page.evaluate(() => window.finishProbe({outcome: {kind: 'exited', code: 0}, elapsedMs: 100}))
  await page.waitForSelector('#run-probe')
  assert.match(await page.locator('#probe-status').textContent(), /^退出码 0 ·/)
  assert.deepEqual(await page.evaluate(() => window.writes), [])
})

/** 运行准入失败时给出提示并恢复启动按钮。 */
test('probe rejects concurrent launches visibly', async t => {
  const page = await open(t, installDesktop, {probeError: true})
  await page.locator('a[href="#environment"]').click()
  await page.locator('#run-probe').click()
  await page.waitForSelector('#run-probe')
  assert.match(await page.locator('#probe-status').textContent(), /已有自检/)
  assert.equal(await page.locator('#cancel-probe').isVisible(), false)
})

/** 历史只按需读取，保留未知中断。读取失败必须清空旧行，运行期间不能并发读取。 */
test('probe history preserves unknown outcomes and clears stale records', async t => {
  const history = [
    {id: 2, startedMs: 10000, outcome: {kind: 'cancelled'}, elapsedMs: 120},
    {id: 1, startedMs: 9000, outcome: null, elapsedMs: null}
  ]
  const page = await open(t, installDesktop, {history})
  await page.locator('a[href="#environment"]').click()
  assert.equal(await page.evaluate(() => window.historyQueries), 0)
  await page.locator('#probe-history').click()
  const rows = page.locator('#probe-records li')
  await rows.first().waitFor()
  assert.equal(await rows.count(), 2)
  assert.match(await rows.first().textContent(), /已取消 · 120 毫秒/)
  assert.match(await rows.last().textContent(), /中断 · 结果未知/)
  await page.locator('#probe-history').click()
  await page.waitForSelector('#probe-records', {state: 'hidden'})
  assert.equal(await rows.count(), 0)
  assert.match(await page.locator('#history-status').textContent(), /其他窗口/)
  await page.locator('#run-probe').click()
  assert.equal(await page.locator('#probe-history').isDisabled(), true)
  await page.evaluate(() => window.finishProbe({outcome: {kind: 'exited', code: 2}, elapsedMs: 2010, saved: false}))
  await page.waitForSelector('#probe-warning')
  assert.match(await page.locator('#probe-status').textContent(), /退出码 2/)
  assert.match(await page.locator('#probe-warning').textContent(), /未能保存/)
  await page.locator('#probe-history').click()
  await rows.first().waitFor()
  assert.equal(await rows.count(), 2)
})
/** 两个动作分开触发，只传权限意图与通道。连接成功不能显示模型验证成功。 */
test('Codex connection and paid probe require separate actions', async function checkCodex(t) {
  const page = await open(t, installDesktop)
  await page.click('a[href="#environment"]')
  assert.deepEqual(await page.evaluate(() => window.codex), [])
  await page.click('[data-model=no]')
  await page.waitForSelector('#stop-codex:not([hidden])')
  await page.click('#stop-codex')
  await page.waitForFunction(() => document.querySelector('#codex-state').textContent === '已取消')
  await page.click('[data-model=yes]')
  await page.waitForFunction(() => document.querySelector('#codex-state').textContent.includes('固定回复已核对'))
  assert.deepEqual(await page.evaluate(() => window.codex), [false, 0, true])
})
/** 四处执行器下拉都提供 DeepSeek Harness；连接检查把它原样交给桌面命令，结果行显示执行器名称。 */
test('DeepSeek Harness is offered by every provider picker and reaches the connection check', async function harnessPicker(t) {
  const page = await open(t, installDesktop)
  for (const id of ['#recipe-provider', '#agent-provider', '#pipe-provider', '#check-provider']) {
    assert.deepEqual(await page.locator(`${id} option`).evaluateAll(options => options.map(option => option.value)),
      ['Codex', 'Claude', 'Gemini', 'DeepSeek'])
  }
  await page.click('a[href="#environment"]')
  await page.selectOption('#check-provider', 'DeepSeek')
  await page.click('[data-model=yes]')
  await page.waitForFunction(() => document.querySelector('#codex-state').textContent.includes('固定回复已核对'))
  assert.equal(await page.evaluate(() => window.codexProvider), 'DeepSeek')
  assert.match(await page.textContent('#codex-state'), /DeepSeek Harness 0\.180\.0 · 固定回复已核对/)
})
/** 预检不触发执行。只有用户查阅记录后才会携带已知版本发起重试。 */
test('project attempts are scoped and versioned', async function projectHistory(t) {
  const project = {selection: 0, root: '/demo', git: 'absent', buildFiles: [], guidance: [], documents: [], missing: [], skipped: []}
  const page = await open(t, installDesktop, {home: true, project})
  await page.click('a[href="#project"]')
  await page.click('#choose-project')
  assert.deepEqual(await page.evaluate(() => window.runCalls), [])
  await page.click('#load-runs')
  await page.click('#retry-node')
  await page.waitForSelector('#retry-node', {state: 'hidden'})
  const calls = await page.evaluate(() => window.runCalls)
  assert.deepEqual(calls[0], {selection: 0, action: null, before: null})
  assert.equal(calls[1].action.expected, 2)
  assert.equal(calls[1].action.retry, true)
  assert.equal(calls[1].action.node, 'inventory')
  await page.click('#contracts')
  const inspected = await page.evaluate(() => window.runCalls.at(-1))
  assert.equal(inspected.action.node, 'contracts')
  assert.equal(inspected.action.expected, 4)
  assert.deepEqual(Object.keys(inspected.action).sort(), ['command', 'expected', 'node', 'retry'])
  assert.equal(await page.locator('#project-runs li b').count(), 0)
  assert.match(await page.locator('#project-runs ol').textContent(), /检查结束/)
})
/** 演练只提交固定情景，活动缺陷需要单独的非空指引，项目历史按文本展示。 */
test('repair rehearsal is isolated from real guidance', async function repairGuidance(t) {
  const project = {selection: 5, root: '/test', git: 'absent', buildFiles: [], guidance: [], documents: [], missing: [], skipped: []}
  const repairs = [{run: 8, rounds: ['<b>第五轮</b>'], state: {phase: 'Tripped', failed: ['TC-1'], version: 6, cycle: 1, failures: 5, unresolved: 0}}]
  const page = await open(t, installDesktop, {project, repairs})
  await page.setViewportSize({width: 640, height: 540})
  await page.click('a[href="#strategy"]')
  await page.click('[data-scenario=budget]')
  await page.waitForSelector('#repair-preview li')
  assert.match(await page.locator('#repair-preview ol').textContent(), /已熔断/)
  assert.deepEqual(await page.evaluate(() => window.runCalls), [])
  await page.click('#settings-close')
  await page.click('a[href="#project"]')
  await page.click('#choose-project')
  await page.click('#load-runs')
  const button = page.locator('#active-repairs button')
  await button.waitFor()
  assert.equal(await page.locator('#active-repairs b').count(), 0)
  await page.fill('#active-repairs textarea', '  ')
  assert.equal(await button.isDisabled(), true)
  await page.fill('#active-repairs textarea', '核对输入边界')
  await button.click()
  await page.waitForSelector('#active-repairs button', {state: 'hidden'})
  const call = await page.evaluate(() => window.runCalls.at(-1))
  assert.equal(call.guidance.expected, 6)
  assert.equal(call.guidance.run, 8)
  assert.equal(call.guidance.text, '核对输入边界')
  assert.equal(call.action, undefined)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 640)
  assert.deepEqual(await page.evaluate(() => window.writes), [])
})

/** 默认首页共用目录、主题和预检状态，目录切换取消后不丢失上下文。 */
test('workbench is the default and shares project and appearance', async function workbench(t) {
  const project = {selection: 0, root: '/工作/<b>工程', git: 'absent', buildFiles: [], guidance: [], documents: ['01-srs.md'], missing: ['02-design.md'], skipped: []}
  const page = await open(t, installDesktop, {home: true, project})
  await page.setViewportSize({width: 640, height: 540})
  await page.click('#home-open')
  assert.equal(await page.textContent('#home-name'), '<b>工程')
  assert.equal(await page.textContent('#home-total'), '1 / 2')
  await page.evaluate(() => document.getElementById('theme-toggle').click())
  await page.waitForSelector('html[data-mode=dark]')
  await page.click('#home-open')
  assert.equal(await page.textContent('#context'), '<b>工程')
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 640)
  await page.click('[data-page=project]')
  await page.click('#clear-project')
  await page.click('a[href="#home"]')
  assert.equal(await page.isVisible('#home-summary'), false)
  assert.equal(await page.textContent('#home-path').then(text => text.includes('工程')), false)
  assert.equal(await page.isChecked('[name=mode][value=dark]'), true)
})

/** 运行使用独立版本。新建冻结策略，暂停与恢复绑定上次显示的版本。 */
test('run center pins policy and resets on project change', async function center(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('#toggle-flow')
  await page.waitForFunction(() => document.querySelector('#toggle-flow').textContent === '恢复')
  assert.match(await page.textContent('#home-flow'), /已暂停/)
  await page.click('#toggle-flow')
  await page.waitForSelector('#flow-events details:nth-of-type(3)')
  assert.deepEqual(await page.evaluate(() => window.controls.map(req => req.expected)), [0, 1, 2])
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  assert.equal(await page.textContent('#flow-events'), '')
})

/** 提供带代次零的空工作区，供工作台不同入口共用。 */
function sampleProject() {
  return {selection: 0, root: '/demo', git: 'absent', buildFiles: [], guidance: [], documents: [], missing: [], skipped: []}
}

/** 切换页面保留输入，保存草稿没有发布权限，发布与读取历史均只传固定字段。 */
test('editor separates draft, history and explicit publish', async function editor(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#editor"]')
  await page.fill('#srs', '## 需求\n<b>原文</b>')
  await page.click('a[href="#center"]')
  await page.click('a[href="#editor"]')
  assert.equal(await page.locator('#srs-preview b').count(), 0)
  assert.match(await page.textContent('#srs-preview'), /<b>/)
  await page.click('#save-draft')
  assert.equal(await page.evaluate(() => window.edit.publish), false)
  await page.click('#publish-srs')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => window.edit?.publish)
  const edit = await page.evaluate(() => window.edit)
  assert.deepEqual(edit, {text: '## 需求\n<b>原文</b>', publish: true, generation: 1, base: 'old'})
  await page.selectOption('#revisions', '1')
  await page.waitForFunction(() => document.querySelector('#srs').value === '旧版')
  assert.match(await page.textContent('#srs-original'), /需求/)
})

/** 审批提交时绑定当前原文，不接受空意见，缺少下游材料时只能退回。 */
test('approval sends only an explicit decision on a visible revision', async function approval(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#review"]')
  await page.click('#approve-stage')
  assert.match(await page.textContent('#review-status'), /填写/)
  await page.fill('#review-note', '核对环境')
  await page.click('#approve-stage')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#approve-stage:disabled')
  const vote = await page.evaluate(() => window.vote)
  assert.deepEqual(vote.scope,{project:'sample',run:1,template:3})
  assert.deepEqual(Object.keys(vote).sort(),['accept','command','expected','note','revision','scope'])
  assert.equal(vote.revision, 'abc')
  assert.equal(vote.note, '核对环境')
  assert.equal(vote.accept, true)
  assert.equal(vote.expected, 1)
  assert.match(await page.textContent('#review-issues'), /缺少/)
  assert.equal(await page.locator('#review-material b').count(), 0)
})

/** 明暗窄屏下核对文件范围。确认框关闭前刷新、项目切换均使此前决定失效。 */
test('visible evidence follows the selected project and refresh invalidates a pending vote', async function evidence(t) {
  const page = await open(t, installDesktop, {home:true, project:sampleProject()})
  await page.setViewportSize({width:680,height:760})
  await page.click('#home-open')
  await page.click('a[href="#review"]')
  await page.click('#review-count')
  for (const colorScheme of ['light','dark']) {
    await page.emulateMedia({colorScheme})
    assert.match(await page.textContent('#review-files'),/docs\/01-srs\.md · 12 字节/)
    assert.match(await page.textContent('#review-identity'),/本机用户 local/)
    assert.equal(await page.locator('#review-evidence').evaluate(node => node.scrollWidth<=node.clientWidth),true)
  }
  await page.fill('#review-note','旧意见')
  await page.click('#approve-stage')
  await page.waitForSelector('#decision[open]')
  await page.evaluate(() => document.querySelector('#review-refresh').click())
  await page.click('#decision button[value=accept]')
  assert.equal(await page.evaluate(() => window.vote),null)
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  assert.equal(await page.textContent('#review-evidence').then(text => text.trim()),'')
  assert.equal(await page.inputValue('#review-note'),'')
})

/** 用阶段退回和评审两个历史帧验证原阶段、纯文本展示、旧记录标识和独立回放。 */
test('audit distinguishes a decision from a model review during replay', async function auditHistory(t) {
  const page = await open(t, installDesktop, {home:true,project:sampleProject()})
  /** 提供同一次运行的不同来源，故意让事件结果阶段与决定发生阶段不一致。 */
  await page.evaluate(function history() {
    const flow = {run:1,stage:'Requirements',status:'Active',strategy:'Automatic'}
    const scope = {project:'sample',run:1,template:0}
    const action = {kind:'Decision',accept:false,files:[{name:'<b>文件</b>',bytes:10,revision:'abc'}]}
    const decision = {stage:'Design',scope,actor:{kind:'Local',id:'user'},action}
    const review = {stage:'Design',scope,actor:{kind:'Agent',provider:'Claude',role:'Tester',reviewing:true},action:{kind:'Settlement'}}
    const events = [decision,review,null].map((audit,index) => ({seq:3-index,flow,detail:'历史',at:1,audit}))
    window.timeline = {version:3,current:flow,events}
  })
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.locator('#flow-events summary').first().click()
  assert.match(await page.textContent('#flow-events'),/设计阶段 · 退回 · 本机用户 user/)
  assert.match(await page.textContent('#flow-events'),/旧版记录 · 操作者未知/)
  assert.equal(await page.locator('#flow-events b').count(),0)
  await page.locator('#flow-events details button').first().click()
  await page.waitForSelector('#replay-detail')
  assert.match(await page.textContent('#replay-detail'),/<b>文件<\/b>/)
  await page.click('#replay-prev')
  assert.match(await page.textContent('#replay-detail'),/Claude · 测试 · 独立评审/)
  assert.doesNotMatch(await page.textContent('#replay-detail'),/本机用户 user/)
})

/** 文本在任务完成前可见。取消编号零、项目锁和迟到输出需独立保护。 */
test('agent streams plain text before cancellation and ignores late messages', async function stream(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('a[href="#agent"]')
  await page.fill('#agent-input', '检查说明')
  await page.click('#agent-send')
  await page.waitForSelector('#agent-cancel')
  assert.equal(await page.textContent('#agent-output'), '<b>回复</b>')
  assert.equal(await page.locator('#agent-output b').count(), 0)
  assert.equal(await page.isDisabled('#home-open'), true)
  await page.click('a[href="#home"]')
  assert.match(await page.textContent('#activity'),/Agent · 执行中/)
  await page.click('#activity')
  await page.waitForSelector('#agent-cancel:focus')
  await page.click('#agent-cancel')
  await page.waitForSelector('#agent-cancel', {state: 'hidden'})
  assert.equal(await page.isVisible('#activity'),false)
  await page.evaluate(() => window.stream.onmessage('迟到'))
  assert.equal(await page.textContent('#agent-output'), '<b>回复</b>')
  assert.deepEqual(await page.evaluate(() => window.codex), [0])
  assert.match(await page.textContent('#agent-status'), /Cancelled/)
})

/** 模板只能提交所见修订与明确核对的任务。造假的命令输出不解释为 HTML。 */
test('pipeline binds review and streams host observations', async function pipeline(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.setViewportSize({width: 640, height: 540})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  await page.click('#pipe-start')
  assert.match(await page.textContent('#pipe-status'), /逐项/)
  await page.fill('#pipe-text', 'fn main() {}')
  await page.click('#pipe-publish')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => window.change?.index === 8)
  assert.deepEqual(await page.evaluate(() => window.change), {index: 8, revision: 'first', body: 'fn main() {}'})
  await page.check('#pipe-tasks input')
  await page.fill('#pipe-note', '核对实现与工时')
  await page.click('#pipe-start')
  await page.waitForSelector('#pipe-cancel')
  assert.equal(await page.locator('#pipe-log b').count(), 0)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 640)
  const review = await page.evaluate(() => window.lastReview)
  assert.deepEqual(review, {revision: 'second', tasks: ['T1'], note: '核对实现与工时', cause: ''})
  await page.click('a[href="#home"]')
  assert.match(await page.textContent('#activity'),/流水线 · 执行中/)
  await page.click('#activity')
  await page.waitForSelector('#pipe-cancel:focus')
  await page.click('#pipe-cancel')
  await page.waitForSelector('#pipe-cancel', {state: 'hidden'})
  assert.match(await page.textContent('#pipe-status'), /取消/)
  assert.equal(await page.isVisible('#activity'),false)
  assert.equal(await page.isDisabled('#home-open'), false)
})

/** 拒绝替换文件必须保留输入，不向原生层发送发布请求。 */
test('pipeline preserves an unpublished change on dialog cancellation', async function preserve(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  await page.fill('#pipe-text', '未发布')
  await page.selectOption('#pipe-file', '7')
  await page.click('#decision button[value=cancel]')
  await page.waitForFunction(() => document.querySelector('#pipe-file').value === '8')
  assert.equal(await page.inputValue('#pipe-text'), '未发布')
  assert.equal(await page.evaluate(() => window.change), undefined)
})

/** 准备提示不会发送，已完成的模型文本只能进入草稿，不能直接发布。 */
test('agent proposal stays unpublished until a user decision', async function proposal(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('a[href="#editor"]')
  await page.fill('#srs', '输出参数')
  await page.click('#srs-compose')
  await page.waitForSelector('#agent')
  assert.match(await page.inputValue('#agent-input'), /输出参数/)
  assert.equal(await page.evaluate(() => window.stream), undefined)
  await page.click('#agent-send')
  await page.evaluate(() => window.codexDone({status: 'Completed', version: '0.180.0', body: '<b>回复</b>'}))
  await page.waitForSelector('#agent-output[data-completed=true]')
  await page.click('a[href="#editor"]')
  await page.click('#srs-insert')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => document.querySelector('#srs').value.includes('回复'))
  assert.equal(await page.evaluate(() => window.edit), null)
  assert.match(await page.textContent('#editor-status'), /尚未保存/)
})

/** 清单只读，主入口以外的模块使用宿主快照生成的编号。 */
test('cargo template exposes reviewed modules and protects manifest', async function cargoView(t) {
  const cargo = {version: 1, run: 1, stage: 'Implementation', revision: 'cargo1', package: 'demo',
    names: ['约束', '需求', '设计', '任务', '用例', '说明', '报告', 'README.md', 'apps/demo/src/main.rs', 'Cargo.toml', 'core/src/lib.rs', 'core/Cargo.toml'],
    files: ['', '', '', '', '', '', '', '', 'fn main() {}', '[workspace]', 'pub fn run() {}', '[package]'],
    editable: [5, 7, 8, 10], tasks: ['T1'], repair: {phase: 'Empty'}, behavior: true}
  const page = await open(t, installDesktop, {home: true, project: sampleProject(), cargo})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  await page.selectOption('#pipe-file', '9')
  assert.equal(await page.isVisible('#pipe-publish'), false)
  assert.match(await page.textContent('#pipe-title'), /Cargo · demo/)
  await page.selectOption('#pipe-file', '11')
  assert.match(await page.textContent('#pipe-help'), /工作区/)
  assert.equal(await page.isVisible('#pipe-stage'), false)
  await page.selectOption('#pipe-file', '10')
  assert.equal(await page.inputValue('#pipe-text'), 'pub fn run() {}')
  assert.equal(await page.isVisible('#pipe-publish'), true)
})

/** 锁文件与外部库均为只读，不能作为项目源码暂存或交给作者。 */
test('vendored Cargo inputs are read only and clearly labelled', async function vendorView(t) {
  const cargo = {version:1,run:1,stage:'Implementation',revision:'vendored',package:'echo',
    names:['约束','需求','设计','任务','用例','说明','报告','README.md','src/main.rs','Cargo.lock','Cargo.toml','vendor/itoa/src/lib.rs'],
    files:['','','','','','','','','fn main(){}','version = 4','[package]','pub fn run(){}'],
    editable:[5,7,8],tasks:['T1'],repair:{phase:'Empty'},behavior:true}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),cargo})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  for (const index of ['9','11']) {
    await page.selectOption('#pipe-file',index)
    assert.match(await page.textContent('#pipe-help'),/第三方材料只读/)
    assert.equal(await page.locator('#pipe-text').isEditable(),false)
    assert.equal(await page.isVisible('#pipe-stage'),false)
    assert.equal(await page.isVisible('#pipe-publish'),false)
  }
})

/** 超过窗口可编辑上限的文件只报告名称与大小：只读、不能暂存或发布；上限之内的文件照常编辑。 */
test('oversized project files stay read only in the workbench', async function oversizedFile(t) {
  const cargo = {version:1,run:1,stage:'Implementation',revision:'big',package:'echo',
    names:['约束','需求','设计','任务','用例','说明','报告','README.md','src/main.rs','src/table.rs'],
    files:['','','','','','','','','fn main(){}',''],editable:[5,7,8,9],tasks:['T1'],repair:{phase:'Empty'},behavior:true,oversized:[[9,5242880]]}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),cargo})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  // 先选中再核对标签：文件下拉框在页面读取完成后才填充，直接读取文字会与加载竞争。
  await page.selectOption('#pipe-file','9')
  assert.equal(await page.locator('#pipe-file option:checked').textContent(),'src/table.rs · 过大')
  assert.equal(await page.inputValue('#pipe-text'),'')
  assert.equal(await page.locator('#pipe-text').isEditable(),false)
  assert.match(await page.textContent('#pipe-help'),/5242880 字节/)
  assert.match(await page.textContent('#pipe-help'),/4 MiB/)
  assert.equal(await page.isVisible('#pipe-insert'),false)
  assert.equal(await page.isVisible('#pipe-stage'),false)
  assert.equal(await page.isVisible('#pipe-publish'),false)
  await page.selectOption('#pipe-file','8')
  assert.equal(await page.locator('#pipe-text').isEditable(),true)
  assert.equal(await page.isVisible('#pipe-publish'),true)
})

/** 需求文档超过窗口可编辑上限时不载入窗口，编辑与发布入口全部停用，磁盘文件不受影响。 */
test('oversized requirement is withheld from the editor', async function oversizedSrs(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),oversizedRequirement:9437184})
  await page.click('#home-open')
  await page.click('a[href="#editor"]')
  await page.waitForFunction(() => document.querySelector('#editor-status').textContent.includes('9437184 字节'))
  assert.equal(await page.inputValue('#srs'),'')
  for (const id of ['#srs','#publish-srs','#save-draft','#revisions','#srs-template','#srs-compose','#srs-insert']) assert.equal(await page.isDisabled(id),true,id)
  assert.equal(await page.evaluate(() => window.edit), null)
})

/** 超过窗口可编辑上限的输入在保存前就提示，不会留下重开时无法载入的草稿。 */
test('oversized requirement input is reported before saving', async function oversizedInput(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#editor"]')
  await page.fill('#srs','短需求')
  assert.doesNotMatch(await page.textContent('#editor-status'),/4 MiB/)
  await page.fill('#srs','长'.repeat(1400000))
  assert.match(await page.textContent('#editor-status'),/4200000 字节，超过窗口可编辑的 4 MiB/)
})

/** 评审和修订使用原始任务，独立意见不得成为可写候选，取消不清空已完成作者结果。 */
test('role handoff keeps author and reviewer text separate', async function handoff(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('a[href="#editor"]')
  await page.fill('#srs', '需求目标')
  await page.click('#srs-compose')
  assert.equal(await page.inputValue('#agent-role'), 'Analyst')
  /** 完成本轮模拟会话并等待版本刷新，返回本次实际派发的任务。 */
  async function finish(button, body) {
    await page.click(button)
    await page.waitForSelector('#agent-cancel')
    await page.evaluate(text => window.codexDone({status: 'Completed', body: text}), body)
    await page.waitForFunction(() => !document.querySelector('#agent-send').disabled)
    return page.evaluate(() => window.assignment)
  }
  const initial = await finish('#agent-send', '作者初稿')
  await page.fill('#agent-input', '无关任务')
  const review = await finish('#agent-peer', '<img>补充标准')
  assert.deepEqual(review, {...initial, candidate: '作者初稿'})
  assert.equal(await page.locator('#agent-feedback img').count(), 0)
  assert.equal(await page.textContent('#agent-draft'), '作者初稿')
  const revise = await finish('#agent-revise', '作者修订')
  assert.deepEqual(revise, {...review, feedback: '<img>补充标准'})
  await page.click('#agent-peer')
  await page.click('#agent-cancel')
  await page.waitForFunction(() => !document.querySelector('#agent-send').disabled)
  assert.equal(await page.textContent('#agent-draft'), '作者修订')
  await page.click('a[href="#editor"]')
  await page.click('#srs-insert')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => document.querySelector('#srs').value === '作者修订')
  assert.equal(await page.evaluate(() => window.edit), null)
})

/** 比较发生在写入前，拒绝或磁盘漂移不丢草稿，不把源码解释为网页。 */
test('review pages preserve drafts and reject stale input', async function diff(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.setViewportSize({width: 640, height: 540})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  const text = '<b>示例</b>\n'.repeat(130) + '末行'
  await page.fill('#pipe-text', text)
  await page.click('#pipe-publish')
  await page.waitForSelector('#changes')
  assert.equal(await page.locator('#changes-lines b').count(), 0)
  assert.equal(await page.locator('#changes-lines > div').count(), 100)
  assert.equal(await page.evaluate(() => window.change), undefined)
  await page.click('#changes-next')
  assert.match(await page.textContent('#changes-lines'), /末行无换行/)
  await page.keyboard.press('Escape')
  await page.waitForSelector('#decision', {state: 'hidden'})
  assert.equal(await page.inputValue('#pipe-text'), text)
  await page.evaluate(() => { window.drift = true })
  await page.click('#pipe-publish')
  await page.waitForFunction(() => document.querySelector('#pipe-status').textContent.includes('已变化'))
  assert.equal(await page.evaluate(() => window.change), undefined)
  assert.equal(await page.evaluate(() => publicationText('a\r\n', 'a\nb\n')), 'a\r\nb\r\n')
})

/** 需求变更只取当前矩阵版本，删除仍显示旧引用，换页、错误和迟到结果不泄露历史。 */
test('impact compares only the selected trace revision and clears stale content', async function impactView(t) {
  const row = {modules:['M-1'],interfaces:['IF-1'],tasks:['T1'],code:['T1 · src/main.rs:1'],cases:{'TC-1':null},gaps:[]}
  const trace = {run:1,revision:'current01',issues:[],rows:[]}
  const impact = {files:['docs/01-srs.md'],context:true,changes:[
    {requirement:'FR-1',before:'<b>旧</b>',previous:row,current:null,after:null},
    {requirement:'FR-2',before:null,previous:null,current:row,after:'新需求'}
  ]}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),trace,impact})
  await page.setViewportSize({width:640,height:640})
  await page.click('#home-open')
  await page.click('a[href="#trace"]')
  await page.click('#impact summary')
  await page.click('#impact-load')
  await page.waitForSelector('#impact-result details')
  assert.deepEqual(await page.evaluate(() => window.impactRequest),{event:null,base:null,revision:'current01',selection:0})
  assert.match(await page.textContent('#impact-result'),/FR-1 · 移除[\s\S]*src\/main.rs:1[\s\S]*FR-2 · 新增/)
  assert.equal(await page.locator('#impact-result b').count(),0)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await page.fill('#impact-base','99')
  await page.click('#impact-load')
  await page.waitForFunction(() => document.querySelector('#impact-status').textContent.includes('可核验'))
  assert.equal(await page.textContent('#impact-result'),'')
  await page.fill('#impact-base','2')
  await page.evaluate(() => {window.deferImpact=true})
  await page.click('#impact-load')
  await page.waitForFunction(() => !!window.answerImpact)
  await page.click('a[href="#home"]')
  await page.waitForSelector('#home:not([hidden])')
  await page.evaluate(value => window.answerImpact({...value,base:2,event:null,revision:'current01'}),impact)
  assert.equal(await page.textContent('#impact-result'),'')
  assert.equal(await page.inputValue('#impact-base'),'')
})

/** 按具体任务反查需求，共享用例只计一次。切换历史失败时禁止沿用旧矩阵。 */
test('traceability distinguishes live and archived evidence', async function traceView(t) {
  const shared = {requirement: 'FR-1', title: '<b>回显</b>', line: 2, criteria: ['AC-1'], modules: ['M-1'],
    interfaces: ['IF-1'], tasks: ['T1'], code: ['T1 · src/lib.rs:1'], cases: {'TC-1': true}, gaps: []}
  const trace = {run: 1, revision: 'current01', execution: 'run-1-attempt-3', issues: ['需要重试'],
    rows: [shared, {...shared, requirement: 'NFR-2', title: '耗时', tasks: ['T2'], code: [], gaps: ['未关联'],
      cases: {'TC-1': true, 'TC-2': false, 'TC-3': null}}]}
  const page = await open(t, installDesktop, {home: true, project: sampleProject(), trace, impact: {changes: [], files: []}})
  await page.setViewportSize({width: 640, height: 540})
  /** 建立可打开矩阵的归档事件，无磁盘与模型副作用。 */
  await page.evaluate(function deliveryEvent() {
    const flow = {run: 1, status: 'Delivered', strategy: 'Automatic', stage: 'Test'}
    window.timeline = {version: 8, current: flow, events: [{seq: 8, flow, detail: '交付', at: 1}]}
  })
  await page.click('#home-open')
  await page.click('a[href="#trace"]')
  await page.waitForSelector('#trace-body')
  assert.equal(await page.textContent('#trace-passed'), '1 / 3')
  assert.equal(await page.locator('#trace-rows b').count(), 0)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 640)
  await page.fill('#trace-search', 'src/lib.rs')
  assert.equal(await page.locator('#trace-rows tr').count(), 1)
  await page.fill('#trace-search', '')
  for (const mode of ['gaps', 'missing', 'failed']) {
    await page.selectOption('#trace-filter', mode)
    assert.equal(await page.locator('#trace-rows tr').count(), 1)
    assert.match(await page.textContent('#trace-rows'), /NFR-2/)
  }
  await page.click('a[href="#center"]')
  await page.click('#flow-events summary')
  await page.getByRole('button', {name: '查看交付矩阵'}).click()
  await page.waitForSelector('#trace-body')
  assert.match(await page.textContent('#trace-status'), /历史交付 · 事件 #8/)
  assert.deepEqual(await page.evaluate(() => window.traceRequest), {event: 8, selection: 0})
  await page.click('#impact summary')
  await page.fill('#impact-base','2')
  await page.click('#impact-load')
  await page.waitForFunction(() => document.querySelector('#impact-status').textContent.includes('验收 #2 → 验收 #8'))
  assert.deepEqual(await page.evaluate(() => window.impactRequest), {event:8,base:2,revision:'current01',selection:0})
  await page.evaluate(() => { window.traceFailure = true })
  await page.click('#trace-refresh')
  await page.waitForSelector('#trace-body', {state: 'hidden'})
  assert.equal(await page.locator('#trace-rows tr').count(), 0)
  await page.evaluate(() => { window.traceFailure = false })
  await page.click('#trace-live')
  await page.waitForSelector('#trace-body')
  assert.match(await page.textContent('#trace-status'), /工作区/)
})

/** 一次调度交给 Rust，拒绝最后一轮后评审仍与初稿配对，前端不能擅自补发。 */
test('agent schedule preserves a reviewed draft on refusal', async function scheduled(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('a[href="#agent"]')
  await page.fill('#agent-input', '核对入口')
  await page.click('#agent-schedule')
  await page.waitForSelector('#agent-revise:enabled')
  assert.equal(await page.textContent('#agent-draft'), '完整初稿')
  assert.equal(await page.textContent('#agent-feedback'), '需要修订')
  assert.match(await page.textContent('#agent-status'), /2 \/ 3/)
  assert.equal(await page.evaluate(() => window.queued), 1)
  assert.equal(await page.evaluate(() => window.assignment), undefined)
})

/** 多份编辑跨文件保留，取消第二项时不写盘，全部审阅及整组确认后只送一次请求。 */
test('review a staged batch before one publication', async function batchReview(t) {
  const page = await open(t, installDesktop, {home: true, project: sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  await page.fill('#pipe-text', 'fn main() {}')
  await page.click('#pipe-stage')
  await page.selectOption('#pipe-file', '7')
  await page.fill('#pipe-text', '新指南')
  await page.click('#pipe-stage')
  await page.click('#pipe-list button:first-child')
  assert.equal(await page.inputValue('#pipe-text'), 'fn main() {}')
  await page.click('#pipe-start')
  assert.match(await page.textContent('#pipe-status'), /请先发布文件/)
  assert.equal(await page.evaluate(() => typeof window.cancelExecution), 'undefined')
  const accept = '#decision button[value=accept]'
  await page.click('#pipe-submit')
  await page.click(accept)
  await page.click('#decision button[value=cancel]')
  assert.equal(await page.evaluate(() => window.batch), undefined)
  await page.click('#pipe-submit')
  await page.click(accept)
  await page.click(accept)
  assert.equal(await page.evaluate(() => window.batch), undefined)
  await page.click(accept)
  await page.waitForSelector('#pipe-batch', {state:'hidden'})
  assert.deepEqual(await page.evaluate(() => window.batch), [
    {index: 8, revision:'first', body:'fn main() {}'}, {index:7, revision:'first', body:'新指南'}
  ])
})

/** 已冻结版本不会被最新修改替代。只送勾选引用，角色切换、交接和再次起草不得串用。 */
test('project knowledge versions are pinned and references are explicit', async function knowledge(t) {
  const page = await open(t, installDesktop, {home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('a[href="#knowledge"]')
  await page.fill('#knowledge-title','接口规范')
  await page.fill('#knowledge-text','<img>使用只读接口')
  await page.selectOption('#knowledge-role','Developer')
  await page.click('#knowledge-save')
  await page.click('#knowledge-apply')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#knowledge-apply',{state:'hidden'})
  await page.fill('#knowledge-text','仅限下一版')
  await page.click('#knowledge-save')
  await page.click('#knowledge-older')
  assert.equal(await page.inputValue('#knowledge-text'),'<img>使用只读接口')
  assert.equal(await page.isVisible('#knowledge-save'),false)
  await page.click('#knowledge-latest')
  await page.fill('#knowledge-search','只读接口')
  assert.equal(await page.locator('#knowledge-list button').count(),0)
  await page.fill('#knowledge-search','下一版')
  assert.equal(await page.locator('#knowledge-list button').count(),1)
  await page.click('a[href="#agent"]')
  await page.click('#agent-library summary')
  await page.waitForFunction(() => document.querySelector('#agent-library-status').textContent.includes('没有可引用'))
  await page.selectOption('#agent-role','Developer')
  await page.click('#agent-library summary')
  await page.waitForSelector('#agent-choices input')
  assert.equal(await page.isChecked('#agent-choices input'),false)
  assert.equal(await page.textContent('#agent-choices pre'),'<img>使用只读接口')
  assert.equal(await page.locator('#agent-choices img').count(),0)
  await page.check('#agent-choices input')
  await page.fill('#agent-input','实现模块')
  await page.click('#agent-send')
  await page.waitForSelector('#agent-cancel')
  const job = await page.evaluate(() => window.assignment)
  assert.deepEqual(job.references,[{seq:1,hash:'hash1'}])
  assert.equal(JSON.stringify(job).includes('只读接口'),false)
  await page.evaluate(() => window.codexDone({status:'Completed',body:'初稿'}))
  await page.click('#agent-peer')
  await page.waitForSelector('#agent-cancel')
  assert.deepEqual(await page.evaluate(() => window.assignment.references),job.references)
  await page.click('#agent-cancel')
  await page.click('#agent-send')
  await page.waitForSelector('#agent-cancel')
  assert.deepEqual(await page.evaluate(() => window.assignment.references),[])
  await page.click('#agent-cancel')
})

/** 未保存知识在切换项目或新建条目前需要明确确认，撤销选择时保留原输入。 */
test('knowledge protects unsaved input and clears on project change', async function guardKnowledge(t) {
  const page = await open(t, installDesktop, {home:true,project:sampleProject()})
  await page.setViewportSize({width:640,height:620})
  await page.click('#home-open')
  await page.click('a[href="#knowledge"]')
  await page.fill('#knowledge-text','项目经验')
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await page.click('#knowledge-new')
  await page.click('#decision button[value=cancel]')
  assert.equal(await page.inputValue('#knowledge-text'),'项目经验')
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#project-report',{state:'hidden'})
  assert.equal(await page.inputValue('#knowledge-text'),'')
  assert.equal(await page.textContent('#knowledge-list'),'')
})

/** 引用不再限制条数：五条知识可以全部勾选，界面只提示合计体积，由 Rust 复核单次发送预算。 */
test('knowledge references are no longer capped at four', async function manyReferences(t) {
  const page = await open(t, installDesktop, {home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('a[href="#knowledge"]')
  for (let i = 1; i <= 5; i++) {
    await page.click('#knowledge-new')
    await page.fill('#knowledge-title','资料'+i)
    await page.fill('#knowledge-text','第'+i+'份资料')
    await page.click('#knowledge-save')
    await page.waitForFunction(() => document.querySelector('#knowledge-status').textContent === '已保存新版本。')
  }
  await page.click('#knowledge-apply')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#knowledge-apply',{state:'hidden'})
  await page.click('a[href="#agent"]')
  await page.click('#agent-library summary')
  await page.waitForSelector('#agent-choices input')
  assert.equal(await page.locator('#agent-choices input').count(),5)
  for (const box of await page.locator('#agent-choices input').all()) await box.check()
  assert.match(await page.textContent('#agent-selected'),/本次引用 5 条/)
  assert.equal(await page.locator('#agent-choices input:disabled').count(),0)
  assert.match(await page.textContent('#agent-library-status'),/条数不限/)
})

/** 运行期间冻结执行器，切换后不得向另一家服务接续上一候选。 */
test('provider is pinned to each handoff', async function switchProvider(t) {
  const page = await open(t, installDesktop, {home:true, project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('a[href="#agent"]')
  await page.selectOption('#agent-provider','Claude')
  assert.match(await page.textContent('#agent-key'), /ANTHROPIC_API_KEY.*Claude Code\/CC Switch/)
  await page.fill('#agent-input','检查说明')
  await page.click('#agent-send')
  await page.waitForSelector('#agent-cancel')
  assert.equal(await page.isDisabled('#agent-provider'),true)
  assert.equal(await page.evaluate(() => window.assignment.provider),'Claude')
  await page.evaluate(() => window.codexDone({status:'Completed',body:'初稿'}))
  await page.waitForSelector('#agent-peer:enabled')
  await page.selectOption('#agent-provider','Gemini')
  assert.equal(await page.textContent('#agent-draft'),'')
  assert.match(await page.textContent('#agent-key'), /GEMINI_API_KEY.*Gemini CLI\/CC Switch/)
  assert.equal(await page.isVisible('#agent-peer'),false)
  await page.selectOption('#agent-provider','DeepSeek')
  assert.equal(await page.textContent('#agent-draft'),'')
  assert.match(await page.textContent('#agent-key'), /DEEPSEEK_API_KEY.*DeepSeek Harness/)
  assert.equal(await page.isVisible('#agent-peer'),false)
})

/** 模拟本机的固定三个目标与运行引用，复用现有发布流程。 */
async function openDrafting(t, options) {
  const frozen = {scope:{project:'sample',run:1,template:2},template:2,drafts:[8,5,7]}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),frozen,...options})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  await page.click('#pipe-drafting summary')
  await page.selectOption('#pipe-provider','Claude')
  return page
}

/** 同一组候选必须先暂存和逐份核对，不能把模型流式输出直接写入文件。 */
test('authoring batches stay unpublished and survive page changes', async function drafting(t) {
  const page = await openDrafting(t)
  await page.fill('#pipe-text','人工输入')
  await page.click('#pipe-draft')
  assert.match(await page.textContent('#pipe-status'),/避免覆盖/)
  assert.equal(await page.evaluate(() => window.draftRequest),undefined)
  await page.click('#pipe-refresh')
  await page.click('#decision button[value=accept]')
  await page.click('#pipe-draft')
  await page.waitForSelector('#pipe-batch')
  assert.deepEqual(await page.evaluate(() => window.draftRequest),{provider:'Claude',scope:{project:'sample',run:1,template:2},revision:'first'})
  assert.equal(await page.inputValue('#pipe-text'),'新源码')
  assert.equal(await page.locator('#pipe-log b').count(),0)
  assert.equal(await page.locator('#pipe-list [data-index]').count(),2)
  await page.click('a[href="#center"]')
  await page.click('a[href="#pipeline"]')
  await page.click('#pipe-list [data-index="5"]')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#pipe-list [data-index="5"]',{state:'detached'})
  assert.equal(await page.locator('#pipe-list [data-index]').count(),1)
  assert.equal(await page.evaluate(() => window.batch),undefined)
})

/** 绑定零号取消并拦截完成后才发现的工作树变化。 */
test('authoring cancellation or drift cannot stage partial output', async function cancelAuthoring(t) {
  for (const draftStop of [true,false]) {
    const page = await openDrafting(t,{draftStop,draftDrift:!draftStop})
    await page.click('#pipe-draft')
    if (draftStop) {
      await page.click('#pipe-cancel')
      assert.deepEqual(await page.evaluate(() => window.codex),[0])
    }
    await page.waitForFunction(() => document.querySelector('#pipe-status').textContent.includes('本次未写入'))
    assert.equal(await page.isVisible('#pipe-batch'),false)
    assert.equal(await page.inputValue('#pipe-text'),'')
  }
})

/** 四个出口与编译前图共享撤销、预演和保存。窄屏下长问题不得挤出按钮。 */
test('stage cards persist questions and participate in undo and preview', async function stageCards(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.waitForSelector('#recipe-review')
  assert.equal(await page.locator('#recipe-stages button').count(),4)
  await page.fill('#recipe-review','设计能兼容旧版吗？')
  await page.click('#recipe-undo')
  assert.equal(await page.inputValue('#recipe-review'),'')
  await page.click('#recipe-redo')
  assert.equal(await page.inputValue('#recipe-review'),'设计能兼容旧版吗？')
  await page.click('#recipe-stages [data-stage=Implementation]')
  assert.match(await page.textContent('#recipe-guidance'),/单测/)
  await page.fill('#recipe-review','x'.repeat(150))
  await page.setViewportSize({width:680,height:800})
  for (const colorScheme of ['light','dark']) {
    await page.emulateMedia({colorScheme})
    assert.equal(await page.locator('#recipe-stages').evaluate(el => el.scrollWidth<=el.clientWidth),true)
  }
  await page.fill('#recipe-review','')
  await page.click('#recipe-preview')
  await page.waitForFunction(() => document.querySelector('#recipe-status').textContent.includes('设计附加评审'))
  assert.equal(await page.evaluate(() => window.graph.version),0)
  await page.click('#recipe-save')
  await page.waitForFunction(() => window.graph.version===1)
  assert.deepEqual(await page.evaluate(() => window.graph.reviews),[{stage:'Design',question:'设计能兼容旧版吗？'}])
  await page.click('#recipe-stages [data-stage=Design]')
  assert.equal(await page.inputValue('#recipe-review'),'设计能兼容旧版吗？')
  // 问题可换行分段、可长于旧的 160 个字符：卡片只显示首行，保存的原文保留段落。
  const paragraphs = '第一段：是否兼容旧版接口？\n第二段：' + '核对'.repeat(200)
  await page.fill('#recipe-review',paragraphs)
  assert.equal(await page.textContent('#recipe-stages [data-stage=Design] span'),'评审 · 第一段：是否兼容旧版接口？')
  await page.click('#recipe-save')
  await page.waitForFunction(() => window.graph.version===2)
  assert.deepEqual(await page.evaluate(() => window.graph.reviews),[{stage:'Design',question:paragraphs}])
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  assert.equal(await page.inputValue('#recipe-review'),'')
  assert.doesNotMatch(await page.textContent('#recipe-stages'),/兼容旧版/)
})

/** 附加评审拒绝保留当前阶段，用户须重新输入意见才能通过，再次确认才能批准。 */
test('stage review retains the original approval after a separate vote', async function reviewVote(t) {
  const review = '<b>是否兼容旧版？</b>'
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),review})
  await page.click('#home-open')
  await page.click('a[href="#review"]')
  await page.waitForSelector('#revise-review')
  assert.equal(await page.locator('#review-question b').count(),0)
  await page.fill('#review-note','请先补充')
  await page.click('#revise-review')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => window.vote?.accept===false)
  assert.equal(await page.evaluate(() => window.vote.review),review)
  assert.equal(await page.inputValue('#review-note'),'')
  await page.fill('#review-note','复查通过')
  await page.click('#approve-stage')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#review-question',{state:'hidden'})
  assert.equal(await page.textContent('#approve-stage'),'冻结设计')
  assert.equal(await page.inputValue('#review-note'),'')
  assert.equal(await page.evaluate(() => window.vote.review),review)
})

/** 修改分支后用真实 DOM 核对箭头、依赖、预演与显式保存边界。 */
test('recipe editor keeps previews separate from saved versions', async function recipe(t) {
  const page = await open(t, installDesktop, {home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.waitForSelector('#recipe-map button')
  await page.selectOption('#recipe-template','cargo')
  await page.click('#recipe-use')
  assert.equal(await page.locator('#recipe-map path').count(),6)
  await page.click('#recipe-map [data-kind=Block]')
  assert.equal(await page.inputValue('#recipe-when'),'Failed')
  await page.uncheck('#recipe-needs input[value=Cases]')
  await page.click('#recipe-preview')
  await page.waitForFunction(() => document.querySelector('#recipe-status').textContent.includes('执行被阻断'))
  assert.equal(await page.evaluate(() => window.graph.version),0)
  await page.click('#recipe-save')
  await page.waitForFunction(() => window.graph.version===1)
  assert.deepEqual(await page.evaluate(() => window.graph.steps.at(-1).needs),['Source','Cargo'])
})

/** 只传状态序号，暂存后需要重新审阅，宿主拒绝后锁住旧操作。 */
test('git review pins snapshot and requires explicit commit', async function gitReview(t) {
  const page = await open(t, installDesktop, {home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('#git-panel summary')
  assert.equal(await page.evaluate(() => window.gitCalls),undefined)
  await page.click('#git-refresh')
  await page.click('#git-files button')
  assert.equal(await page.textContent('#git-staged'),'+<img>')
  assert.equal(await page.locator('#git-panel img,#git-files b').count(),0)
  assert.deepEqual(await page.evaluate(() => window.gitCalls[1]),{selection:0,token:1,action:{Stage:0}})
  await page.fill('#git-message','修复')
  assert.equal(await page.isDisabled('#git-commit'),true)
  await page.check('#git-reviewed')
  assert.equal(await page.isDisabled('#git-commit'),false)
  // 提交说明经命令行传给 Git：汉字按 UTF-8 计字节，超过 30 KiB 时不能提交。
  await page.fill('#git-message','长'.repeat(20000))
  assert.equal(await page.isDisabled('#git-commit'),true)
  assert.match(await page.textContent('#git-status'),/60000 字节/)
  await page.fill('#git-message','修复')
  assert.equal(await page.isDisabled('#git-commit'),false)
  await page.click('#git-commit')
  assert.equal(await page.isVisible('#git-body'),false)
  assert.match(await page.textContent('#git-status'),/已改变/)
  assert.deepEqual(await page.evaluate(() => window.gitCalls[2]),{selection:0,token:2,action:{Commit:'修复'}})
})

/** 最近记录不可作为路径参数。重开取消时保留上次项目，移除不影响活动选择。 */
test('recent entries use native ids without path replay', async function recent(t) {
  const page = await open(t, installDesktop, {home:true,project:sampleProject(),recent:[{id:8,path:'/demo/<b>工程'}]})
  await page.click('#recents summary')
  assert.equal(await page.locator('#recent-list b').count(),0)
  await page.click('#recent-list button:first-child')
  await page.waitForSelector('#home-current')
  await page.click('#recent-list button:first-child')
  assert.deepEqual(await page.evaluate(() => window.projects),[{recent:8},{recent:8}])
  await page.click('#recent-list button:last-child')
  assert.equal(await page.isVisible('#recents'),false)
  assert.equal(await page.isVisible('#home-current'),true)
})

/** 保存必须由用户主动触发，恢复候选与输入不能重放模型调用或隐式带入新引用。 */
test('local session restore is explicit and never dispatches', async function sessions(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('a[href="#agent"]')
  await page.selectOption('#agent-provider','Claude')
  await page.fill('#agent-input','检查示例')
  await page.click('#agent-send')
  await page.waitForSelector('#agent-cancel')
  assert.equal(await page.evaluate(() => document.querySelector('#sessions').inert), true)
  await page.evaluate(() => window.codexDone({status:'Completed',body:'<img>候选'}))
  await page.waitForSelector('#agent-peer:enabled')
  await page.click('#sessions > summary')
  await page.click('#session-save')
  await page.waitForSelector('#session-list button')
  await page.click('#session-clear')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => document.querySelector('#agent-input').value === '')
  await page.click('#session-list button')
  assert.equal(await page.locator('#session-content img').count(),0)
  await page.evaluate(() => { window.assignment = null })
  await page.click('#session-restore')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => document.querySelector('#agent-draft').textContent === '<img>候选')
  assert.equal(await page.inputValue('#agent-provider'),'Claude')
  assert.equal(await page.textContent('#agent-draft'),'<img>候选')
  assert.equal(await page.inputValue('#agent-input'),'检查示例')
  assert.equal(await page.evaluate(() => window.assignment),null)
  await page.click('#session-remove')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#session-list button',{state:'detached'})
  await page.click('#session-draft')
  await page.click('#session-list button')
  assert.equal(await page.textContent('#session-restore'),'仅恢复原任务')
})

/** 带编号的节点和依赖在保存、重新加载后仍关联同一角色和材料。 */
test('agent nodes persist only the selected role and input',async function agentNodes(t) {
  const page = await open(t, installDesktop, {home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.selectOption('#recipe-kind','Agent1')
  await page.click('#recipe-add')
  await page.selectOption('#recipe-provider','Claude')
  await page.selectOption('#recipe-role','Architect')
  await page.selectOption('#recipe-material','Design')
  await page.fill('#recipe-task','说明接口约束')
  await page.click('#recipe-map [data-kind=Execute]')
  await page.check('#recipe-needs input[value=Agent1]')
  await page.click('#recipe-save')
  await page.waitForFunction(() => window.graph.version===1)
  const graph = await page.evaluate(() => window.graph)
  assert.deepEqual(graph.steps[1].needs,['Source',{Agent:1}])
  assert.deepEqual(graph.steps[2].agent,{provider:'Claude',role:'Architect',material:'Design',task:'说明接口约束'})
  await page.click('#recipe-reload')
  await page.click('#recipe-map [data-kind=Agent1]')
  assert.equal(await page.inputValue('#recipe-task'),'说明接口约束')
})

/** 历史检查不会覆盖父图，提交只传引用编号，不能修改历史。 */
test('subflow picker pins an existing project recipe',async function subflow(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.waitForSelector('#recipe-map button')
  assert.equal(await page.locator('#recipe-kind option[value=Subflow1]').count(),0)
  await page.click('#recipe-save')
  await page.selectOption('#recipe-kind','Subflow1')
  await page.click('#recipe-add')
  await page.click('#recipe-inspect')
  await page.waitForFunction(() => document.querySelector('#recipe-history').textContent.includes('项目模板 v1'))
  assert.match(await page.textContent('#recipe-history'),/源码入口/)
  await page.click('#recipe-map [data-kind=Execute]')
  await page.check('#recipe-needs input[value=Subflow1]')
  await page.click('#recipe-save')
  await page.waitForFunction(() => window.graph.version===2)
  assert.deepEqual(await page.evaluate(() => window.graph.steps.at(-1)),{kind:{Subflow:1},when:'Passed',needs:[],subflow:1})
  assert.equal(await page.evaluate(() => window.versions[1].steps.length),2)
})

/** 主图保存上限，预演只显示宿主返回的并发批次，重载后保留限额。 */
test('parallel preview renders the frozen batch plan', async function parallelPlan(t) {
  const preview = {allowed:true,outcomes:[[{Agent:1},true],[{Agent:2},true]],batches:[{nodes:['Agent(1)','Agent(2)']}]}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),preview})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.waitForSelector('#recipe-map button')
  assert.equal(await page.inputValue('#recipe-parallel'),'1')
  await page.fill('#recipe-parallel','2')
  await page.locator('#recipe-parallel').press('Tab')
  await page.click('#recipe-preview')
  await page.waitForFunction(() => document.querySelector('#recipe-status').textContent.includes('第 1 批'))
  assert.match(await page.textContent('#recipe-status'),/待授权.*Agent\(1\) \+ Agent\(2\)/)
  await page.click('#recipe-save')
  await page.waitForFunction(() => window.graph.parallel===2)
  await page.click('#recipe-reload')
  assert.equal(await page.inputValue('#recipe-parallel'),'2')
  await page.click('#recipe-use')
  assert.equal(await page.inputValue('#recipe-parallel'),'1')
})

/** 乱序增量按节点分开，只能按文本展示，取消结束后迟到通知不改写视图。 */
test('parallel output follows node identity and cancellation',async function parallelOutput(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.setViewportSize({width:640,height:560})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  await page.check('#pipe-tasks input')
  await page.fill('#pipe-note','复核全部任务')
  await page.click('#pipe-start')
  await page.waitForSelector('#pipe-cancel')
  /** 模拟同一次尝试的共享通道，按真实到达顺序交错两个独立工作区的消息。 */
  await page.evaluate(function interleave() {
    const a='子流程1@v1/Agent(1)'
    const b='子流程2@v1/Agent(1)'
    for (const message of [{State:[a,'Pending']},{State:[b,'Pending']},{State:[b,'Running']},
      {Agent:[b,'乙']},{Agent:[a,'<img>甲']},{Agent:[b,'尾']},{State:[a,'Succeeded']}]) window.pipeStream.onmessage(message)
  })
  assert.deepEqual(await page.locator('#pipe-nodes pre').allTextContents(),['<img>甲','乙尾'])
  assert.equal(await page.locator('#pipe-nodes img').count(),0)
  assert.match(await page.locator('#pipe-nodes strong').first().textContent(),/已完成/)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await page.click('#pipe-cancel')
  await page.waitForSelector('#pipe-cancel',{state:'hidden'})
  await page.evaluate(() => window.pipeStream.onmessage({Agent:['其他','过期']}))
  assert.equal(await page.locator('#pipe-nodes section').count(),2)
})

/** 同版子图有独立实例，失败聚焦对应卡片，保留耗时及输出，刷新清空本轮。 */
test('run canvas separates preview and live subflow attempts', async function runCanvas(t) {
  const agent = {Agent:1}
  const child = {steps:[
    {kind:agent,agent:{provider:'Codex',role:'General',material:'Design',task:'核查接口'},needs:[],when:'Passed'},
    {kind:'Execute',needs:[agent],when:'Passed'}]}
  const route = {allowed:true,outcomes:[[agent,true],['Execute',true]]}
  const calls = [{Subflow:1},{Subflow:2}]
  const frozen = {template:2,graph:{steps:[...calls.map(kind => ({kind,subflow:1,needs:[],when:'Passed'})),
    {kind:'Execute',needs:calls,when:'Passed'}]},library:{1:child},route:{allowed:true,children:[[1,1,route],[2,1,route]],outcomes:[[calls[0],true],[calls[1],true],['Execute',true]]}}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),frozen})
  await page.setViewportSize({width:640,height:560})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  const items = page.locator('#canvas-graphs [data-kind=Agent1]')
  assert.match(await items.first().textContent(),/等待/)
  await page.check('#pipe-tasks input')
  await page.fill('#pipe-note','核对')
  await page.click('#pipe-start')
  await page.waitForSelector('#pipe-cancel')
  /** 故意晚于首次成功后发第二路失败，详情须独立保留。 */
  await page.evaluate(function emitEvents() {
    const a='子流程1@v1/Agent(1)'
    const b='子流程2@v1/Agent(1)'
    for (const message of [{State:[b,'Running']},{Agent:[b,'<img>']},{State:[a,'Succeeded']},
      {Detail:[b,123,'']},{Detail:[b,null,'协议失败']},{State:[b,'Failed']}]) window.pipeStream.onmessage(message)
  })
  assert.match(await items.last().textContent(),/失败 · 123 ms/)
  assert.match(await page.textContent('#canvas-detail'),/核查接口\n协议失败\n<img>/)
  assert.equal(await page.locator('#pipe-canvas img').count(),0)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await items.first().click()
  assert.match(await page.textContent('#canvas-detail'),/子流程1@v1.*已完成/)
  await page.click('#pipe-cancel')
  await page.waitForSelector('#pipe-cancel',{state:'hidden'})
  assert.match(await page.locator('#canvas-graphs [data-kind=Execute]').first().textContent(),/未启动/)
  await page.click('#pipe-refresh')
  await page.waitForFunction(() => document.querySelector('#canvas-phase').textContent.includes('预演'))
  assert.match(await items.last().textContent(),/等待/)
})

/** 断点恢复仅提交路径与明确存储选择，失败后返回默认从头执行。 */
test('resume requires an explicit target and local consent',async function resume(t) {
  const frozen = {template:1,recovery:{valid:true,completed:['Agent(1)'],remaining:['Agent(2)']},
    route:{allowed:true,outcomes:[[{Agent:1},true],[{Agent:2},true]],batches:[{nodes:['Agent(1)']},{nodes:['Agent(2)']}]}}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),frozen})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  await page.waitForSelector('#resume-target')
  assert.equal(await page.isChecked('#resume-keep'),false)
  assert.match(await page.textContent('#resume-summary'),/可复用 1 项.*Agent\(2\)/)
  await page.selectOption('#resume-target','Agent(2)')
  assert.ok(await page.isChecked('#resume-keep'))
  await page.check('#pipe-tasks input')
  await page.fill('#pipe-note','确认继续')
  await page.click('#pipe-start')
  await page.waitForSelector('#pipe-cancel')
  assert.deepEqual(await page.evaluate(() => window.lastReview),{revision:'first',tasks:['T1'],note:'确认继续',cause:'',keep:true,resume:'Agent(2)'})
  await page.click('#pipe-cancel')
  await page.waitForSelector('#pipe-cancel',{state:'hidden'})
  assert.equal(await page.inputValue('#resume-target'),'')
  assert.equal(await page.isChecked('#resume-keep'),false)
})

/** 只传固定命令与问题，重新加载后仍保留依赖和原始文本。 */
test('controlled commands and approval round trip',async function localActions(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.waitForSelector('#recipe-map button')
  await page.selectOption('#recipe-kind','Command1')
  await page.click('#recipe-add')
  await page.selectOption('#recipe-mode','Test')
  await page.selectOption('#recipe-kind','Approval1')
  await page.click('#recipe-add')
  // 审批问题可换行分段、可长于旧的 1024 字节：画布标签只显示首行，完整问题保留在编辑框中。
  const question = '是否已核对 <img>？\n第二段：' + '说明'.repeat(600)
  await page.fill('#recipe-approval',question)
  await page.check('#recipe-needs input[value=Command1]')
  await page.click('#recipe-map [data-kind=Execute]')
  await page.check('#recipe-needs input[value=Approval1]')
  await page.click('#recipe-save')
  await page.waitForFunction(() => window.graph.version === 1)
  assert.deepEqual(await page.evaluate(() => window.graph.steps.slice(2).map(s => s.action)),['Test',{Approval:question}])
  assert.doesNotMatch(await page.textContent('#recipe-map'),/第二段/)
  await page.click('#recipe-reload')
  await page.click('#recipe-map [data-kind=Approval1]')
  assert.equal(await page.inputValue('#recipe-approval'),question)
  assert.equal(await page.locator('#recipe img').count(),0)
})

/** 版本命名、复制、差异、导出和导入共享编辑会话，不接受客户端提交正文或路径。 */
test('template catalog compares copies and imports reviewed graphs',async function templates(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.waitForSelector('#recipe-map button')
  await page.fill('#recipe-title','接口核对')
  await page.click('#recipe-save')
  await page.waitForFunction(() => window.graph.version === 1)
  await page.click('#templates summary')
  await page.click('#templates-copy')
  assert.equal(await page.inputValue('#recipe-title'),'接口核对 副本')
  assert.equal(await page.evaluate(() => window.graph.version),1)
  await page.fill('#recipe-parallel','12')
  await page.locator('#recipe-parallel').press('Tab')
  await page.click('#recipe-save')
  await page.waitForFunction(() => window.graph.version === 2)
  await page.click('#templates summary')
  await page.click('#templates-diff')
  await page.waitForSelector('#changes')
  assert.match(await page.textContent('#changes-lines'),/并发上限 12/)
  assert.match(await page.textContent('#changes-lines'),/并发上限 1/)
  await page.click('#decision [value=accept]')
  await page.selectOption('#templates-source','1')
  await page.click('#templates-export')
  await page.click('#decision [value=accept]')
  await page.waitForFunction(() => !!window.exported)
  assert.deepEqual(await page.evaluate(() => window.exported),{selection:0,version:1})
  await page.click('#templates-pick')
  await page.waitForSelector('#templates-apply')
  assert.equal(await page.locator('#templates img').count(),0)
  assert.match(await page.textContent('#templates-detail'),/外部 <img>/)
  await page.click('#templates-apply')
  await page.click('#decision [value=cancel]')
  assert.equal(await page.evaluate(() => window.graph.version),2)
  await page.click('#templates-apply')
  await page.click('#decision [value=accept]')
  await page.waitForFunction(() => window.graph.version === 3)
  assert.deepEqual(await page.evaluate(() => window.imported),{selection:0,id:0})
  assert.equal(await page.inputValue('#recipe-title'),'外部 <img>')
})

/** 导入冲突保留未保存的名称和当前图，不能使用过期的预览重复确认。 */
test('template import conflict retains a dirty draft',async function importConflict(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),importConflict:true})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.waitForSelector('#recipe-map button')
  await page.fill('#recipe-title','尚未保存')
  await page.click('#templates summary')
  await page.click('#templates-pick')
  await page.click('#templates-apply')
  await page.click('#decision [value=accept]')
  await page.waitForFunction(() => document.querySelector('#templates-status').textContent.includes('已变化'))
  assert.equal(await page.isVisible('#templates-apply'),false)
  assert.equal(await page.inputValue('#recipe-title'),'尚未保存')
  assert.equal(await page.evaluate(() => window.graph.version),0)
})

/** 回放跨页与运行边界时不覆盖控制版本，历史内容按纯文本渲染。 */
test('replay follows a fixed run across pages without issuing controls', async function replay(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  /** 构造两次运行，最新运行只有一条，上一轮跨越分页。 */
  await page.evaluate(function prepareHistory() {
    const events = []
    for (let seq=1; seq<=33; seq++) {
      const flow = {run:seq===33?33:1,strategy:'Automatic',status:seq===32?'Stopped':'Active',stage:'Requirements',
        confirmed:'<b>摘要</b>',proof:{commands:{build:0}},recipe:{version:2,steps:[{kind:'Execute',needs:[]}]}}
      events.unshift({seq,flow,at:seq,detail:'事件 '+seq})
    }
    window.timeline = {version:33,current:events[0].flow,events}
  })
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#flow-more')
  assert.equal(await page.locator('.run-group').count(),2)
  await page.getByRole('button',{name:'从头回放'}).last().click()
  await page.waitForSelector('#replay-map > div',{state:'attached'})
  assert.match(await page.textContent('#replay-detail'),/事件 1\n.*<b>摘要<\/b>[\s\S]*build = 0/)
  assert.equal(await page.locator('#replay-detail b').count(),0)
  await page.selectOption('#replay-speed','500')
  await page.locator('#replay-position').press('End')
  await page.click('#replay-prev')
  await page.click('#replay-prev')
  assert.equal(await page.inputValue('#replay-position'),'30')
  await page.click('#replay-play')
  await page.waitForSelector('#replay-play:disabled')
  await page.waitForFunction(() => document.querySelector('#replay-status').textContent.includes('已停止'))
  assert.match(await page.textContent('#flow-title'),/运行 #33/)
  assert.deepEqual(await page.evaluate(() => window.controls),[])
  await page.click('#toggle-flow')
  await page.waitForSelector('#replay',{state:'hidden'})
  assert.equal(await page.evaluate(() => window.controls[0].expected),33)
})

/** 回放不拼接其他运行的记录，重试与切项目分别保留和清空只读状态。 */
test('replay refuses mismatched frames and clears on deselection', async function missingFrame(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('#flow-events summary')
  await page.evaluate(() => { window.timeline.events[0].flow.run = 9 })
  await page.click('#flow-events details button')
  await page.getByRole('button',{name:'重试',exact:true}).waitFor()
  assert.equal(await page.textContent('#replay-detail'),'')
  await page.evaluate(() => { window.timeline.events[0].flow.run = 1 })
  await page.click('#replay-play')
  assert.match(await page.textContent('#replay-detail'),/操作/)
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  assert.equal(await page.textContent('#replay-detail'),'')
})

/** 日志页只查询当前选择，筛选不沿用旧游标，错误可重试且切换项目后清除。 */
test('node logs isolate filters, pages and project selection', async function nodeLogs(t) {
  const record = {path:'Subflow(1)/Command(1)',kind:'代码检查',batch:1,state:'Failed',issue:'Execution',codes:[['check',1]],ms:14}
  const row = {run:1,attempt:3,at:15,record}
  const logs = {items:[row],before:4}
  const logsTail = {items:[{...row,record:{...record,path:'<b>未知</b>',state:null}}],before:null}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),logs,logsTail})
  await page.setViewportSize({width:640,height:540})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.getByRole('button',{name:'节点日志',exact:true}).click()
  await page.click('#logs-list summary')
  assert.match(await page.textContent('#logs-list'),/失败 · 14 ms[\s\S]*退出码 1/)
  assert.equal(await page.evaluate(() => window.lastFilter.filter.run),1)
  await page.click('#logs-more')
  assert.equal(await page.evaluate(() => window.lastFilter.filter.before),4)
  assert.match(await page.textContent('#logs-list'),/结果未知/)
  assert.equal(await page.locator('#logs-list b').count(),0)
  await page.fill('#logs-attempt','3')
  await page.selectOption('#logs-state','Failed')
  await page.fill('#logs-path','Command')
  await page.press('#logs-path','Enter')
  assert.deepEqual(await page.evaluate(() => window.lastFilter),{selection:0,filter:{run:1,attempt:3,state:'Failed',path:'Command',before:null}})
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await page.evaluate(() => { window.logsFail = true })
  await page.click('#logs-reset')
  assert.match(await page.textContent('#logs-status'),/稍后重试/)
  await page.evaluate(() => { window.logsFail = false })
  await page.click('#logs-search')
  await page.waitForSelector('#logs-list summary')
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  assert.equal(await page.textContent('#logs-list'),'')
})

/** 整理历史不改变当前输入或派发模型，切换范围后正文和旧操作目标必须一起清除。 */
test('session organization survives pagination, search, archive and conflicts', async function organize(t) {
  const sessions = []
  for (let i=1; i<=12; i++) {
    const title = '草稿 '+i
    sessions.push({title,revision:0,run:i===1?1:2,context:{provider:'Codex',target:'',job:{task:title,role:'General'}}})
  }
  const page = await open(t, installDesktop, {home:true,project:sampleProject(),sessions})
  await page.setViewportSize({width:640,height:630})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('a[href="#agent"]')
  await page.fill('#agent-input','保留输入')
  await page.click('#sessions > summary')
  await page.click('#session-next')
  assert.equal(await page.locator('#session-list button').count(),2)
  await page.click('#session-list [data-id="1"]')
  await page.click('#session-pin')
  assert.equal(await page.locator('#session-list button').first().getAttribute('data-id'),'1')
  await page.fill('#session-name','<i>接口核对</i>')
  await page.click('#session-rename')
  assert.equal(await page.locator('#session-list i').count(),0)
  assert.match(await page.textContent('#session-content'),/草稿 1/)
  await page.fill('#session-search','接口')
  assert.equal(await page.locator('#session-list button').count(),1)
  await page.click('#session-archive')
  await page.waitForSelector('#session-preview',{state:'hidden'})
  assert.equal(await page.textContent('#session-content'),'')
  await page.selectOption('#session-filter','archived')
  await page.click('#session-list button')
  assert.equal(await page.textContent('#session-archive'),'移回列表')
  await page.click('#session-archive')
  await page.selectOption('#session-filter','current')
  await page.fill('#session-search','#1')
  await page.click('#session-list button')
  assert.equal(await page.textContent('#session-pin'),'取消置顶')
  await page.evaluate(() => { window.saves[0].revision++ })
  await page.fill('#session-name','保留旧窗口输入')
  await page.click('#session-rename')
  assert.match(await page.textContent('#session-status'),/刷新历史/)
  assert.equal(await page.inputValue('#session-name'),'保留旧窗口输入')
  assert.equal(await page.inputValue('#agent-input'),'保留输入')
  assert.equal(await page.evaluate(() => window.assignment),undefined)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  assert.equal(await page.inputValue('#session-search'),'')
  assert.equal(await page.inputValue('#session-name'),'')
})

/** 快捷检索不构造命令，输入法、方向键、焦点恢复与模态互斥在小窗口同样有效。 */
test('quick navigation respects composition, focus, keyboard and modal boundaries', async function keyboard(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.setViewportSize({width:640,height:540})
  await page.evaluate(() => document.getElementById('theme-toggle').click())
  await page.waitForSelector('html[data-mode=dark]')
  await page.focus('#home-open')
  await page.keyboard.press('Meta+k')
  await page.waitForSelector('#quick-query:focus')
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  assert.equal(await page.locator('#quick-options [aria-selected=true]').count(),1)
  await page.keyboard.press('ArrowDown')
  assert.equal(await page.getAttribute('#quick-query','aria-activedescendant'),'destination-1')
  await page.keyboard.press('ArrowUp')
  await page.fill('#quick-query','不存在的入口')
  assert.equal(await page.isVisible('#quick-empty'),true)
  await page.keyboard.press('Enter')
  await page.keyboard.press('Escape')
  await page.waitForSelector('#home-open:focus')
  await page.click('#quick-open')
  await page.fill('#quick-query','主题')
  await page.dispatchEvent('#quick-query','keydown',{key:'Enter',isComposing:true})
  assert.equal(await page.isVisible('#quick-dialog'),true)
  await page.keyboard.press('Enter')
  await page.waitForSelector('#appearance')
  await page.waitForSelector('#settings-heading:focus')
  await page.keyboard.press('Control+k')
  await page.fill('#quick-query','home')
  await page.keyboard.press('Enter')
  await page.click('#home-open')
  await page.click('#home-continue')
  await page.click('#new-flow')
  await page.click('#stop-flow')
  await page.keyboard.press('Control+k')
  await page.keyboard.press('Control+,')
  assert.equal(await page.isVisible('#decision'),true)
  assert.equal(await page.isVisible('#quick-dialog'),false)
  assert.equal(new URL(page.url()).hash,'#center')
  await page.keyboard.press('Escape')
  assert.equal(await page.evaluate(() => window.controls.length),1)
})

/** 按阶段继续仅切换页面，面板直达不会发布草稿或跨项目保留入口。 */
test('quick navigation opens scoped panels without losing drafts', async function panels(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),logs:{items:[],before:null}})
  await page.click('#home-open')
  await page.click('#home-continue')
  await page.click('#new-flow')
  await page.click('a[href="#home"]')
  assert.match(await page.textContent('#home-continue'),/编辑需求/)
  await page.click('#home-continue')
  await page.fill('#srs','我还没有发布')
  await page.keyboard.press('Control+k')
  await page.fill('#quick-query','节点日志')
  await page.click('#quick-options [role=option]')
  await page.waitForSelector('#logs[open]')
  await page.waitForFunction(() => window.lastFilter?.selection === 0)
  await page.keyboard.press('Control+k')
  assert.match(await page.locator('#quick-options [role=option]').first().textContent(),/需求编辑/)
  await page.keyboard.press('Enter')
  await page.waitForSelector('#srs')
  assert.equal(await page.inputValue('#srs'),'我还没有发布')
  assert.equal(await page.evaluate(() => window.edit?.publish),undefined)
  await page.keyboard.press('Control+k')
  await page.fill('#quick-query','session')
  await page.keyboard.press('Enter')
  await page.waitForSelector('#sessions[open]')
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#project-report',{state:'hidden'})
  await page.keyboard.press('Control+k')
  await page.fill('#quick-query','节点日志')
  await page.waitForSelector('#quick-empty')
  assert.equal(await page.locator('#quick-options [role=option]').count(),0)
})

/** 只在返回完全相同的版本时保留用户的核对内容，外部改动必须清空勾选。 */
test('pipeline review draft survives page switches only for an unchanged revision', async function reviewDraft(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.setViewportSize({width:640,height:540})
  await page.click('#home-open')
  assert.equal(await page.evaluate(() => document.querySelector('#context').scrollHeight <= document.querySelector('#context').clientHeight),true)
  await page.click('a[href="#pipeline"]')
  await page.check('#pipe-tasks input')
  await page.fill('#pipe-note','未提交的技术意见')
  await page.click('a[href="#home"]')
  await page.click('a[href="#pipeline"]')
  await page.waitForSelector('#pipe-note:visible')
  assert.equal(await page.inputValue('#pipe-note'),'未提交的技术意见')
  assert.equal(await page.isChecked('#pipe-tasks input'),true)
  await page.click('a[href="#home"]')
  await page.evaluate(() => { window.drift = true })
  await page.click('a[href="#pipeline"]')
  await page.waitForFunction(() => document.querySelector('#pipe-title').textContent.includes('second'))
  assert.equal(await page.inputValue('#pipe-note'),'')
  assert.equal(await page.isChecked('#pipe-tasks input'),false)
  assert.equal(await page.evaluate(() => window.lastReview),undefined)
})

/** 缩放手势不改执行计划，连线与表单共用历史，非法环和新基准不会污染撤销栈。 */
test('board scales drag, toggles edges and bounds history to one draft',async function boardEditing(t) {
  const page = await open(t, installDesktop, {home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  const source = page.locator('#recipe-map [data-kind=Source]')
  await source.waitFor()
  await page.click('#recipe-smaller')
  await source.scrollIntoViewIfNeeded()
  const box = await source.boundingBox()
  await page.mouse.move(box.x+30,box.y+20)
  await page.mouse.down()
  await page.mouse.move(box.x+75,box.y+29,{steps:5})
  await page.mouse.up()
  assert.equal(await source.evaluate(button => button.style.left),'58px')
  await page.click('#recipe-undo')
  assert.equal(await source.evaluate(button => button.style.left),'8px')
  await page.click('#recipe-redo')
  assert.equal(await source.evaluate(button => button.style.left),'58px')
  await page.click('#recipe-layout')
  assert.equal(await source.evaluate(button => button.style.left),'8px')
  await page.selectOption('#recipe-kind','Docs')
  await page.click('#recipe-add')
  await source.click()
  await page.click('#recipe-link')
  await page.click('#recipe-map [data-kind=Docs]')
  assert.equal(await page.isChecked('#recipe-needs input[value=Source]'),true)
  await page.click('#recipe-link')
  await source.click()
  assert.match(await page.textContent('#recipe-status'),/循环/)
  await source.click()
  await page.click('#recipe-link')
  await page.click('#recipe-map [data-kind=Docs]')
  assert.equal(await page.isChecked('#recipe-needs input[value=Source]'),false)
  await page.click('#recipe-undo')
  await page.click('#recipe-map [data-kind=Execute]')
  await page.check('#recipe-needs input[value=Docs]')
  assert.equal(await page.isDisabled('#recipe-redo'),true)
  await page.click('#recipe-preview')
  await page.click('#recipe-undo')
  assert.equal(await page.isChecked('#recipe-needs input[value=Docs]'),false)
  await page.click('#recipe-redo')
  await page.click('#recipe-save')
  assert.equal(await page.isDisabled('#recipe-undo'),true)
  assert.deepEqual(await page.evaluate(() => window.graph.steps.at(-1).needs),['Source'])
  assert.equal(await page.evaluate(() => window.graph.positions),undefined)
})

/** 自定义角色只复制到草稿，旧候选不能跟随执行器。流程替换必须可撤销。 */
test('profile copies settings to task and selected node without execution',async function copyProfile(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('#center-designer')
  await page.selectOption('#recipe-kind','Agent1')
  await page.click('#recipe-add')
  await page.click('a[href="#agent"]')
  await page.click('#profiles summary')
  await page.selectOption('#profile-list','Architect')
  await page.fill('#profile-name','领域专家 <img>')
  await page.fill('#profile-prompt','检查接口兼容性')
  await page.selectOption('#profile-provider','Claude')
  await page.click('#profile-save')
  assert.equal(await page.inputValue('#profile-list'),'1')
  await page.fill('#agent-input','原任务')
  await page.click('#profile-apply')
  await page.click('#decision button[value=cancel]')
  assert.equal(await page.inputValue('#agent-input'),'原任务')
  await page.click('#profile-apply')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => document.getElementById('profile-status').textContent.includes('已填入任务'))
  assert.equal(await page.inputValue('#agent-provider'),'Claude')
  assert.equal(await page.inputValue('#agent-role'),'Architect')
  assert.equal(await page.inputValue('#agent-input'),'检查接口兼容性')
  assert.equal(await page.evaluate(() => window.assignment),undefined)
  await page.click('#profile-node')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#recipe-task')
  assert.equal(await page.inputValue('#recipe-task'),'检查接口兼容性')
  assert.equal(await page.inputValue('#recipe-provider'),'Claude')
  await page.click('#recipe-undo')
  assert.equal(await page.inputValue('#recipe-task'),'')
  await page.click('a[href="#agent"]')
  await page.click('#profile-delete')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => document.getElementById('profile-status').textContent.includes('已删除'))
  assert.equal(await page.inputValue('#profile-list'),'')
  assert.equal(await page.inputValue('#agent-input'),'检查接口兼容性')
})

/** 冲突不清草稿，切换项目和选择模板时用户均可撤回。 */
test('profile conflicts retain instructions until discard',async function profileConflict(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#agent"]')
  await page.click('#profiles summary')
  await page.selectOption('#profile-list','Tester')
  await page.click('#profile-save')
  await page.fill('#profile-prompt','待合并')
  await page.evaluate(() => { window.profileConflict=true })
  await page.click('#profile-save')
  assert.match(await page.textContent('#profile-status'),/已更新/)
  await page.selectOption('#profile-list','Analyst')
  await page.click('#decision button[value=cancel]')
  assert.equal(await page.inputValue('#profile-list'),'1')
  assert.equal(await page.inputValue('#profile-prompt'),'待合并')
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#project-report',{state:'hidden'})
  assert.equal(await page.inputValue('#profile-prompt'),'')
})

/** 文件在确认前保持为可编辑草稿，分类和中英文关键词可跨字段检索。 */
test('knowledge imports reviewed documents and manages filtered references',async function importKnowledge(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),document:['协议 <img>','约定 REST 接口的返回格式']})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#new-flow')
  await page.click('a[href="#knowledge"]')
  await page.click('#knowledge-import')
  await page.fill('#knowledge-category','服务端')
  await page.click('#knowledge-save')
  await page.click('#decision button[value=cancel]')
  assert.equal(await page.evaluate(() => window.knowledgeRecords.length),0)
  await page.fill('#knowledge-text','约定 REST 接口包含分页')
  await page.click('#knowledge-save')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => document.getElementById('knowledge-status').textContent.includes('已导入'))
  await page.click('#knowledge-new')
  await page.fill('#knowledge-title','其他')
  await page.fill('#knowledge-text','客户端')
  await page.click('#knowledge-save')
  await page.selectOption('#knowledge-group','服务端')
  await page.fill('#knowledge-search','协议 rest 分页')
  assert.equal(await page.locator('#knowledge-list button').count(),1)
  assert.match(await page.textContent('#knowledge-list'),/包含分页/)
  assert.equal(await page.locator('#knowledge img').count(),0)
  await page.click('#knowledge-apply')
  await page.click('#decision button[value=accept]')
  await page.waitForSelector('#knowledge-apply',{state:'hidden'})
  await page.click('a[href="#agent"]')
  await page.click('#agent-library summary')
  await page.check('#agent-choices input[value="1"]')
  await page.fill('#agent-find','客户端')
  assert.equal(await page.isVisible('#agent-choices input[value="1"]'),false)
  assert.match(await page.textContent('#agent-selected'),/协议/)
  await page.click('#agent-selected button')
  assert.equal(await page.isChecked('#agent-choices input[value="1"]'),false)
  await page.check('#agent-choices input[value="2"]')
  await page.click('#agent-clear-refs')
  assert.equal(await page.textContent('#agent-selected'),'')
})

/** 取消系统文件选择后不丢失当前未保存的知识输入。 */
test('knowledge picker cancellation keeps current edit',async function cancelDocument(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#knowledge"]')
  await page.fill('#knowledge-text','保留输入')
  await page.click('#knowledge-import')
  await page.click('#decision button[value=accept]')
  await page.waitForFunction(() => document.getElementById('knowledge-status').textContent.includes('已取消选择'))
  assert.equal(await page.inputValue('#knowledge-text'),'保留输入')
})

/** 仪表盘按项目加载，筛选不写运行，柱形和审批入口均无提交副作用。 */
test('dashboard shows observations, progress and read-only review links',async function dashboard(t) {
  const stats = {version:43,runs:6,delivered:3,active:1,stopped:2,paused:0,
    current:{run:40,stage:'Implementation',status:'Active',completed:2,review:{Check:{action:'请先处理阻塞项',issues:2}}},
    trend:[{run:12,event:18,failed:3,total:7},{run:12,event:21,failed:1,total:7},{run:12,event:23,failed:0,total:7}],
    timings:[{kind:'根验证',count:2,total_ms:3000,max_ms:2200},{kind:'代码检查',count:1,total_ms:0,max_ms:0}],
    unknown:1,untimed:2}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),stats})
  await page.click('#home-open')
  await page.click('#dashboard summary')
  await page.waitForSelector('#dash-content')
  assert.equal(await page.locator('#dash-progress').getAttribute('value'),'2')
  assert.match(await page.textContent('#dash-review'),/2 项阻塞/)
  assert.match(await page.textContent('#dash-sample'),/失败 0 \/ 7/)
  await page.click('#dash-chart button:first-child')
  assert.match(await page.textContent('#dash-sample'),/事件 #18.*3 \/ 7/)
  assert.match(await page.textContent('#dash-rows'),/1.5 s/)
  assert.match(await page.textContent('#dash-note'),/未结算 1 项.*未计时 2 项/)
  await page.selectOption('#dash-scope','All')
  assert.equal(await page.evaluate(() => window.dashRequest.scope),'All')
  await page.setViewportSize({width:640,height:680})
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await page.click('#dash-check')
  await page.waitForSelector('#review-body')
  assert.equal(await page.evaluate(() => window.vote),null)
  assert.deepEqual(await page.evaluate(() => window.controls),[])
  await page.click('a[href="#home"]')
  await page.click('#dashboard [data-panel=logs]')
  await page.waitForSelector('#logs[open]')
})

/** 空项目不伪造趋势，读取失败可重试，清除项目后迟到的成功响应不可复活统计。 */
test('dashboard handles empty projects, retries and stale responses',async function dashboardRecovery(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.evaluate(() => {window.dashFail=true})
  await page.click('#dashboard summary')
  await page.waitForFunction(() => document.getElementById('dash-status').textContent.includes('统计失败'))
  await page.evaluate(() => {window.dashFail=false})
  await page.click('#dash-refresh')
  assert.equal(await page.locator('#dash-chart button').count(),0)
  assert.match(await page.textContent('#dash-status'),/尚未创建/)
  await page.evaluate(() => {window.dashPending=true})
  await page.click('#dash-refresh')
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  await page.waitForSelector('#project-report',{state:'hidden'})
  await page.evaluate(() => window.resolveDash({version:99}))
  assert.equal(await page.textContent('#dash-version'),'')
  assert.equal(await page.textContent('#dash-counts'),'')
})

/** 验证整组位移、缩放与视口持久化，另存草稿前旧版本布局不受影响。 */
test('board persists groups and viewport independently of versions',async function layoutPersistence(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.click('#recipe-groups summary')
  await page.check('#recipe-members input[value=Source]')
  await page.check('#recipe-members input[value=Execute]')
  await page.fill('#recipe-cluster','校验 <b>')
  await page.click('#recipe-group')
  await page.click('#recipe-larger')
  const source = page.locator('#recipe-map [data-kind=Source]')
  const end = page.locator('#recipe-map [data-kind=Execute]')
  await source.scrollIntoViewIfNeeded()
  const box = await source.boundingBox()
  await page.mouse.move(box.x+20,box.y+24)
  await page.mouse.down()
  await page.mouse.move(box.x+75,box.y+35,{steps:4})
  await page.mouse.up()
  assert.equal(await source.evaluate(el => el.style.left),'58px')
  assert.equal(await end.evaluate(el => el.style.left),'342px')
  await page.evaluate(/** 缩小视口模拟笔记本屏幕，触发真实滚动事件。 */ function scrollMap() {
    const map = document.querySelector('#recipe-map')
    map.style.width = '320px'
    map.scrollLeft = 68
  })
  await page.waitForFunction(() => window.layout?.layout.left === 68)
  await page.click('#recipe-reload')
  assert.equal(await page.textContent('#recipe-zoom'),'110%')
  assert.equal(await page.locator('#recipe-map').evaluate(el => el.scrollLeft),68)
  assert.equal(await source.evaluate(el => el.style.left),'58px')
  assert.equal(await end.getAttribute('data-group'),'校验 <b>')
  assert.equal(await page.evaluate(() => window.graph.version),0)
  await page.click('#recipe-groups summary')
  await page.click('#recipe-ungroup')
  assert.equal(await page.locator('#recipe-map [data-group]').count(),0)
  await page.click('#recipe-undo')
  await page.fill('#recipe-title','下一版')
  await page.click('#recipe-smaller')
  await page.click('#recipe-preview')
  assert.equal(await page.evaluate(() => window.layout.layout.zoom),110)
  await page.click('#recipe-save')
  await page.click('#recipe-reload')
  assert.equal(await page.textContent('#recipe-zoom'),'100%')
  assert.equal(await page.evaluate(() => window.graph.version),1)
  assert.equal(await page.locator('#recipe-map [data-group]').count(),2)
  assert.equal(await page.locator('#recipe-map b').count(),0)
})

/** 写入冲突应保留视图并给出恢复入口，不伪造已保存标记。 */
test('board exposes layout conflicts and avoids occupied cards',async function layoutConflict(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),layoutError:true})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.click('#recipe-smaller')
  await page.waitForSelector('#recipe-retry')
  assert.match(await page.textContent('#recipe-persist'),/重新加载/)
  assert.equal(await page.textContent('#recipe-zoom'),'90%')
  const points = await page.evaluate(/** 固定节点占用相邻列的首格，自动节点必须避开。 */ function occupied() {
    return [...arrangeGraph([{kind:'A',needs:[]},{kind:'B',needs:['A']},{kind:'C',needs:[]}],
      {A:{x:292,y:8}},[{name:'第一组',members:['A','B']}]).values()]
  })
  assert.deepEqual(points,[{x:292,y:8},{x:292,y:86},{x:8,y:182}])
})

/** 目录筛选只影响新增选项，编号回收与面板切换不复用已填的任务。 */
test('node registry filters slots and renders typed configuration',async function registryPanels(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.selectOption('#recipe-category','AI 任务')
  assert.equal(await page.inputValue('#recipe-kind'),'Agent1')
  assert.match(await page.textContent('#recipe-description'),/逐次授权/)
  await page.click('#recipe-add')
  await page.fill('#recipe-task','任务甲')
  await page.click('#recipe-add')
  assert.equal(await page.textContent('#recipe-name'),'Agent 2')
  assert.equal(await page.inputValue('#recipe-task'),'')
  await page.click('#recipe-map [data-kind=Agent1]')
  assert.equal(await page.inputValue('#recipe-task'),'任务甲')
  await page.click('#recipe-remove')
  assert.equal(await page.inputValue('#recipe-kind'),'Agent1')
  await page.fill('#recipe-search','退出码')
  assert.equal(await page.isDisabled('#recipe-add'),true)
  await page.selectOption('#recipe-category','')
  assert.equal(await page.inputValue('#recipe-kind'),'Command1')
  await page.click('#recipe-add')
  assert.equal(await page.isVisible('#recipe-agent'),false)
  assert.equal(await page.inputValue('#recipe-mode'),'Check')
  assert.match(await page.textContent('#recipe-contract'),/真实退出码/)
  await page.fill('#recipe-search','人工审批')
  await page.click('#recipe-add')
  assert.equal(await page.isVisible('#recipe-command'),false)
  assert.equal(await page.isVisible('#recipe-approval'),true)
  assert.match(await page.textContent('#recipe-contract'),/原生确认/)
})

/** 目录异常时不接受模板修改，项目其他区域仍能打开。 */
test('node registry failure disables editing without blocking projects',async function registryError(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),noRegistry:true})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  assert.match(await page.textContent('#recipe-status'),/停用模板编辑/)
  assert.equal(await page.isDisabled('#recipe-save'),true)
  assert.equal(await page.isVisible('#recipe-library'),false)
  await page.click('#recipe [data-page="center"]')
  await page.waitForSelector('#center-panel')
  assert.equal(await page.isVisible('#center-panel'),true)
})

/** 通过真实表单验证节点复用、撤销、映射连线保护以及目录删除后的完整实例快照。 */
test('custom instances reuse declarations and protect mapped dependencies',async function customNodes(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.click('#custom > summary')
  await page.fill('#custom-name','提取风险')
  await page.fill('#custom-template','找出 {{limit}} 个风险')
  await page.click('#custom-param')
  await page.fill('#custom-parameters input[aria-label="参数名"]','limit')
  await page.selectOption('#custom-parameters select','Integer')
  await page.fill('#custom-parameters input[aria-label="默认值"]','3')
  await page.fill('#custom-output','risks')
  await page.click('#custom-save')
  await page.fill('#custom-arguments [data-parameter=limit]','5')
  await page.click('#custom-add')
  assert.match(await page.textContent('#custom-preview'),/找出 5 个风险/)
  await page.fill('#custom-values input','7')
  await page.click('#recipe-map [data-kind=Source]')
  await page.click('#recipe-save')
  assert.match(await page.textContent('#recipe-status'),/应用或还原/)
  await page.click('#recipe-map [data-kind=Agent1]')
  assert.equal(await page.inputValue('#custom-values input'),'7')
  await page.click('#custom-apply')
  assert.match(await page.textContent('#custom-preview'),/找出 7 个风险/)
  await page.click('#recipe-undo')
  assert.match(await page.textContent('#custom-preview'),/找出 5 个风险/)
  await page.click('#custom-new')
  await page.fill('#custom-name','评审 <img>')
  await page.fill('#custom-template','核对边界')
  await page.fill('#custom-inputs','evidence')
  await page.click('#custom-save')
  await page.click('#custom-add')
  assert.match(await page.textContent('#custom-status'),/选择上游/)
  await page.selectOption('#custom-arguments select','1')
  await page.click('#custom-add')
  assert.deepEqual(await page.evaluate(() => window.compiled.bindings),[{input:'evidence',slot:1,output:'risks'}])
  assert.equal(await page.isDisabled('#recipe-needs input[value=Agent1]'),true)
  assert.equal(await page.isDisabled('#recipe-when'),true)
  assert.equal(await page.isVisible('#recipe-task'),false)
  await page.click('#recipe-map [data-kind=Agent1]')
  assert.equal(await page.isDisabled('#recipe-remove'),true)
  await page.click('#recipe-link')
  await page.click('#recipe-map [data-kind=Agent2]')
  assert.match(await page.textContent('#recipe-status'),/输入映射/)
  await page.click('#recipe-map [data-kind=Agent2]')
  await page.click('#recipe-link')
  await page.click('#recipe-map [data-kind=Execute]')
  await page.click('#custom-delete')
  await page.click('#decision [value=accept]')
  await page.click('#recipe-save')
  await page.click('#recipe-reload')
  await page.click('#recipe-map [data-kind=Agent2]')
  assert.match(await page.textContent('#custom-preview'),/evidence ← Agent 1.risks/)
  assert.equal(await page.locator('#recipe img').count(),0)
  const graph = await page.evaluate(() => window.graph)
  assert.deepEqual(graph.steps[3].needs,[{Agent:1}])
  assert.equal(graph.steps[2].agent.task,'找出 5 个风险')
  await page.click('#custom-reuse')
  assert.equal(await page.inputValue('#custom-name'),'评审 <img> 副本')
  await page.click('#custom-save')
  await page.selectOption('#custom-arguments select','1')
  await page.click('#custom-add')
  assert.equal(await page.locator('#recipe-map [data-kind=Agent3]').count(),1)
})

/** 目录写入冲突不清空作者输入，切项目时未保存定义也须确认。 */
test('custom definition conflict retains unsaved fields',async function customConflict(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),customError:true})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.click('#custom > summary')
  await page.fill('#custom-name','保留定义')
  await page.fill('#custom-template','核对测试')
  await page.click('#custom-save')
  assert.match(await page.textContent('#custom-status'),/刷新/)
  await page.click('#custom-refresh')
  await page.click('#decision [value=cancel]')
  assert.equal(await page.inputValue('#custom-name'),'保留定义')
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  await page.click('#decision [value=cancel]')
  await page.click('a[href="#designer"]')
  assert.equal(await page.inputValue('#custom-template'),'核对测试')
})

/** 个人模式不主动访问服务，失败时丢弃旧结论，断开后不残留历史和身份。 */
test('optional team space requires explicit project connection and reread', async function optionalTeam(t) {
  const team = {origin:'https://example.org',local:'b'.repeat(64),workspace:{
    member:'alice',role:'Publisher',space:'c'.repeat(32),entries:[{member:'bob',kind:'Published',author:'bob',version:9,revision:'a'.repeat(64),at:1000}]
  }}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),team})
  await page.setViewportSize({width:640,height:540})
  await page.click('#home-open')
  await page.click('a[href="#team"]')
  assert.equal(await page.evaluate(() => window.teamCalls),undefined)
  await page.click('#team-connect')
  await page.waitForSelector('#team-view')
  assert.match(await page.textContent('#team-status'),/摘要不同/)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await page.evaluate(() => { window.conflict = true })
  await page.click('#team-publish')
  await page.waitForSelector('#team-view',{state:'hidden'})
  assert.match(await page.textContent('#team-status'),/冲突/)
  assert.deepEqual(await page.evaluate(() => window.teamCalls),[
    {selection:0,action:{kind:'Connect'}},
    {selection:0,action:{kind:'Publish',revision:team.local,expected:9}}
  ])
  await page.evaluate(() => { window.conflict = false })
  await page.click('#team-refresh')
  await page.waitForSelector('#team-view')
  await page.click('#team-leave')
  await page.waitForSelector('#team-connect')
  assert.equal(await page.textContent('#team-history'),'')
  assert.equal(await page.textContent('#team-mode'),'个人离线')
})

/** 双人面板分开呈现指派与决定，本机原文只作为文本阅读且不随动作发送。 */
test('team task is assigned and reviewed against a matching local revision', async function reviewTeam(t) {
  for (const role of ['Publisher','Reviewer']) {
    const author = role === 'Publisher'
    const revision = 'd'.repeat(64)
    const entry = {member:'alice',author:'alice',kind:author?'Published':'Assigned',reviewer:author?null:'bob',revision,version:2,at:200}
    const team = {origin:'https://example.org',local:revision,material:author?null:'<b>本机需求</b>',
      workspace:{member:author?'alice':'bob',space:'c'.repeat(32),role,entries:[entry]}}
    const page = await open(t,installDesktop,{home:true,project:sampleProject(),team})
    await page.click('#home-open')
    await page.click('a[href="#team"]')
    await page.click('#team-connect')
    await page.waitForSelector('#team-view')
    assert.equal(await page.isVisible('#team-publish'),false)
    assert.equal(await page.isVisible('#team-assignment'),author)
    assert.equal(await page.isVisible('#team-decision'),!author)
    if (author) {
      await page.fill('#team-reviewer','bob')
      await page.click('#team-assign')
    } else {
      assert.equal(await page.locator('#team-material b').count(),0)
      assert.match(await page.textContent('#team-material'),/本机需求/)
      await page.click('#team-approve')
    }
    const decision = author ? {kind:'Assign',reviewer:'bob'} : {kind:'Approve'}
    assert.deepEqual(await page.evaluate(() => window.teamCalls[1].action),{kind:'Review',decision,expected:2,revision})
    await page.click('a[href="#project"]')
    await page.click('#clear-project')
    await page.waitForFunction(() => document.querySelector('#team-panel').hidden)
    assert.equal(await page.textContent('#team-material'),'')
  }
})

/** Git 分享只传摘要与期望版本，提交号来自宿主，退出后删除投影。 */
test('team Git association is explicit and never supplied by the page', async function gitTeam(t) {
  const commit = 'e'.repeat(40)
  const team = {origin:'https://example.org',local:'b'.repeat(64),workspace:{
    member:'alice',role:'Publisher',space:'c'.repeat(32),entries:[{member:'alice',author:'alice',kind:'Published',version:1,revision:'a'.repeat(64),commit,at:1000}]
  }}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),team})
  await page.click('#home-open')
  await page.click('a[href="#team"]')
  await page.click('#team-connect')
  await page.waitForSelector('#team-commit')
  assert.ok((await page.textContent('#team-commit')).includes(commit))
  await page.click('#team-publish-git')
  assert.deepEqual(await page.evaluate(() => window.teamCalls[1].action),{kind:'PublishGit',expected:1,revision:team.local})
  await page.click('#team-leave')
  assert.equal(await page.textContent('#team-commit'),'')
})

/** 同摘要的历史意见仍标记旧版，拒绝超长评论，重读仅恢复同一任务的草稿。 */
test('team comments keep the original publication and clear private input on leave', async function teamComments(t) {
  const revision = 'a'.repeat(64)
  const team = {origin:'https://example.org',local:revision,targets:['FR-1'],workspace:{
    member:'alice',role:'Publisher',space:'c'.repeat(32),publication:5,
    entries:[{member:'alice',author:'alice',reviewer:'bob',kind:'Assigned',version:6,revision,at:200}],
    comments:[{id:1,publication:1,revision,at:100,member:'bob',note:{text:'<b>旧意见</b>',target:null}}]
  }}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),team})
  await page.setViewportSize({width:640,height:560})
  await page.click('#home-open')
  await page.click('a[href="#team"]')
  await page.click('#team-connect')
  await page.waitForSelector('#team-note')
  assert.match(await page.textContent('#team-comments'),/历史发布 #1/)
  assert.equal(await page.locator('#team-comments b').count(),0)
  // 评论与任务共用单份文本上限：旧上限 161 个汉字已放开，只拦超过 256 KiB 的输入。
  await page.fill('#team-note','需'.repeat(161))
  assert.ok(await page.isEnabled('#team-send'))
  await page.fill('#team-note','需'.repeat(87382))
  assert.ok(await page.isDisabled('#team-send'))
  await page.selectOption('#team-target','FR-1')
  await page.fill('#team-note','本次意见')
  await page.evaluate(() => { window.conflict = true })
  await page.click('#team-send')
  await page.waitForSelector('#team-view',{state:'hidden'})
  await page.evaluate(() => { window.conflict = false })
  await page.click('#team-refresh')
  await page.waitForSelector('#team-note')
  assert.equal(await page.inputValue('#team-note'),'本次意见')
  await page.click('#team-send')
  assert.deepEqual(await page.evaluate(() => window.teamCalls.at(-1).action),{kind:'Comment',expected:6,revision,note:{target:'FR-1',text:'本次意见'}})
  assert.equal(await page.inputValue('#team-note'),'')
  await page.fill('#team-note','本机草稿')
  await page.click('#team-leave')
  assert.equal(await page.textContent('#team-comments'),'')
  assert.equal(await page.inputValue('#team-note'),'')
})

/** 评论可以分段：回车换行而不提交，换行随原文发送，评论、阻塞问题与引用上下文都保留段落。 */
test('team comments accept paragraphs and keep line breaks', async function teamParagraphs(t) {
  const revision = 'a'.repeat(64)
  const team = {origin:'https://example.org',local:revision,targets:['FR-1','FR-2'],workspace:{
    member:'alice',role:'Publisher',space:'c'.repeat(32),publication:5,
    entries:[{member:'alice',author:'alice',reviewer:'bob',kind:'Assigned',version:6,revision,at:200}],
    comments:[{id:1,publication:5,revision,at:100,member:'bob',note:{text:'第一段\n\n第二段',target:null}}],
    issues:[{root:{id:2,kind:'Issue',publication:5,revision,at:100,member:'bob',note:{text:'问题一\n问题二',target:null}},resolved:false}]
  }}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),team})
  await page.click('#home-open')
  await page.click('a[href="#team"]')
  await page.click('#team-connect')
  await page.waitForSelector('#team-note')
  assert.equal(await page.evaluate(() => document.querySelector('#team-note').tagName),'TEXTAREA')
  assert.equal(await page.textContent('#team-comments p'),'第一段\n\n第二段')
  assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector('#team-issues li')).whiteSpace),'pre-wrap')
  await page.click('#team-issues button')
  assert.match(await page.textContent('#team-context'),/问题一\n问题二/)
  // 回车只换行，不触发发送。
  await page.fill('#team-note','第一段')
  await page.press('#team-note','Enter')
  await page.keyboard.type('第二段')
  assert.equal(await page.inputValue('#team-note'),'第一段\n第二段')
  assert.equal(await page.evaluate(() => window.teamCalls.length),1)
  await page.click('#team-send')
  const action = await page.evaluate(() => window.teamCalls.at(-1).action)
  assert.equal(action.kind,'Discuss')
  assert.deepEqual(action.change,{kind:'Reply',parent:2,note:{target:null,text:'第一段\n第二段'}})
})

/** 待办只读本机，能定位团队面板和审批入口，不代替用户发起连接、评审或恢复。 */
test('inbox shows local blockers and last team snapshot without network calls', async function readInbox(t) {
  const inbox = {local:{run:6,stage:'Design',status:'Active',review:{Check:{action:'冻结设计',issues:2}}},team:{Checked:{version:9,task:'Review'}}}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),inbox})
  await page.setViewportSize({width:640,height:550})
  await page.click('#home-open')
  await page.click('#inbox > summary')
  await page.waitForSelector('#inbox-content')
  assert.match(await page.textContent('#inbox-local'),/运行 #6.*冻结设计.*2 项阻塞/)
  assert.match(await page.textContent('#inbox-team'),/上次核对 #9.*待你评审/)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await page.click('#inbox-discuss')
  await page.waitForSelector('#team-connect')
  await page.click('a[href="#home"]')
  assert.equal(await page.evaluate(() => window.teamCalls),undefined)
  await page.evaluate(() => { window.inboxSnapshot = {local:{run:6,stage:'Design',review:'Inactive'},team:{Checked:{version:10,task:'Revise'}}} })
  await page.click('#inbox-refresh')
  await page.waitForSelector('#inbox-edit')
  assert.equal(await page.isVisible('#inbox-review'),false)
  assert.ok(await page.isVisible('#inbox-center'))
  await page.evaluate(() => { window.inboxSnapshot = {local:null,team:'Offline'} })
  await page.click('#inbox-refresh')
  await page.waitForSelector('#inbox-content')
  assert.match(await page.textContent('#inbox-team'),/个人离线/)
  assert.equal(await page.isVisible('#inbox-discuss'),false)
  assert.equal(await page.evaluate(() => window.teamCalls),undefined)
})

/** 离开首页和清除选择后收到的旧待办不能覆盖新项目。 */
test('inbox ignores stale results after leaving a project', async function staleInbox(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),inbox:{local:null,team:'Stale'}})
  await page.click('#home-open')
  await page.evaluate(() => { window.waitInbox = true })
  await page.click('#inbox > summary')
  await page.waitForFunction(() => !!window.finishInbox)
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  await page.waitForFunction(() => document.querySelector('#inbox').hidden)
  await page.evaluate(() => window.finishInbox())
  assert.equal(await page.textContent('#inbox-team'),'')
  assert.equal(await page.textContent('#inbox-local'),'')
})

/** 定位直接退出连线模式，保持依赖和撤销栈。修改后销毁所有旧标记，消息只能按文本展示。 */
test('recipe diagnostics locate the problem without editing an edge',async function locateProblem(t) {
  const diagnosis = {findings:[{node:'Docs',message:'<b>缺少后续</b>',hint:'检查出口依赖'},{node:null,message:'全图提示',hint:'检查模板'}],scenarios:[]}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),diagnosis})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.selectOption('#recipe-kind','Docs')
  await page.click('#recipe-add')
  await page.click('#recipe-map [data-kind=Source]')
  await page.click('#recipe-link')
  await page.click('#recipe-diagnose')
  await page.waitForSelector('#recipe-findings button')
  assert.equal(await page.locator('#recipe-findings b').count(),0)
  assert.equal(await page.locator('#recipe-findings li').count(),2)
  assert.equal(await page.locator('#recipe-findings button').count(),1)
  assert.equal(await page.locator('#recipe-map [data-finding=error]').count(),1)
  assert.equal(await page.isVisible('#recipe-scenario'),false)
  await page.focus('#recipe-findings button')
  await page.keyboard.press('Enter')
  await page.waitForFunction(() => document.activeElement.dataset.kind === 'Docs')
  assert.equal(await page.isChecked('#recipe-needs input[value=Source]'),false)
  assert.equal(await page.getAttribute('#recipe-link','aria-pressed'),'false')
  await page.click('#recipe-undo')
  assert.equal(await page.locator('#recipe-map [data-kind=Docs]').count(),0)
  assert.equal(await page.isVisible('#recipe-diagnosis'),false)
  assert.equal(await page.evaluate(() => window.graph.version),0)
})

/** 每次诊断只读一次草稿，切换假设不请求宿主，冲突后不丢失未保存内容。 */
test('recipe diagnostic scenarios stay local and clear after edits',async function simulateRecipe(t) {
  const inputs = ['Source','Docs','Cases','Cargo','Trace']
  const scenarios = Array.from({length:32},(_,i) => ({allowed:!!(i&1),hits:i&1?['Source','Execute']:['Source'],batches:0}))
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),diagnosis:{findings:[],inputs,scenarios}})
  await page.setViewportSize({width:640,height:540})
  await page.click('#home-open')
  await page.click('a[href="#center"]')
  await page.click('#center-designer')
  await page.waitForSelector('#recipe-map button')
  await page.fill('#recipe-title','测试草稿')
  await page.click('#recipe-diagnose')
  await page.waitForSelector('#recipe-sample')
  assert.match(await page.textContent('#recipe-summary'),/16 \/ 32/)
  assert.match(await page.textContent('#recipe-sample'),/可继续/)
  await page.locator('#recipe-inputs input').first().uncheck()
  assert.match(await page.textContent('#recipe-sample'),/被阻断/)
  assert.equal(await page.evaluate(() => window.diagnosticCalls.length),1)
  assert.equal(await page.evaluate(() => window.diagnosticCalls[0].draft.name),'测试草稿')
  assert.equal(await page.evaluate(() => window.graph.version),0)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await page.fill('#recipe-title','冲突后保留')
  assert.equal(await page.isVisible('#recipe-diagnosis'),false)
  await page.evaluate(() => {window.diagnosticError = true})
  await page.click('#recipe-diagnose')
  await page.waitForFunction(() => document.querySelector('#recipe-status').textContent.includes('其他窗口'))
  assert.equal(await page.inputValue('#recipe-title'),'冲突后保留')
  assert.equal(await page.isVisible('#recipe-diagnosis'),false)
})
/** 书签读取和移除离线可用，重连只交编号，停用评审人不参与补全。 */
test('team bookmarks are local and reconnect by id', async function teamBookmarks(t) {
  const team = {origin:'https://example.org',workspace:{space:'a'.repeat(32),member:'alice',role:'Publisher',entries:[],
    directory:{name:'研发',members:[{name:'bob',role:'Reviewer',active:true},{name:'old',role:'Reviewer',active:false}]}}}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),team})
  await page.click('#home-open')
  await page.click('a[href="#team"]')
  await page.click('#team-list')
  assert.equal(await page.evaluate(() => window.teamCalls),undefined)
  await page.getByRole('button',{name:'重连',exact:true}).click()
  assert.deepEqual(await page.evaluate(() => window.teamCalls),[{selection:0,action:{kind:'Reconnect',id:7}}])
  assert.equal(await page.textContent('#team-name'),'研发')
  assert.match(await page.textContent('#team-members'),/已停用/)
  assert.equal(await page.locator('#team-candidates option').count(),1)
  await page.click('#team-save')
  assert.deepEqual(await page.evaluate(() => window.bookmarkRequest.action),{kind:'Save'})
  await page.click('#team-leave')
  assert.equal(await page.textContent('#team-members'),'')
  await page.getByRole('button',{name:'移除书签'}).click()
  assert.deepEqual(await page.evaluate(() => window.bookmarkRequest.action),{kind:'Remove',id:7})
  assert.equal(await page.evaluate(() => window.teamCalls.length),2)
})
/** 引用沿用原始位置，当前评审人可处置，未解决时禁止通过。 */
test('team issues lock approval and preserve reply target', async function teamIssues(t) {
  const revision = 'a'.repeat(64)
  const root = {id:2,publication:1,member:'bob',kind:'Issue',note:{target:'FR-1',text:'<em>遗漏</em>'}}
  const team = {origin:'https://example.org',local:revision,targets:['FR-1'],material:'验收',workspace:{
    member:'bob',role:'Reviewer',space:'c'.repeat(32),publication:1,issues:[{root,resolved:false}],
    entries:[{author:'alice',member:'alice',reviewer:'bob',kind:'Assigned',version:2,revision,at:123}],comments:[]}}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),team})
  await page.click('#home-open')
  await page.click('a[href="#team"]')
  await page.click('#team-connect')
  assert.ok(await page.isDisabled('#team-approve'))
  assert.equal(await page.locator('#team-issues em').count(),0)
  await page.click('#team-issues button:first-of-type')
  assert.ok(await page.isDisabled('#team-target'))
  await page.fill('#team-note','已核对')
  await page.click('#team-send')
  assert.deepEqual(await page.evaluate(() => window.teamCalls.at(-1).action.change),{kind:'Reply',parent:2,note:{target:'FR-1',text:'已核对'}})
  await page.click('#team-issues button[data-resolve]')
  assert.deepEqual(await page.evaluate(() => window.teamCalls.at(-1).action.change),{kind:'Resolve',parent:2,resolved:true})
  await page.fill('#team-note','缺少验收条件')
  await page.click('#team-issue')
  assert.equal(await page.evaluate(() => window.teamCalls.at(-1).action.change.kind),'Issue')
})

/** 退回后只让原作者送审新摘要，提交号留给原生宿主读取。 */
test('team resubmission uses the original reviewer', async function resubmission(t) {
  const team = {origin:'https://example.org',local:'b'.repeat(64),workspace:{
    member:'alice',role:'Publisher',space:'c'.repeat(32),publication:1,
    entries:[{author:'alice',member:'bob',reviewer:'bob',kind:'Rejected',version:3,revision:'a'.repeat(64),commit:'c'.repeat(40),at:123}]}}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),team})
  await page.click('#home-open')
  await page.click('a[href="#team"]')
  await page.click('#team-connect')
  assert.match(await page.textContent('#team-resubmit'),/Git.*bob/)
  await page.click('#team-resubmit')
  assert.deepEqual(await page.evaluate(() => window.teamCalls.at(-1).action),{kind:'Resubmit',reviewer:'bob',expected:3,revision:team.local})
})
/** 调试只有勾选才传路径。暂停号逐次消费，历史切换不改变控制目标，结束后旧通道失效。 */
test('debug steps and continues by pause id with bounded text views',async function debugControls(t) {
  const id = '子流程1@v2/Agent(1)'
  const frozen = {template:3,route:{allowed:true,children:[],outcomes:[],batches:[{nodes:[id]}]}}
  const page = await open(t,installDesktop,{home:true,project:sampleProject(),frozen})
  await page.setViewportSize({width:640,height:560})
  await page.click('#home-open')
  await page.click('a[href="#pipeline"]')
  await page.check('#pipe-tasks input')
  await page.fill('#pipe-note','复核全部任务')
  await page.check('#debug-enable')
  await page.check('#debug-points input[value="Execute"]')
  await page.click('#pipe-start')
  await page.waitForSelector('#pipe-cancel')
  assert.deepEqual(await page.evaluate(() => window.debugPlan),{points:['Execute']})
  await page.evaluate(id => window.pipeStream.onmessage({Inspect:[id,'<b>输入</b>',1]}),id)
  assert.equal(await page.locator('#debug-input b').count(),0)
  await page.click('#debug-step')
  assert.deepEqual(await page.evaluate(() => window.lastControl),{run:0,pause:1,step:true})
  assert.ok(await page.isDisabled('#debug-step'))
  /** 模拟上游完成以及根验证前的第二次暂停。 */
  await page.evaluate(function pauseAgain(id) {
    window.pipeStream.onmessage({Result:[id,'本次输出']})
    window.pipeStream.onmessage({Inspect:['Execute','测试 2 项',2]})
  },id)
  await page.selectOption('#debug-node',id)
  assert.equal(await page.textContent('#debug-output'),'本次输出')
  assert.match(await page.textContent('#debug-status'),/Execute/)
  await page.click('#debug-continue')
  assert.deepEqual(await page.evaluate(() => window.lastControl),{run:0,pause:2,step:false})
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
  await page.click('#pipe-cancel')
  await page.waitForSelector('#pipe-cancel',{state:'hidden'})
  await page.evaluate(() => window.pipeStream.onmessage({Inspect:['旧节点','无效',3]}))
  assert.ok(await page.isDisabled('#debug-step'))
  assert.doesNotMatch(await page.textContent('#debug-input'),/无效/)
})
/** 未选项目只提供本机导航，草稿与专注模式跨页面保留，切项目复位。 */
test('workbench connects pages without connecting teams and keeps designer drafts', async function workbench(t) {
  const page = await open(t,installDesktop,{home:true,project:sampleProject()})
  await page.setViewportSize({width:640,height:540})
  await page.click('a[href="#team"]')
  await page.waitForSelector('#team-empty')
  assert.equal(await page.isVisible('#team-connect'),false)
  await page.click('#team-empty button')
  await page.click('#home-open')
  await page.click('#home-links [data-page="designer"]')
  await page.fill('#recipe-review','确认接口兼容性')
  await page.click('#recipe-focus')
  assert.equal(await page.isVisible('#recipe-phases'),false)
  for (const mode of ['dark','light']) {
    // 标题栏单键按当前实际明暗翻转，初始为浅色，两轮顺序恰好是 dark 再 light。
    await page.evaluate(() => document.getElementById('theme-toggle').click())
    await page.waitForSelector(`html[data-mode=${mode}]`)
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),640)
    await page.click('a[href="#home"]')
    await page.click('#home-links [data-page="team"]')
    await page.waitForSelector('#team-connect')
    assert.equal(await page.evaluate(() => window.teamCalls),undefined)
    await page.keyboard.press('Control+k')
    await page.fill('#quick-query','recipe')
    await page.keyboard.press('Enter')
    await page.waitForSelector('#designer')
    assert.equal(await page.getAttribute('#recipe-focus','aria-pressed'),'true')
    assert.equal(await page.inputValue('#recipe-review'),'确认接口兼容性')
  }
  await page.click('#recipe-focus')
  await page.click('#recipe-undo')
  assert.equal(await page.inputValue('#recipe-review'),'')
  await page.click('#recipe-focus')
  await page.click('a[href="#project"]')
  await page.click('#clear-project')
  if (await page.isVisible('#decision')) await page.click('#decision button[value=accept]')
  await page.click('a[href="#designer"]')
  await page.waitForSelector('#designer-empty')
  assert.equal(await page.getAttribute('#recipe-focus','aria-pressed'),'false')
  assert.equal(await page.evaluate(() => window.teamCalls),undefined)
})

/**
 * 知识/审批/Agent/流水线/追踪五个工作区工具栏中，链接式 .jump 按钮曾因
 * .workspace .jump 的 margin-top:10px 在 flex 居中行内整体下移 5px。
 * 这里以几何中心差锁定“同一水平线”，并保证独立成行的 jump 段前间距不被波及。
 */
test('toolbar jump actions align with solid buttons on one center line', async function toolbarAlignment(t) {
  const page = await open(t, installDesktop, {home:true})
  await page.setViewportSize({width:1280,height:800})
  /** @type {{name:string,ref:string,jump:string}[]} 反馈的五组“实体按钮 + 跳转按钮”。 */
  const groups = [
    {name:'knowledge', ref:'#knowledge-refresh', jump:'#knowledge .jump[data-page="agent"]'},
    {name:'review', ref:'#review-refresh', jump:'#review .jump[data-page="pipeline"]'},
    {name:'agent', ref:'#agent-schedule', jump:'#agent .jump[data-page="center"]'},
    {name:'pipeline', ref:'#pipe-refresh', jump:'#pipeline .jump[data-page="trace"]'},
    {name:'trace', ref:'#trace-refresh', jump:'#trace .jump[data-page="center"]'}
  ]
  const metrics = await page.evaluate((defs) => {
    // 业务区默认 hidden；这里只读取几何，统一展开让五个工具栏在同一文档内完成布局。
    document.querySelectorAll('section.workspace').forEach((section) => { section.hidden = false })
    return defs.map((g) => {
      const ref = document.querySelector(g.ref)
      const jump = document.querySelector(g.jump)
      const rr = ref.getBoundingClientRect()
      const jr = jump.getBoundingClientRect()
      return {
        name: g.name,
        delta: Math.abs((jr.top + jr.height / 2) - (rr.top + rr.height / 2)),
        jumpMarginTop: getComputedStyle(jump).marginTop
      }
    })
  }, groups)
  for (const metric of metrics) {
    assert.equal(metric.jumpMarginTop, '0px', `${metric.name} 工具栏内的 jump 不应保留上外边距`)
    assert.ok(metric.delta <= 1, `${metric.name} 跳转按钮与基准按钮中心偏差 ${metric.delta.toFixed(2)}px 应不超过 1px`)
  }
  // 非 .tools 内独立成行的 jump（如 Agent 区“管理项目知识”）仍保留 10px 段前距。
  const standaloneMargin = await page.evaluate(() => getComputedStyle(document.querySelector('#agent .jump[data-page="knowledge"]')).marginTop)
  assert.equal(standaloneMargin, '10px', '工具行修复不应影响正文流中独立 jump 的段前间距')
})
