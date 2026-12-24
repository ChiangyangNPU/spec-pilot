/**
 * 管理本仓库的构建产物。所有入口同步持锁，不传入任意清理路径。
 * 归档先写同卷临时目录，生成器完成校验后才能替换上次验证包。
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
 * 在仓库级独占锁内同步执行构建、更新或清理，失败时也释放自己取得的锁。
 * @param {string} root 仓库根目录。
 * @param {() => void} action 持锁操作，禁止在回调返回后继续异步写入。
 */
export function withArtifactLock(root, action) {
  const store = join(root, 'artifacts')
  directory(store, true)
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
 * 隔离未完成的文件，验证包原子替换固定文件，其余按版本独立保留。
 * @param {string} root 已持锁的仓库根目录。
 * @param {'verified'|'installers'|'updates'} kind 归档类别。
 * @param {string} version 工作区三段式版本。
 * @param {(dir: string) => void} generate 同步生成并验证产物，失败必须抛错。
 * @returns {string} 成功发布的本机路径，绝不包含临时目录名。
 */
export function publishArchive(root, kind, version, generate) {
  if (!['verified', 'installers', 'updates'].includes(kind) || !/^\d+\.\d+\.\d+$/.test(version)) {
    throw new Error('归档类别或版本错误。')
  }
  const parent = join(root, 'artifacts', kind)
  directory(parent, true)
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
 * 将验过镜像的 DMG 或带 MZ 文件头的 x64 NSIS 复制到独立版本目录。
 * @param {string} root 持锁仓库。
 * @param {string} version Cargo 应用版本。
 * @param {string} file 本次构建指定的安装包，拒绝按通配符挑选旧文件。
 * @returns {string} 保持原文件名的归档路径。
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
  return join(publishArchive(root, 'installers', version, copyInstaller), name)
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
  const target = join(root, 'target')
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
