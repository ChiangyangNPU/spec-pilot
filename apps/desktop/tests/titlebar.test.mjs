/**
 * 自定义桌面标题栏的浏览器回归。
 *
 * 真实窗口控制、装饰开关与红绿灯由 Tauri/Rust 和各系统窗口管理器负责，
 * 这里只验证渲染层契约：标题栏的显示条件、布局避让、按钮/拖拽/双击手势、
 * 最大化图标同步、主题变量跟随以及 macOS/Windows 平台变体。
 * 每个用例使用独立上下文并注入最小窗口 API 模拟；普通浏览器降级单独覆盖。
 */
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test, before, after } from 'node:test'
import { chromium } from 'playwright'

/** 与 settings.test.mjs 相同的页面入口（file:// 直接加载内置 ui）。 */
const url = new URL('../ui/index.html', import.meta.url).href
/** 固定 Windows UA，保证在 Ubuntu CI 上也验证 Win/Linux 按钮簇布局。 */
const WIN_UA = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36'
/** 固定 macOS UA，验证红绿灯避让且不渲染自绘按钮。 */
const MAC_UA = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15'
/** 固定 Linux UA，验证与 Windows 相同的左侧镜像布局和自绘按钮簇。 */
const LINUX_UA = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36'

let browser

/** 启动一次浏览器进程；开发机可用 BROWSER_CHANNEL 指定已安装的 Chrome。 */
async function launchBrowser() {
  browser = await chromium.launch(process.env.BROWSER_CHANNEL ? { channel: process.env.BROWSER_CHANNEL } : {})
}

/** 释放浏览器进程。 */
async function closeBrowser() {
  await browser?.close()
}

before(launchBrowser)
after(closeBrowser)

/**
 * 在页面脚本之前注入模拟 Tauri 窗口 API 与最小核心桥。
 * 调用记录挂在 window.__titlebarMock 上供断言；序列化后不能引用 Node 侧变量。
 */
function installDesktopShell() {
  const calls = []
  const resizeListeners = []
  let maximized = false
  window.__titlebarMock = {
    calls,
    /** 返回已注册的 resize 监听数量，验证订阅是否建立。 */
    listenerCount: () => resizeListeners.length
  }
  window.__TAURI__ = {
    core: {
      // 偏好恢复与外观同步只需要可等待的响应；set_appearance 返回明确的浅色，
      // 避免模拟环境落到系统媒体查询分支。update_info 是关于页启动时的固定契约，
      // 返回不受支持的更新配置，让更新模块提前收敛且不发起网络检查。
      invoke: async (command) => {
        if (command === 'set_appearance') return 'light'
        if (command === 'update_info') {
          return { version: '0.0.1', supported: false, restriction: '', build: null }
        }
        return null
      }
    },
    window: {
      /** 构造记录调用并可切换最大化状态的模拟窗口句柄。 */
      getCurrentWindow: () => ({
        isMaximized: async () => maximized,
        minimize: async () => { calls.push('minimize') },
        toggleMaximize: async () => {
          maximized = !maximized
          calls.push(`toggle:${maximized}`)
          resizeListeners.forEach((listener) => listener())
        },
        close: async () => { calls.push('close') },
        startDragging: async () => { calls.push('drag') },
        onResized: async (listener) => {
          resizeListeners.push(listener)
          return () => {}
        }
      })
    }
  }
}

/**
 * 创建打开工作台的隔离页面，等待标题栏与主体初始化完成。
 * @param {import('node:test').TestContext} t 测试生命周期，用于注册清理。
 * @param {object} [options] 页面选项。
 * @param {string} [options.userAgent] 覆盖 UA 以验证平台变体。
 * @param {boolean} [options.mockShell=true] 是否注入模拟 Tauri 窗口桥。
 * @returns {Promise<import('playwright').Page>} 已就绪的页面。
 */
async function openPage(t, { userAgent = WIN_UA, mockShell = true } = {}) {
  const context = await browser.newContext({
    viewport: { width: 1280, height: 820 },
    userAgent: mockShell ? userAgent : undefined,
    colorScheme: 'light'
  })
  const page = await context.newPage()
  const errors = []
  page.on('pageerror', (error) => errors.push(error.message))
  if (mockShell) await page.addInitScript(installDesktopShell)
  await page.goto(url)
  await page.waitForSelector('body:not([inert])')
  if (mockShell) await page.waitForSelector('#titlebar:not([hidden])')
  /** 关闭页面并把未捕获异常作为断言失败暴露。 */
  async function cleanup() {
    await context.close()
    assert.deepEqual(errors, [])
  }
  t.after(cleanup)
  return page
}

/**
 * 断言产品图标与主题键之间留出 8px 间隙。主题键的悬停与焦点底色铺满整个按钮盒，
 * 间隙消失时高亮方块会贴住图标；Win/Linux 下主题键在图标右侧，macOS 下在左侧。
 * @param {import('playwright').Page} page 已注入模拟桌面壳的工作台页面。
 * @returns {Promise<void>} 间隙偏离 8px 超过 1px 时断言失败。
 */
async function assertMarkThemeGap(page) {
  const gap = await page.evaluate(() => {
    const mark = document.querySelector('.titlebar-mark').getBoundingClientRect()
    const theme = document.getElementById('theme-toggle').getBoundingClientRect()
    return theme.left >= mark.right ? theme.left - mark.right : mark.left - theme.right
  })
  assert.ok(Math.abs(gap - 8) <= 1, `主题键应与产品图标留出 8px 间隙、悬停底色不贴图标，实际 ${gap}px`)
}

test('桌面壳显示自绘标题栏，并为侧栏与内容让出 40px 空间', async (t) => {
  const page = await openPage(t)
  const box = await page.locator('#titlebar').boundingBox()
  assert.ok(box, '标题栏应当渲染')
  assert.ok(Math.abs(box.y) < 1, `标题栏应贴顶，实际 y=${box.y}`)
  assert.ok(Math.abs(box.height - 40) < 1, `标题栏高度应为 40px，实际 ${box.height}`)

  assert.equal(await page.evaluate(() => getComputedStyle(document.body).paddingTop), '40px')
  assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector('aside')).top), '40px')
  assert.equal(await page.locator('.win-controls').isVisible(), true)
  for (const id of ['win-minimize', 'win-maximize', 'win-close']) {
    assert.equal(await page.locator(`#${id}`).isVisible(), true, `${id} 应可见`)
  }

  // 桌面壳为固定视口骨架：body 锁定一屏且不滚动，主内容收敛到 main 内滚动，
  // main 右缘与窗口边缘保留 12px 呼吸带，让滚动条离开最右缘。
  const skeleton = await page.evaluate(() => {
    const main = document.querySelector('main')
    const bodyRect = document.body.getBoundingClientRect()
    return {
      bodyOverflow: getComputedStyle(document.body).overflow,
      bodyFillsViewport: Math.abs(bodyRect.height - window.innerHeight) < 1,
      mainOverflowY: getComputedStyle(main).overflowY,
      mainRight: main.getBoundingClientRect().right,
      innerWidth: window.innerWidth,
      standardScrollbarWidth: getComputedStyle(document.documentElement).scrollbarWidth,
      webkitBarWidth: getComputedStyle(main, '::-webkit-scrollbar').width,
      scrollbarButtonDisplay: getComputedStyle(main, '::-webkit-scrollbar-button').display
    }
  })
  assert.equal(skeleton.bodyOverflow, 'hidden', '桌面壳 body 不应产生文档级滚动')
  assert.equal(skeleton.bodyFillsViewport, true, 'body 应锁定为一屏高（100vh）')
  assert.equal(skeleton.mainOverflowY, 'auto', 'main 应成为页面级滚动容器')
  assert.equal(skeleton.standardScrollbarWidth, 'auto',
    '不应设置标准 scrollbar-width：它会在新版 Chromium/Edge 触发带箭头的 Fluent 滚动条')
  assert.equal(skeleton.webkitBarWidth, '12px', '应通过 ::-webkit-scrollbar 声明 12px 细轨道')
  assert.equal(skeleton.scrollbarButtonDisplay, 'none', '自定义滚动条不应渲染上下单步箭头')
  assert.ok(skeleton.innerWidth - skeleton.mainRight >= 11,
    `main 右缘应与窗缘保留约 12px 呼吸带，实际间距 ${skeleton.innerWidth - skeleton.mainRight}`)

  // 展开全部工作区制造长内容后，滚动应发生在 main 内，document 自身不滚动。
  await page.evaluate(() => document.querySelectorAll('section.workspace').forEach((section) => { section.hidden = false }))
  await page.waitForTimeout(60)
  const scrollTarget = await page.evaluate(() => {
    const main = document.querySelector('main')
    return {
      mainScrollable: main.scrollHeight - main.clientHeight > 4,
      docScrollable: document.documentElement.scrollHeight - document.documentElement.clientHeight > 4
    }
  })
  assert.equal(scrollTarget.mainScrollable, true, '长内容应能在 main 内滚动')
  assert.equal(scrollTarget.docScrollable, false, 'body 锁定后 document 不应出现窗口级滚动')

  // 导航切换页面后 main 必须主动回到顶部：注入不随 section 切换隐藏的高占位，保证 main 始终可滚，
  // 这样若复位代码只调 window.scrollTo（在固定视口骨架下为空操作），scrollTop 会停留在 700 而非被高度 clamp 归零。
  await page.evaluate(() => {
    const spacer = document.createElement('div')
    spacer.id = 'test-scroll-spacer'
    spacer.style.height = '3000px'
    document.querySelector('main').appendChild(spacer)
    document.querySelector('main').scrollTop = 700
  })
  const targetHash = await page.evaluate(() => {
    const link = [...document.querySelectorAll('aside a[href^="#"]')]
      .find((item) => item.getAttribute('href') !== window.location.hash && !item.closest('dialog'))
    if (!link) return null
    const hash = link.getAttribute('href')
    link.click()
    return hash
  })
  assert.ok(targetHash, '侧栏应存在与当前页不同的导航链接')
  await page.waitForFunction((hash) => window.location.hash === hash, targetHash, { timeout: 2000 })
  await page.waitForTimeout(120)
  assert.equal(await page.evaluate(() => Math.round(document.querySelector('main').scrollTop)), 0,
    '切换页面后 main 滚动位置应复位到顶部')

  // 标题栏不放页面名，页面名只同步到 document.title 供任务栏/窗口菜单使用；
  // 产品图标是标题栏第一个子元素：贴左端、位于主题键左侧并留出间隙。侧栏不再放产品图标与名称。
  assert.equal(await page.locator('.titlebar-leading').count(), 0, '不应存在左侧图标+标题容器')
  assert.equal(await page.locator('#titlebar-title').count(), 0, '标题栏不应渲染页面标题文本')
  assert.equal(await page.locator('.titlebar-mark').evaluate((el) => el === el.parentElement.firstElementChild), true,
    '产品图标应是标题栏第一个子元素')
  assert.equal(await page.locator('.titlebar-mark').getAttribute('data-titlebar-drag'), '', '产品图标应属于拖拽区')
  const leading = await page.evaluate(() => {
    const mark = document.querySelector('.titlebar-mark').getBoundingClientRect()
    const theme = document.getElementById('theme-toggle').getBoundingClientRect()
    return {
      markLeft: mark.left, markRight: mark.right, markSize: [mark.width, mark.height],
      themeLeft: theme.left, loaded: document.querySelector('.titlebar-mark').naturalWidth > 0
    }
  })
  assert.equal(leading.loaded, true, '产品图标应成功加载 mark.svg')
  assert.deepEqual(leading.markSize, [16, 16], '产品图标应为 16×16')
  assert.ok(leading.markLeft >= 8 && leading.markLeft <= 20, `产品图标应贴近左端并留白，实际 left=${leading.markLeft}`)
  assert.ok(leading.markRight <= leading.themeLeft + 1,
    `产品图标应在主题键左侧，实际 right=${leading.markRight}、主题键 left=${leading.themeLeft}`)
  await assertMarkThemeGap(page)
  assert.equal(await page.locator('aside .brand').count(), 0, '侧栏不应再放产品图标与名称')
  assert.equal((await page.locator('aside').textContent()).includes('SpecPilot'), false, '侧栏不应出现产品名')
  const heading = (await page.locator('#heading').textContent())?.trim()
  assert.equal(await page.title(), `${heading} · SpecPilot`, 'document.title 应镜像页面一级标题')
})

test('窗口按钮调用对应 API，最大化后切换为还原图标与 aria 状态', async (t) => {
  const page = await openPage(t)
  await page.click('#win-minimize')
  await page.click('#win-close')
  await page.click('#win-maximize')
  await page.waitForTimeout(80)

  const state = await page.evaluate(() => ({
    calls: window.__titlebarMock.calls,
    maximizedClass: document.getElementById('win-maximize').classList.contains('maximized'),
    pressed: document.getElementById('win-maximize').getAttribute('aria-pressed'),
    restoreDisplay: getComputedStyle(document.querySelector('#win-maximize .ic-restore')).display,
    maxDisplay: getComputedStyle(document.querySelector('#win-maximize .ic-max')).display,
    resizeListeners: window.__titlebarMock.listenerCount()
  }))
  assert.ok(state.calls.includes('minimize'))
  assert.ok(state.calls.includes('close'))
  assert.ok(state.calls.includes('toggle:true'))
  assert.equal(state.maximizedClass, true)
  assert.equal(state.pressed, 'true')
  assert.notEqual(state.restoreDisplay, 'none')
  assert.equal(state.maxDisplay, 'none')
  assert.equal(state.resizeListeners, 1, '应订阅一次窗口 resize')

  // 按钮是交互元素，按下时不应误触发窗口拖拽。
  assert.equal(state.calls.includes('drag'), false)
})

test('拖拽区按下启动拖拽，双击标题只切换一次最大化', async (t) => {
  const page = await openPage(t)
  await page.hover('.titlebar-drag')
  await page.mouse.down()
  await page.mouse.up()
  await page.waitForTimeout(50)
  assert.ok(await page.evaluate(() => window.__titlebarMock.calls.includes('drag')))

  const before = await page.evaluate(() => window.__titlebarMock.calls.filter((c) => c.startsWith('toggle')).length)
  await page.locator('.titlebar-drag').dblclick()
  await page.waitForTimeout(80)
  const after = await page.evaluate(() => window.__titlebarMock.calls.filter((c) => c.startsWith('toggle')).length)
  assert.equal(after, before + 1, '双击应恰好触发一次 toggleMaximize')

  // 产品图标属于拖拽区而不是按钮：按下同样拖动窗口，双击同样只切换一次最大化。
  const drags = await page.evaluate(() => window.__titlebarMock.calls.filter((c) => c === 'drag').length)
  await page.hover('.titlebar-mark')
  await page.mouse.down()
  await page.mouse.up()
  await page.waitForTimeout(50)
  assert.equal(await page.evaluate(() => window.__titlebarMock.calls.filter((c) => c === 'drag').length), drags + 1,
    '在产品图标上按下应启动窗口拖拽')
  const toggles = await page.evaluate(() => window.__titlebarMock.calls.filter((c) => c.startsWith('toggle')).length)
  await page.locator('.titlebar-mark').dblclick()
  await page.waitForTimeout(80)
  assert.equal(await page.evaluate(() => window.__titlebarMock.calls.filter((c) => c.startsWith('toggle')).length), toggles + 1,
    '双击产品图标应恰好触发一次 toggleMaximize')
})

test('标题栏颜色复用主题变量，深色/色板/玻璃切换时同帧变化', async (t) => {
  const page = await openPage(t)
  const initialBg = await page.locator('#titlebar').evaluate((el) => getComputedStyle(el).backgroundColor)
  assert.ok(initialBg && initialBg !== 'rgba(0, 0, 0, 0)', '标题栏应有不透明或半透明背景')

  await page.evaluate(() => {
    document.documentElement.dataset.mode = 'dark'
    document.documentElement.dataset.palette = 'indigo'
  })
  await page.waitForTimeout(80)
  const darkBg = await page.locator('#titlebar').evaluate((el) => getComputedStyle(el).backgroundColor)
  assert.notEqual(darkBg, initialBg, '切换深色靛蓝后标题栏背景应变化')

  await page.evaluate(() => {
    document.documentElement.dataset.mode = 'light'
    document.documentElement.dataset.palette = 'glass'
  })
  await page.waitForTimeout(120)
  const glass = await page.locator('#titlebar').evaluate((el) => {
    const style = getComputedStyle(el)
    return { backdrop: style.backdropFilter || style.webkitBackdropFilter, bg: style.backgroundColor }
  })
  assert.ok(glass.backdrop && glass.backdrop !== 'none', `玻璃主题应有 backdrop-filter，实际 ${glass.backdrop}`)
})

test('macOS 隐藏自绘按钮簇，红绿灯悬浮左侧且主题键停靠标题栏右缘', async (t) => {
  const page = await openPage(t, { userAgent: MAC_UA })
  const mac = await page.evaluate(() => ({
    classes: document.documentElement.className,
    controlsDisplay: getComputedStyle(document.querySelector('.win-controls')).display
  }))
  assert.ok(mac.classes.includes('platform-mac'), `html 应有 platform-mac 类，实际 ${mac.classes}`)
  assert.equal(mac.controlsDisplay, 'none')
  assert.equal(await page.locator('#titlebar').isVisible(), true)

  // 左侧图标与标题已移除，macOS 不再需要为标题内容预留左内边距；
  // 红绿灯悬浮在空白拖拽区上，左缘 70px 内不应出现任何自绘按钮。
  assert.equal(await page.locator('.titlebar-leading').count(), 0)
  assert.equal(await page.locator('#titlebar-title').count(), 0)
  const themeBox = await page.locator('#theme-toggle').boundingBox()
  assert.ok(themeBox, '主题键应渲染')
  assert.ok(themeBox.x > 1280 - 200, `主题键应停靠右侧并远离红绿灯区域，实际 x=${themeBox.x}`)

  // macOS 没有窗口控制簇与分隔线：主题键停靠右缘，产品图标排在其右侧并作为最右元素保留右侧留白。
  assert.equal(await page.locator('#theme-toggle').isVisible(), true)
  assert.equal(await page.locator('.titlebar-separator').count(), 0, '分隔线元素应已移除')
  const right = await page.evaluate(() => {
    const theme = document.getElementById('theme-toggle')
    const mark = document.querySelector('.titlebar-mark')
    const themeRect = theme.getBoundingClientRect()
    const markRect = mark.getBoundingClientRect()
    return {
      themeRight: themeRect.right, themeOrder: getComputedStyle(theme).order,
      markLeft: markRect.left, markRight: markRect.right, markOrder: getComputedStyle(mark).order
    }
  })
  // 主题键与产品图标都排在弹性拖拽区之后（order 提升），而不是按 DOM 顺序留在左端。
  assert.equal(right.themeOrder, '2', 'macOS 主题键应通过 order 停靠右缘')
  assert.equal(right.markOrder, '3', 'macOS 产品图标应通过 order 排到主题键右侧')
  assert.ok(right.themeRight <= right.markLeft + 1,
    `产品图标应在主题键右侧，实际主题键 right=${right.themeRight}、图标 left=${right.markLeft}`)
  await assertMarkThemeGap(page)
  assert.ok(right.markRight <= 1280 - 6, `产品图标不应贴死窗口右缘，实际 right=${right.markRight}`)
})

test('Linux 与 Windows 一致：自绘按钮簇在右，产品图标与主题键镜像到标题栏左端', async (t) => {
  const page = await openPage(t, { userAgent: LINUX_UA })
  const classes = await page.evaluate(() => document.documentElement.className)
  assert.ok(classes.includes('platform-linux'), `html 应有 platform-linux 类，实际 ${classes}`)
  assert.equal(await page.locator('.win-controls').isVisible(), true)

  const geometry = await page.evaluate(() => {
    const mark = document.querySelector('.titlebar-mark').getBoundingClientRect()
    const theme = document.getElementById('theme-toggle').getBoundingClientRect()
    const close = document.getElementById('win-close').getBoundingClientRect()
    return {
      markLeft: mark.left,
      markRight: mark.right,
      themeLeft: theme.left,
      themeCenterY: theme.top + theme.height / 2,
      closeRight: close.right,
      closeCenterY: close.top + close.height / 2
    }
  })
  assert.ok(geometry.markLeft >= 8 && geometry.markLeft <= 20, `Linux 产品图标应贴近左端并留白，实际 left=${geometry.markLeft}`)
  assert.ok(geometry.markRight <= geometry.themeLeft + 1,
    `Linux 产品图标应在主题键左侧，实际 right=${geometry.markRight}、主题键 left=${geometry.themeLeft}`)
  await assertMarkThemeGap(page)
  assert.ok(geometry.closeRight >= 1280 - 2, `关闭键应贴最右缘，实际 right=${geometry.closeRight}`)
  assert.ok(Math.abs(geometry.themeCenterY - geometry.closeCenterY) <= 1, '两侧按钮应在同一水平线')
})

test('macOS 红绿灯在自绘标题栏内垂直居中：trafficLightPosition.y 与标题栏高度联动', () => {
  const config = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'))
  const css = readFileSync(new URL('../ui/settings.css', import.meta.url), 'utf8')
  const main = config.app.windows.find((window) => window.label === 'main')
  assert.equal(main.titleBarStyle, 'Overlay')
  assert.equal(main.hiddenTitle, true)

  const height = Number(/html\.desktop-shell \{ --titlebar-height: (\d+)px/.exec(css)?.[1])
  assert.ok(height > 0, '应能从 settings.css 读到桌面壳的标题栏高度')

  // trafficLightPosition.y 不是红绿灯中心：tao 的 inset_traffic_lights 把系统标题栏容器高度设为
  // “按钮高 + y” 并把容器顶边钉在窗口顶部，而 AppKit 让按钮底边固定在容器底部上方 9pt。
  // macOS 26 按钮高 14pt，因此红绿灯中心距窗口顶边 = y - 9 + 14 / 2 = y - 2。
  const buttonHeight = 14
  const bottomInset = 9
  const center = main.trafficLightPosition.y - bottomInset + buttonHeight / 2
  assert.equal(center, height / 2, `红绿灯中心应落在标题栏中线 ${height / 2}pt，实际 ${center}pt`)
})

test('标题栏主题按钮在浅色/深色间翻转，图标、aria 与表单同步且不触发拖拽', async (t) => {
  const page = await openPage(t)
  const toggle = page.locator('#theme-toggle')
  assert.equal(await toggle.isVisible(), true)

  // Win 平台下产品图标与主题键镜像到窗口三键的对侧：图标贴左端留白、主题键隔开间隙紧随其后，
  // 与右侧最小化/关闭键同处一条中线，且两者分居窗口左右半区；旧的中间竖分隔线已随镜像布局移除。
  const layout = await page.evaluate(() => {
    const rect = (id) => document.getElementById(id).getBoundingClientRect()
    const theme = rect('theme-toggle')
    const mark = document.querySelector('.titlebar-mark').getBoundingClientRect()
    const minimize = rect('win-minimize')
    const close = rect('win-close')
    return {
      markLeft: mark.left,
      markRight: mark.right,
      themeLeft: theme.left,
      themeCenterX: theme.left + theme.width / 2,
      themeCenterY: theme.top + theme.height / 2,
      minimizeCenterX: minimize.left + minimize.width / 2,
      closeRight: close.right,
      controlsCenterY: close.top + close.height / 2,
      separatorCount: document.querySelectorAll('.titlebar-separator').length,
      themeOrder: getComputedStyle(document.getElementById('theme-toggle')).order
    }
  })
  assert.equal(layout.separatorCount, 0, '镜像布局不再渲染主题键与窗口键之间的分隔线')
  assert.equal(layout.themeOrder, '0', 'Win/Linux 下主题键保持默认顺序，紧随产品图标')
  assert.ok(layout.markLeft >= 8 && layout.markLeft <= 20, `产品图标应贴近左端并留白，实际 left=${layout.markLeft}`)
  assert.ok(layout.markRight <= layout.themeLeft + 1,
    `产品图标应在主题键左侧，实际 right=${layout.markRight}、主题键 left=${layout.themeLeft}`)
  await assertMarkThemeGap(page)
  assert.ok(Math.abs(layout.themeCenterY - layout.controlsCenterY) <= 1,
    `主题键应与窗口按钮在同一水平线，偏差 ${Math.abs(layout.themeCenterY - layout.controlsCenterY)}px`)
  assert.ok(layout.themeCenterX < 640 && layout.minimizeCenterX > 640,
    '主题键应在左半区、最小化键应在右半区，形成镜像对望')
  assert.ok(layout.closeRight >= 1280 - 2, `关闭键仍应贴最右缘，实际 right=${layout.closeRight}`)

  // 初始浅色：显示月亮、隐藏太阳，aria-pressed 反映“当前非深色”。
  const initial = await page.evaluate(() => ({
    mode: document.documentElement.dataset.mode,
    moon: getComputedStyle(document.querySelector('#theme-toggle .ic-moon')).display,
    sun: getComputedStyle(document.querySelector('#theme-toggle .ic-sun')).display,
    pressed: document.getElementById('theme-toggle').getAttribute('aria-pressed')
  }))
  assert.equal(initial.mode, 'light')
  assert.notEqual(initial.moon, 'none')
  assert.equal(initial.sun, 'none')
  assert.equal(initial.pressed, 'false')

  // 单击翻转到深色：图标互换、无障碍状态与设置表单的深色单选框同步。
  await toggle.click()
  await page.waitForSelector('html[data-mode=dark]')
  await page.waitForTimeout(30)
  const dark = await page.evaluate(() => ({
    moon: getComputedStyle(document.querySelector('#theme-toggle .ic-moon')).display,
    sun: getComputedStyle(document.querySelector('#theme-toggle .ic-sun')).display,
    pressed: document.getElementById('theme-toggle').getAttribute('aria-pressed'),
    label: document.getElementById('theme-toggle').getAttribute('aria-label'),
    radio: document.querySelector('[name=mode][value=dark]').checked
  }))
  assert.equal(dark.moon, 'none')
  assert.notEqual(dark.sun, 'none')
  assert.equal(dark.pressed, 'true')
  assert.equal(dark.label, '切换到浅色模式')
  assert.equal(dark.radio, true, '翻转结果应回填设置表单的深色模式单选框')

  // 再次单击回到浅色。
  await toggle.click()
  await page.waitForSelector('html[data-mode=light]')
  assert.equal(await page.locator('[name=mode][value=light]').isChecked(), true)

  // 按钮属于交互控件，按下/单击都不应被标题栏拖拽判定吞掉。
  assert.equal(await page.evaluate(() => window.__titlebarMock.calls.includes('drag')), false)
})

test('普通浏览器无窗口 API 时标题栏保持隐藏且不占用布局', async (t) => {
  const page = await openPage(t, { mockShell: false })
  assert.equal(await page.locator('#titlebar').getAttribute('hidden'), '')
  assert.equal(await page.locator('#titlebar').isVisible(), false)
  assert.equal(await page.evaluate(() => document.documentElement.classList.contains('desktop-shell')), false)
  assert.equal(await page.evaluate(() => getComputedStyle(document.body).paddingTop), '0px')
  assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector('aside')).top), '0px')
})
