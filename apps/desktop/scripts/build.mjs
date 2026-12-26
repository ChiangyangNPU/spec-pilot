/**
 * 桌面构建与缓存命令。仅允许固定模式和参数，使用项目锁定的 CLI。
 * 平台工具负责产物真实性检查，归档模块负责本机文件保留和清理。
 */
import {execFileSync} from 'node:child_process'
import {lstatSync, realpathSync, rmSync} from 'node:fs'
import {join, resolve} from 'node:path'
import {fileURLToPath} from 'node:url'
import {archiveInstaller, cleanCache, publishArchive, withArtifactLock} from './artifacts.mjs'

/** 从脚本位置定位项目，避免调用方工作目录改变清理范围。 */
const desktop = fileURLToPath(new URL('../', import.meta.url))
const root = resolve(desktop, '../..')
const [mode, ...flags] = process.argv.slice(2)

/**
 * 复核签名、标识和版本，将可解包的单个应用归档为最近一次验证结果。
 * @param {string} bundle 本次构建的 bundle 目录。
 * @param {string} version 工作区的应用版本。
 * @returns {string} 已验签的暂存应用路径。
 */
function verifyMac(bundle, version) {
  const mac = join(bundle, 'macos')
  const app = join(mac, 'SpecPilot.app')
  const plist = join(app, 'Contents', 'Info.plist')
  execFileSync('codesign', ['--verify', '--deep', '--strict', app])
  for (const [key, expected] of [['CFBundleIdentifier', 'app.specpilot.desktop'], ['CFBundleShortVersionString', version]]) {
    const actual = execFileSync('plutil', ['-extract', key, 'raw', '-o', '-', plist], {encoding: 'utf8'}).trim()
    if (actual !== expected) throw new Error('应用标识或版本不匹配。')
  }

  /**
   * 使用与升级包相同的布局，读取完整压缩目录以发现截断。
   * @param {string} dir 验证包的独立暂存目录。
   */
  function compress(dir) {
    const file = join(dir, 'SpecPilot.app.tar.gz')
    execFileSync('tar', ['-czf', file, '-C', mac, 'SpecPilot.app'], {env: {...process.env, COPYFILE_DISABLE: '1'}})
    execFileSync('tar', ['-tzf', file], {stdio: 'ignore'})
  }
  console.log('最新验证包', publishArchive(root, 'verified', version, compress))
  return app
}

/**
 * 编译并校验指定平台的产物。失败直接结束，避免将历史包误作本次结果。
 * 自定义 Cargo 目录仅供产物读取，自动清理仅限仓库默认的 build/target。
 */
function buildDesktop() {
  const windows = mode === 'win'
  if (flags.length || !['dir', 'mac', 'win'].includes(mode)) throw new Error('请选择 dir、mac 或 win。')
  if (process.platform !== (windows ? 'win32' : 'darwin')) throw new Error('请在对应的原生平台打包。')
  const metadata = JSON.parse(execFileSync('cargo', ['metadata', '--locked', '--no-deps', '--format-version', '1'], {cwd: desktop}))
  const version = metadata.packages.find(pkg => pkg.name === 'specpilot-desktop').version
  const target = metadata.target_directory
  const local = resolve(target) === join(root, 'build', 'target')
  if (local && lstatSync(target, {throwIfNoEntry: false})?.isSymbolicLink()) throw new Error('拒绝使用链接的 target。')
  const bundle = join(target, 'release', 'bundle')
  const config = windows ? [] : ['--config', 'src-tauri/tauri.local-mac.json']
  const formats = {dir: 'app', mac: 'app,dmg', win: 'nsis'}
  execFileSync(process.execPath, [
    join(desktop, 'node_modules', '@tauri-apps', 'cli', 'tauri.js'),
    'build', '--ci', ...config, '--bundles', formats[mode], '--', '--locked'
  ], {
    cwd: desktop, stdio: 'inherit',
    // 同一提交重新打包时也重新采集时间。具体构建信息仍由 Rust 读取和校验。
    env: {...process.env, SPECPILOT_PACKAGE_RUN: String(Date.now())}
  })

  if (windows) {
    const file = join(bundle, 'nsis', 'SpecPilot_' + version + '_x64-setup.exe')
    console.log('首装包', archiveInstaller(root, version, file))
  } else {
    if (mode === 'mac') {
      const arch = process.arch === 'arm64' ? 'aarch64' : 'x64'
      const file = join(bundle, 'dmg', 'SpecPilot_' + version + '_' + arch + '.dmg')
      execFileSync('hdiutil', ['verify', file], {stdio: 'inherit'})
      console.log('首装包', archiveInstaller(root, version, file))
    }
    const app = verifyMac(bundle, version)
    // 日常验证不留下可被系统注册的应用副本。完整打包暂留原件供制作更新。
    if (local && mode === 'dir') {
      if (realpathSync(app) !== app) throw new Error('暂存应用路径包含链接，保留原件。')
      rmSync(app, {recursive: true})
    }
  }
  if (local) report(cleanCache(root, {scheduled: true, verified: !windows}))
}

/**
 * 显示本次命中的每个目录，预览与实际删除使用同一份计划。
 * @param {string[]} paths 本次选择的缓存目录。
 */
function report(paths) {
  const label = flags.includes('--dry-run') ? '计划清理' : '已清理'
  console.log(label, paths.length, '个缓存目录')
  for (const path of paths) console.log(path)
}

/** 手动清理仅允许固定选项，拒绝将拼错的预览开关当作真实删除。 */
function cleanDesktop() {
  if (flags.some(flag => !['--dry-run', '--all'].includes(flag))) throw new Error('清理仅支持 --dry-run 和 --all。')
  report(cleanCache(root, {all: flags.includes('--all'), dryRun: flags.includes('--dry-run')}))
}

withArtifactLock(root, mode === 'clean' ? cleanDesktop : buildDesktop)
