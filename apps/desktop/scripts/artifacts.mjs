/**
 * 管理本仓库的构建产物。所有入口同步持锁，不传入任意清理路径。
 * 归档先写同卷临时目录，生成器完成校验后才替换固定文件；安装包只保留最近一次成功构建，
 * 更新包仍按版本独立留存。
 * 目录布局：归档根为仓库根 build/artifacts/，Cargo 缓存根为同级的 build/target/
 * （由根 .cargo/config.toml 的 build.target-dir 指定）。二者并列而不嵌套，
 * 使 cargo clean 只清缓存，不会连带删除已签名的归档。
 */
import {
  copyFileSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync,
  renameSync, rmdirSync, rmSync, utimesSync, writeFileSync
} from 'node:fs'
import {basename, join} from 'node:path'

/** 自动清理间隔，单位为毫秒。手动执行不受周期限制。 */
const week = 7 * 24 * 60 * 60 * 1000
/** 仓库日常使用的交叉编译目标。未知平台目录交给开发者管理。 */
const platforms = ['x86_64-pc-windows-msvc', 'aarch64-apple-darwin', 'x86_64-apple-darwin', 'x86_64-unknown-linux-gnu']

/**
 * 读取单个路径分量的真实类型，缺失时返回 undefined，不跟随链接。
 * @param {string} path 父路径已经核对的文件或目录。
 * @returns {import('node:fs').Stats | undefined} 文件状态。
 */
function inspect(path) {
  return lstatSync(path, {throwIfNoEntry: false})
}

/**
 * 只接受真实目录，归档时可按层创建。避免符号链接或 Windows 联接指向外部文件。
 * @param {string} path 父路径已经核对的目录。
 * @param {boolean} create 当目录不存在时是否创建。
 * @returns {boolean} 目录是否可用。
 * @throws {Error} 已存在非目录或链接时中止。
 */
function directory(path, create = false) {
  const entry = inspect(path)
  if (entry && !entry.isDirectory()) throw new Error('拒绝使用链接或非目录 ' + path)
  if (!entry && create) mkdirSync(path, {mode: 0o700})
  return Boolean(entry || create)
}

/**
 * 定位仓库根 build/ 下的归档目录，并逐级确认每一层都是真实目录。
 * 全新克隆时 build/ 尚未由 Cargo 创建，这里按需建立；任一级已是链接或非目录时中止。
 * @param {string} root 仓库根目录。
 * @param {...string} segments 接在 build/artifacts 之后的子目录，可为空。
 * @returns {string} 已核对且必要时已创建的目录路径。
 */
function archiveDirectory(root, ...segments) {
  let path = join(root, 'build')
  directory(path, true)
  for (const segment of ['artifacts', ...segments]) {
    path = join(path, segment)
    directory(path, true)
  }
  return path
}

/**
 * 在仓库级独占锁内同步执行构建、更新或清理，失败时也释放自己取得的锁。
 * @param {string} root 仓库根目录。
 * @param {() => void} action 持锁操作，禁止在回调返回后继续异步写入。
 */
export function withArtifactLock(root, action) {
  const store = archiveDirectory(root)
  const lock = join(store, '.build-lock')
  try {
    mkdirSync(lock)
  } catch (error) {
    if (error.code === 'EEXIST') throw new Error('已有构建或清理任务，请检查 ' + lock)
    throw error
  }
  try {
    action()
  } finally {
    rmdirSync(lock)
  }
}

/**
 * 安装包历史随机目录：名称形如 v0.0.1-aB3xK9，后缀字符集与 mkdtemp 对齐。
 * 仅识别脚本自身产生的归档，手动放入的同名前缀目录若不合规也不会被删除。
 */
const legacyInstallerDirectory = /^v\d+\.\d+\.\d+-[A-Za-z0-9_]{6}$/
/** 固定文件名的历史安装包，覆盖旧版本号和另一架构的残留。 */
const archivedInstallerFile = /^SpecPilot_\d+\.\d+\.\d+_(?:x64-setup\.exe|aarch64\.dmg|x64\.dmg)$/

/**
 * 用已校验的新安装包原地替换固定归档文件。
 * Windows 上旧包可能被安装程序、资源管理器预览或杀软扫描占用，删除时按重试策略等待。
 * @param {string} source 同卷临时目录中的新安装包。
 * @param {string} destination 固定归档路径。
 * @throws {Error} 旧文件被占用或无权限时给出可操作的中文提示。
 */
function replaceInstallerFile(source, destination) {
  try {
    // 先删除原有文件再重命名，落实“删掉旧包后重新生成”的单一最新归档语义。
    rmSync(destination, {force: true, maxRetries: 10, retryDelay: 200})
    renameSync(source, destination)
  } catch (error) {
    throw new Error('替换旧安装包失败，请关闭正在运行或占用该文件的程序后重试：' + destination + '（' + error.code + '）')
  }
}

/**
 * 安装包只保留最近一次成功构建。新包就位后清理旧的随机版本目录和其他固定安装包；
 * 不识别的文件、目录和符号链接一律保留，避免误删维护者手动放入的内容。
 * @param {string} parent build/artifacts/installers 已核对的真实目录。
 * @param {string} current 本次刚发布成功的安装包文件名。
 */
function pruneInstallerHistory(parent, current) {
  for (const name of readdirSync(parent)) {
    if (name === current) continue
    const path = join(parent, name)
    const entry = inspect(path)
    try {
      if (entry?.isDirectory() && legacyInstallerDirectory.test(name)) {
        rmSync(path, {recursive: true, force: true, maxRetries: 10, retryDelay: 200})
      } else if (entry?.isFile() && archivedInstallerFile.test(name)) {
        rmSync(path, {force: true, maxRetries: 10, retryDelay: 200})
      }
    } catch (error) {
      throw new Error('清理旧安装包失败，请关闭正在运行的安装程序后重试：' + path + '（' + error.code + '）')
    }
  }
}

/**
 * 隔离未完成的文件。验证包与安装包通过校验后按固定文件名原地替换；
 * 更新包仍按版本建立不可覆盖的独立目录，避免已签名候选互相污染。
 * @param {string} root 已持锁的仓库根目录。
 * @param {'verified'|'installers'|'updates'} kind 归档类别。
 * @param {string} version 工作区三段式版本。
 * @param {(dir: string) => void} generate 同步生成并验证产物，失败必须抛错。
 * @returns {string} 成功发布的本机文件或更新目录路径，绝不包含临时目录名。
 */
export function publishArchive(root, kind, version, generate) {
  if (!['verified', 'installers', 'updates'].includes(kind) || !/^\d+\.\d+\.\d+$/.test(version)) {
    throw new Error('归档类别或版本错误。')
  }
  const parent = archiveDirectory(root, kind)
  const temp = mkdtempSync(join(parent, '.partial-'))
  try {
    generate(temp)
    if (kind === 'verified') {
      const file = 'SpecPilot.app.tar.gz'
      const source = join(temp, file)
      const info = inspect(source)
      if (!info?.isFile() || !info.size) throw new Error('验证包缺失或为空。')
      renameSync(source, join(parent, file))
      return join(parent, file)
    }
    if (kind === 'installers') {
      // 每次完整打包只产出一个平台安装包，归档名直接使用 Tauri 原始固定文件名。
      const names = readdirSync(temp)
      if (names.length !== 1) throw new Error('安装包暂存目录必须只包含一个安装包。')
      const name = names[0]
      const source = join(temp, name)
      const info = inspect(source)
      if (!info?.isFile() || !info.size) throw new Error('安装包缺失或为空。')
      const destination = join(parent, name)
      // 新包校验通过后才替换旧文件；替换成功再清理历史随机目录与跨版本残留。
      replaceInstallerFile(source, destination)
      pruneInstallerHistory(parent, name)
      return destination
    }
    const destination = join(parent, 'v' + version + '-' + basename(temp).slice('.partial-'.length))
    if (inspect(destination)) throw new Error('拒绝覆盖已有归档。')
    renameSync(temp, destination)
    return destination
  } finally {
    // 成功移动的目录已不存在，失败或只移动单文件时清除本次的暂存。
    if (inspect(temp)) rmSync(temp, {recursive: true})
  }
}

/**
 * 将验过镜像的 DMG 或带 MZ 文件头的 x64 NSIS 复制到固定归档位置。
 * 同版本重复构建原地替换，成功发布后归档目录只保留最近一次安装包。
 * @param {string} root 持锁仓库。
 * @param {string} version Cargo 应用版本。
 * @param {string} file 本次构建指定的安装包，拒绝按通配符挑选旧文件。
 * @returns {string} 保持原始文件名的固定归档路径。
 */
export function archiveInstaller(root, version, file) {
  const name = basename(file)
  const info = inspect(file)
  const mac = ['aarch64', 'x64'].some(arch => name === 'SpecPilot_' + version + '_' + arch + '.dmg')
  const win = name === 'SpecPilot_' + version + '_x64-setup.exe'
  if ((!mac && !win) || !info?.isFile() || !info.size) throw new Error('安装包名称、版本或文件类型有误。')
  if (win && readFileSync(file).subarray(0, 2).toString() !== 'MZ') throw new Error('Windows 安装包格式有误。')
  /**
   * 仅复制本次通过检查的文件，失败时上层丢弃暂存目录。
   * @param {string} dir 本次安装包的暂存目录。
   */
  function copyInstaller(dir) {
    copyFileSync(file, join(dir, name))
  }
  return publishArchive(root, 'installers', version, copyInstaller)
}

/**
 * 识别由 Cargo 创建的缓存根，旧版按提交隔离的目录也要单独核对。
 * @param {string} path 已确认的真实目录。
 * @returns {boolean} 是否含 Cargo 目录标记。
 */
function cargoCache(path) {
  const tag = join(path, 'CACHEDIR.TAG')
  return inspect(tag)?.isFile() && readFileSync(tag, 'utf8').includes('cache directory tag created by cargo')
}

/**
 * 只退役旧脚本产生的专用验证目录。若另外放入过附件或更新目录则留给维护者核对。
 * @param {string} path 已匹配验证目录名称的绝对路径。
 * @returns {boolean} 标记、层级及根目录内容均符合历史结构时返回真。
 */
function retiredVerification(path) {
  const release = join(path, 'release')
  const expected = ['.rustc_info.json', 'CACHEDIR.TAG', 'release', '.DS_Store']
  return directory(path) && cargoCache(path) && directory(release)
    && inspect(join(release, '.cargo-lock'))?.isFile()
    && readdirSync(path).every(name => expected.includes(name))
}

/**
 * 只清理仓库内可识别的缓存。收集计划后再删除，路径异常时避免执行半份计划。
 * @param {string} root 仓库根目录，不接受来自命令行的路径。
 * @param {object} options 缺省为手动增量清理。
 * @param {boolean} [options.scheduled] 打包成功后执行，增量目录按周处理。
 * @param {boolean} [options.verified] 本轮已成功替换验证包，可淘汰旧提交目录。
 * @param {boolean} [options.all] 同时移除已识别的编译目录和文档。
 * @param {boolean} [options.dryRun] 仅列出路径，不删除或更新标记。
 * @param {number} [options.now] 当前时间戳，单位毫秒，供测试控制时间。
 * @returns {string[]} 实际处理或预览的绝对路径。
 */
export function cleanCache(root, {scheduled = false, verified = false, all = false, dryRun = false, now = Date.now()} = {}) {
  const target = join(root, 'build', 'target')
  if (!directory(target)) return []
  if (!cargoCache(target)) throw new Error('缺少 Cargo 缓存标记，停止清理。')
  const stamp = join(target, '.specpilot-sweep')
  const last = inspect(stamp)
  if (last && (!last.isFile() || last.nlink !== 1)) throw new Error('清理标记异常。')
  const due = !scheduled || !last || now - last.mtimeMs >= week
  const paths = []
  if (due) {
    for (const platform of ['', ...platforms]) {
      const base = join(target, platform)
      if (platform && !directory(base)) continue
      for (const profile of ['debug', 'release']) {
        const folder = join(base, profile)
        if (!directory(folder) || !inspect(join(folder, '.cargo-lock'))?.isFile()) continue
        const candidate = all ? folder : join(folder, 'incremental')
        if (directory(candidate)) paths.push(candidate)
      }
      const doc = join(base, 'doc')
      if (all && inspect(join(base, '.rustdoc_fingerprint.json'))?.isFile() && directory(doc)) paths.push(doc)
    }
  }
  // 旧验证目录独立于清理周期。默认清理不能误删尚未归档的唯一应用。
  if (verified || all) {
    for (const name of readdirSync(target)) {
      if (!/^verified-[0-9a-f]{7,40}$/.test(name)) continue
      const path = join(target, name)
      if (retiredVerification(path)) paths.push(path)
    }
  }
  if (dryRun) return paths
  for (const path of paths) rmSync(path, {recursive: true})
  if (due) {
    if (!last) writeFileSync(stamp, '', {flag: 'wx'})
    utimesSync(stamp, new Date(now), new Date(now))
  }
  return paths
}
