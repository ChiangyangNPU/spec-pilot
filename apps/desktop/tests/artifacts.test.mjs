/**
 * 仅在临时仓库验证归档与清理，并静态核对安装向导语言。测试不连接发布服务、不读取密钥或开发机缓存。
 */
import assert from 'node:assert/strict'
import {existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import test from 'node:test'
import {archiveInstaller, cleanCache, publishArchive, withArtifactLock} from '../scripts/artifacts.mjs'

/** 固定版本用于校验首装包命名和隔离同版本多次构建。 */
const version = '0.0.1'
/** 与构建脚本的验证归档文件名保持一致。 */
const app = 'SpecPilot.app.tar.gz'

/**
 * 创建最小 Cargo 缓存骨架，返回该配置下的增量目录。
 * @param {string} root 缓存根或历史验证目录。
 * @param {string} profile 编译配置。
 * @returns {string} 写有模拟缓存的目录。
 */
function cache(root, profile = 'release') {
  const path = join(root, profile, 'incremental')
  mkdirSync(path, {recursive: true})
  writeFileSync(join(root, 'CACHEDIR.TAG'), '# This file is a cache directory tag created by cargo.')
  writeFileSync(join(root, profile, '.cargo-lock'), '')
  writeFileSync(join(path, 'cache.bin'), 'cache')
  return path
}

/**
 * 为单个测试分配仓库，退出时只移除该测试创建的目录。
 * @param {import('node:test').TestContext} t 当前用例。
 * @returns {string} 临时根目录。
 */
function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'specpilot-artifacts-'))
  /** 即使用例抛错也回收临时仓库，链接目标仅位于临时仓库内。 */
  function dispose() {
    rmSync(root, {recursive: true})
  }
  t.after(dispose)
  // 归档与 Cargo 缓存并列放在仓库根 build/ 下，与真实仓库布局一致。
  mkdirSync(join(root, 'build', 'artifacts'), {recursive: true})
  cache(join(root, 'build', 'target'))
  return root
}

/** 验证失败或空文件不能覆盖已验包，随后成功只保留一份。 */
function latest(t) {
  const root = fixture(t)
  const verified = join(root, 'build', 'artifacts', 'verified')
  const path = publishArchive(root, 'verified', version, dir => writeFileSync(join(dir, app), 'first'))
  /** 模拟压缩写入后验包失败，避免把半成品暴露为最新版本。 */
  function interrupted(dir) {
    writeFileSync(join(dir, app), 'partial')
    throw new Error('验包失败')
  }
  assert.throws(() => publishArchive(root, 'verified', version, interrupted), /验包失败/)
  assert.throws(() => publishArchive(root, 'verified', version, dir => writeFileSync(join(dir, app), '')), /为空/)
  assert.equal(readFileSync(path, 'utf8'), 'first')
  assert.equal(publishArchive(root, 'verified', version, dir => writeFileSync(join(dir, app), 'second')), path)
  assert.equal(readFileSync(path, 'utf8'), 'second')
  assert.deepEqual(readdirSync(verified), [app])
}

/** 相同版本重复打包只保留一份固定安装包，并清理历史随机目录；更新包继续独立留存。 */
function installers(t) {
  const root = fixture(t)
  const installers = join(root, 'build', 'artifacts', 'installers')
  const fixed = join(installers, 'SpecPilot_0.0.1_x64-setup.exe')
  const file = join(root, 'SpecPilot_0.0.1_x64-setup.exe')
  writeFileSync(file, 'invalid')
  assert.throws(() => archiveInstaller(root, version, file), /格式/)
  assert.throws(() => archiveInstaller(root, '0.0.2', file), /名称/)
  writeFileSync(file, 'MZ1')
  const first = archiveInstaller(root, version, file)
  assert.equal(first, fixed)
  assert.equal(readFileSync(first, 'utf8'), 'MZ1')

  // 构造旧版随机归档目录、旧版本固定安装包和维护者手动放入的说明文件。
  const legacy = join(installers, 'v0.0.1-aB3xK9')
  mkdirSync(legacy, {recursive: true})
  writeFileSync(join(legacy, 'SpecPilot_0.0.1_x64-setup.exe'), 'MZ-old')
  const oldVersion = join(installers, 'SpecPilot_0.0.0_x64-setup.exe')
  writeFileSync(oldVersion, 'MZ0')
  const notes = join(installers, 'notes.txt')
  writeFileSync(notes, 'keep')

  writeFileSync(file, 'MZ2')
  const second = archiveInstaller(root, version, file)
  assert.equal(second, first)
  assert.equal(readFileSync(second, 'utf8'), 'MZ2')
  // 固定目录内只剩本次安装包和无法识别而被保护的手动文件。
  assert.deepEqual(readdirSync(installers).sort(), ['SpecPilot_0.0.1_x64-setup.exe', 'notes.txt'])
  assert.ok(!existsSync(legacy) && !existsSync(oldVersion))
  assert.equal(readFileSync(notes, 'utf8'), 'keep')

  // 新包包头校验失败时不得触碰已发布的固定归档。
  writeFileSync(file, 'bad')
  assert.throws(() => archiveInstaller(root, version, file), /格式/)
  assert.equal(readFileSync(first, 'utf8'), 'MZ2')

  const update = publishArchive(root, 'updates', version, dir => writeFileSync(join(dir, 'latest.json'), '{}'))
  assert.throws(() => publishArchive(root, 'updates', version, () => assert.fail('签名失败')), /签名失败/)
  assert.equal(readdirSync(join(root, 'build', 'artifacts', 'updates')).length, 1)
  cleanCache(root, {all: true})
  assert.ok(existsSync(first) && existsSync(notes) && existsSync(join(update, 'latest.json')))
}

/** 失败后释放独占锁，重入失败不能解开外层锁。 */
function locking(t) {
  const root = fixture(t)
  const lock = join(root, 'build', 'artifacts', '.build-lock')
  /** 外层操作遇到第二个任务时仍持锁，随后模拟构建报错。 */
  function interrupted() {
    assert.throws(() => withArtifactLock(root, () => assert.fail()), /已有构建/)
    assert.ok(existsSync(lock))
    throw new Error('打包中断')
  }
  assert.throws(() => withArtifactLock(root, interrupted), /打包中断/)
  assert.ok(!existsSync(lock))
  withArtifactLock(root, () => assert.ok(existsSync(lock)))
}

/** 首次执行和满七天分别清理，未到期仍在成功验证后退役旧提交目录。 */
function schedule(t) {
  const root = fixture(t)
  const target = join(root, 'build', 'target')
  const now = Date.UTC(2026, 11, 1)
  const week = 604800000
  const old = join(target, 'verified-8d2cc14')
  cache(old)
  cleanCache(root, {scheduled: true, now})
  assert.ok(existsSync(old))
  const inc = cache(target, 'debug')
  const cross = cache(join(target, 'x86_64-pc-windows-msvc'), 'debug')
  assert.deepEqual(cleanCache(root, {scheduled: true, verified: true, now: now + week - 1}), [old])
  assert.ok(!existsSync(old) && existsSync(inc) && existsSync(cross))
  cleanCache(root, {scheduled: true, now: now + week})
  assert.ok(!existsSync(inc) && !existsSync(cross))
  assert.ok(existsSync(join(target, 'debug', '.cargo-lock')))
}

/** 预览不更新时钟，手动增量清理与深度清理都保护归档、旧更新包和未知目录。 */
function preview(t) {
  const root = fixture(t)
  const target = join(root, 'build', 'target')
  const inc = cache(target, 'debug')
  const release = join(target, 'release')
  const unknown = join(target, 'verified-abcdef0')
  const mixed = join(target, 'verified-abcdef1')
  const updates = join(target, 'updates')
  mkdirSync(unknown)
  cache(mixed)
  writeFileSync(join(mixed, 'notes.txt'), '保留记录')
  mkdirSync(updates)
  const plan = cleanCache(root, {dryRun: true})
  assert.ok(plan.includes(inc) && existsSync(inc))
  assert.ok(!existsSync(join(target, '.specpilot-sweep')))
  assert.deepEqual(cleanCache(root), plan)
  assert.ok(!existsSync(inc) && existsSync(release))
  const full = cleanCache(root, {all: true, dryRun: true})
  assert.deepEqual(cleanCache(root, {all: true}), full)
  assert.ok(!existsSync(release) && existsSync(unknown) && existsSync(updates))
  assert.ok(existsSync(join(mixed, 'release')) && existsSync(join(mixed, 'notes.txt')))
  assert.deepEqual(cleanCache(root, {all: true}), [])
}

/** 任何清理候选的祖先为链接时整份计划中止，不能删除该链接指向的缓存。 */
function links(t) {
  const root = fixture(t)
  const target = join(root, 'build', 'target')
  const outside = join(root, 'outside')
  const saved = cache(outside)
  const inc = cache(target, 'debug')
  const type = process.platform === 'win32' ? 'junction' : 'dir'
  symlinkSync(outside, join(target, 'x86_64-pc-windows-msvc'), type)
  assert.throws(() => cleanCache(root), /链接/)
  assert.ok(existsSync(saved) && existsSync(inc))
  symlinkSync(outside, join(root, 'build', 'artifacts', 'verified'), type)
  assert.throws(() => publishArchive(root, 'verified', version, () => assert.fail()), /链接/)
  // 安装包目录被替换为链接时，替换和历史清理都不得穿过链接删除目标内容。
  symlinkSync(outside, join(root, 'build', 'artifacts', 'installers'), type)
  const installerSource = join(root, 'SpecPilot_0.0.1_x64-setup.exe')
  writeFileSync(installerSource, 'MZ')
  assert.throws(() => archiveInstaller(root, version, installerSource), /链接/)
  assert.throws(() => publishArchive(root, '../outside', version, () => assert.fail()), /类别/)
  // build/ 本身被替换为链接时同样中止，不在链接目标内创建归档目录。
  const linked = mkdtempSync(join(tmpdir(), 'specpilot-artifacts-'))
  t.after(() => rmSync(linked, {recursive: true}))
  symlinkSync(outside, join(linked, 'build'), type)
  assert.throws(() => withArtifactLock(linked, () => assert.fail()), /链接/)
  assert.ok(!existsSync(join(outside, 'artifacts')))
}

/** 缺少 Cargo 标记时不把同名用户文件夹当作可回收缓存。 */
function unmarked(t) {
  const root = fixture(t)
  const target = join(root, 'build', 'target')
  writeFileSync(join(target, 'CACHEDIR.TAG'), 'user data')
  assert.throws(() => cleanCache(root, {all: true}), /标记/)
  assert.ok(existsSync(join(target, 'release')))
}

/** 全新克隆尚无 build/ 时，持锁入口按需建立归档目录，不创建 Cargo 缓存，也没有可清理的缓存。 */
function fresh(t) {
  const root = mkdtempSync(join(tmpdir(), 'specpilot-artifacts-'))
  t.after(() => rmSync(root, {recursive: true}))
  assert.ok(!existsSync(join(root, 'build')))
  const lock = join(root, 'build', 'artifacts', '.build-lock')
  withArtifactLock(root, () => assert.ok(existsSync(lock)))
  assert.ok(!existsSync(lock))
  assert.ok(!existsSync(join(root, 'build', 'target')))
  assert.deepEqual(cleanCache(root), [])
}

/** Tauri 2 默认只编入英文；打包配置须显式带简体中文，并由系统语言自动选择而不弹语言框。 */
function installerLanguages() {
  const config = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'))
  const nsis = config.bundle.windows.nsis
  assert.deepEqual(nsis.languages, ['SimpChinese', 'English'])
  assert.equal(nsis.displayLanguageSelector, false)
}

test('最新验证包原子替换与失败保留', latest)
test('安装包固定替换与历史清理，更新包独立归档', installers)
test('独占执行与异常释放锁', locking)
test('定期清理与历史验证目录退役互相独立', schedule)
test('预览、手动清理和深度清理', preview)
test('不穿过链接且先完成全部检查', links)
test('缺少 Cargo 标记时保护同名目录', unmarked)
test('全新仓库按需创建归档目录且不建缓存目录', fresh)
test('安装向导编入简体中文与英文且不弹语言选择框', installerLanguages)
