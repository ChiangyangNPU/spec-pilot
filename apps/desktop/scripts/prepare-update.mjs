/**
 * 本机准备更新包。只处理维护者明确指定的平台，签名和校验均在本地完成。
 * 不自动发布、推送或改动 releases/。每次使用全新目录，避免上次签名混入本次发布。
 */
import {execFileSync} from 'node:child_process'
import {copyFileSync, readFileSync, statSync, writeFileSync} from 'node:fs'
import {homedir} from 'node:os'
import {join, resolve} from 'node:path'
import {fileURLToPath} from 'node:url'
import {publishArchive, withArtifactLock} from './artifacts.mjs'

const desktop = fileURLToPath(new URL('../', import.meta.url))
const selection = process.argv[2]
if (!['mac', 'win', 'both'].includes(selection)) throw new Error('请指定 mac、win 或 both。')
const metadata = JSON.parse(execFileSync('cargo', ['metadata', '--locked', '--no-deps', '--format-version', '1'], {cwd: desktop}))
const version = metadata.packages.find(pkg => pkg.name === 'specpilot-desktop').version
if (!/^\d+\.\d+\.\d+$/.test(version) || version === '0.0.0') throw new Error('请使用高于 0.0.0 的稳定版本。')
const target = metadata.target_directory
const bundle = join(target, 'release', 'bundle')
const key = join(homedir(), '.tauri', 'specpilot-updater.key')
if (!statSync(key).isFile()) throw new Error('请从安全备份恢复 SpecPilot 更新私钥。')
const root = resolve(desktop, '../..')
const assets = {}
const notes = process.argv[3] ? readFileSync(resolve(process.argv[3]), 'utf8').trim() : ''
if (notes.length > 4000) throw new Error('请将更新说明控制在 4000 字符以内。')

/**
 * 调用项目锁定的 Tauri CLI，使用应用专用的私钥路径，避免将密钥内容写入参数。
 * @param {string} dir 本次更新包的独立暂存目录。
 * @param {string} platform Tauri 清单的平台名。
 * @param {string} name 已准备好的同目录文件名。
 */
function sign(dir, platform, name) {
  const file = join(dir, name)
  if (!statSync(file).size) throw new Error('拒绝签署空文件。')
  execFileSync(process.execPath, [
    join(desktop, 'node_modules', '@tauri-apps', 'cli', 'tauri.js'),
    'signer', 'sign', '--private-key-path', key, '--app-version', version, file
  ], {cwd: desktop, env: {...process.env, TAURI_SIGNING_PRIVATE_KEY: undefined,
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? ''}})
  const signature = readFileSync(file + '.sig', 'utf8').trim()
  if (!signature) throw new Error('缺少更新包签名。')
  assets[platform] = {name, signature}
}

/**
 * 验证打包后的原生应用，再按更新器要求保留单个顶层 .app 目录和执行权限。
 * @param {string} dir 本次更新包的独立暂存目录。
 */
function prepareMac(dir) {
  if (process.platform !== 'darwin') throw new Error('请在 macOS 上准备应用归档。')
  const mac = join(bundle, 'macos')
  const app = join(mac, 'SpecPilot.app')
  const plist = join(app, 'Contents', 'Info.plist')
  const actual = execFileSync('plutil', ['-extract', 'CFBundleShortVersionString', 'raw', '-o', '-', plist], {encoding: 'utf8'}).trim()
  if (actual !== version) throw new Error('应用包版本与 Cargo 不一致，请重新打包。')
  execFileSync('codesign', ['--verify', '--deep', '--strict', app])
  execFileSync('lipo', ['-verify_arch', 'arm64', join(app, 'Contents', 'MacOS', 'specpilot-desktop')])
  const name = 'SpecPilot.app.tar.gz'
  execFileSync('tar', ['-czf', join(dir, name), '-C', mac, 'SpecPilot.app'], {env: {...process.env, COPYFILE_DISABLE: '1'}})
  sign(dir, 'darwin-aarch64', name)
}

/**
 * 复制并签署 Windows 包。维护者须先核对 CI 来源与 SHA-256。
 * @param {string} dir 本次更新包的独立暂存目录。
 */
function prepareWindows(dir) {
  const name = 'SpecPilot_' + version + '_x64-setup.exe'
  const source = join(bundle, 'nsis', name)
  if (readFileSync(source).subarray(0, 2).toString() !== 'MZ') throw new Error('Windows 安装包格式有误。')
  copyFileSync(source, join(dir, name))
  sign(dir, 'windows-x86_64', name)
}

/**
 * 为每个源生成独立地址的清单，并通过真实 Tauri 插件离线校验每个包及其签名。
 * @param {string} dir 本次更新包的独立暂存目录。
 * @param {string} name 待写入的清单名称。
 * @param {string} root 当前仓库的固定 Release 附件前缀。
 */
function manifest(dir, name, root) {
  const platforms = {}
  for (const [platform, asset] of Object.entries(assets)) {
    platforms[platform] = {url: root + '/v' + version + '/' + asset.name, signature: asset.signature}
  }
  const file = join(dir, name)
  writeFileSync(file, JSON.stringify({version, notes, pub_date: published, platforms}, null, 2) + '\n')
  execFileSync('cargo', ['run', '--locked', '--quiet', '-p', 'specpilot-desktop', '--example', 'verify_update', '--', file],
    {cwd: desktop, stdio: 'inherit'})
}

const published = new Date().toISOString()

/**
 * 两个源共用本次签名。任一次校验失败都会中止整个更新目录的归档。
 * @param {string} dir 持锁期间使用的临时目录。
 */
function prepare(dir) {
  if (selection !== 'win') prepareMac(dir)
  if (selection !== 'mac') prepareWindows(dir)
  manifest(dir, 'latest.json', 'https://github.com/ChiangyangNPU/spec-pilot/releases/download')
  manifest(dir, 'latest-gitee.json', 'https://gitee.com/chiangyangNPU/spec-pilot/releases/download')
}

/** 防止准备更新时并发重新打包或清除构建原件。完成后仅输出本机位置。 */
function archiveUpdate() {
  const dir = publishArchive(root, 'updates', version, prepare)
  console.log('本地更新包已通过校验，尚未发布。产物目录 ' + dir)
}

withArtifactLock(root, archiveUpdate)
