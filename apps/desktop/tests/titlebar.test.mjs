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

  // 标题栏不再显示应用图标与页面名；页面名只同步到 document.title 供任务栏/窗口菜单使用。
  assert.equal(await page.locator('.titlebar-leading').count(), 0, '不应存在左侧图标+标题容器')
  assert.equal(await page.locator('#titlebar-title').count(), 0, '标题栏不应渲染页面标题文本')
  assert.equal(await page.locator('.titlebar-mark').count(), 0, '标题栏不应渲染应用图标')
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

  // macOS 没有窗口控制簇：分隔线隐藏，主题键仍可见并作为最右元素保留右侧留白。
  assert.equal(await page.locator('#theme-toggle').isVisible(), true)
  assert.equal(await page.locator('.titlebar-separator').isVisible(), false)
  const themeRight = await page.locator('#theme-toggle').evaluate((el) => el.getBoundingClientRect().right)
  assert.ok(themeRight <= 1280 - 6, `主题键不应贴死窗口右缘，实际 right=${themeRight}`)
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

  // Win 平台下主题键位于弹性拖拽区之后，竖分隔线夹在主题键与最小化键之间。
  const layout = await page.evaluate(() => {
    const rect = (id) => document.getElementById(id).getBoundingClientRect()
    const separator = document.querySelector('.titlebar-separator')
    const separatorRect = separator.getBoundingClientRect()
    return {
      themeRight: rect('theme-toggle').right,
      separatorLeft: separatorRect.left,
      separatorRight: separatorRect.right,
      minimizeLeft: rect('win-minimize').left,
      separatorDisplay: getComputedStyle(separator).display
    }
  })
  assert.notEqual(layout.separatorDisplay, 'none', 'Win/Linux 下应显示主题键与窗口键之间的分隔线')
  assert.ok(layout.themeRight <= layout.separatorLeft + 0.5, '主题键应位于分隔线左侧')
  assert.ok(layout.separatorRight <= layout.minimizeLeft + 0.5, '分隔线应位于最小化键左侧')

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
