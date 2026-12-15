import assert from 'node:assert/strict'
import * as nodeCrypto from 'node:crypto'
import { existsSync, mkdtempSync, promises as real, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { after, test } from 'node:test'
import * as channelCrypto from '../main/channel/crypto.ts'
import type { ServerRecord } from '../main/device/servers.ts'
import { deferred, loadMainModule } from './test-support/main-module.ts'

// NB-003 "Enrollment" durability (independent report N2): the actual `sealed-file.ts` and `device/servers.ts` on real
// files in a temporary folder this test owns. Only the keychain is a stand-in; file calls pass through a thin layer that
// records every change the app attempts and can fail one. Unit proof only: no Electron, no real kill, no real keychain.
const LIST = 'device-servers.bin'
const MARKER = 'device-revoked.json'
const keychain = { available: true, unseals: true }
const fault: { read?: string; cut?: 'write' | 'rename' | 'kill' } = {}
let killed = deferred()
/** Every change the app attempted, as `verb file`; a temp file's name ends in `.tmp`. */
const ops: string[] = []
const note = (verb: string, file: string) => { ops.push(`${verb} ${path.basename(file)}`) }
const eio = () => Promise.reject(Object.assign(new Error('EIO: i/o error'), { code: 'EIO' }))
const flip = (bytes: Uint8Array) => Buffer.from(bytes.map((b) => b ^ 0x5a))
const safeStorage = {
  isEncryptionAvailable: () => keychain.available,
  encryptString: (text: string) => Buffer.concat([Buffer.from('v10'), flip(Buffer.from(text))]),
  // The worst case `sealed-file.ts` names: bytes that were never sealed come back unchanged instead of throwing.
  decryptString: (sealed: Buffer) => {
    if (!keychain.available || !keychain.unseals) throw new Error('unseal failed')
    return sealed.subarray(0, 3).toString() === 'v10' ? flip(sealed.subarray(3)).toString() : sealed.toString('utf8')
  },
}
const fsp = {
  ...real,
  readFile: (file: string, encoding?: BufferEncoding) => (path.basename(file) === fault.read ? eio() : real.readFile(file, encoding ?? null)),
  // An in-place rewrite cut off as in N2: opened for writing (so emptied), killed before the first byte.
  writeFile: async (file: string, data: string | Buffer) => { note('writeFile', file); await real.writeFile(file, fault.cut ? '' : data); if (fault.cut) await eio() },
  open: async (file: string, flags: string, mode?: number) => {
    note('open', file)
    const handle = await real.open(file, flags, mode)
    const sync = handle.sync.bind(handle)
    handle.sync = () => { note('sync', file); return sync() }
    if (fault.cut === 'write') handle.writeFile = async () => { await handle.write('cut'); return eio() }
    return handle
  },
  rename: (from: string, to: string) => {
    note('rename', to)
    if (fault.cut === 'kill') killed.resolve()
    // A kill: the process died here, so neither the rename nor any cleanup ever runs.
    return fault.cut === 'kill' ? new Promise<void>(() => {}) : fault.cut === 'rename' ? eio() : real.rename(from, to)
  },
  rm: (file: string, options?: { force?: boolean }) => { note('rm', file); return real.rm(file, options) },
}
const root = mkdtempSync(path.join(tmpdir(), 'nimbus-device-grants-'))
after(() => rmSync(root, { recursive: true, force: true }))

/** A cold start: the app's modules loaded anew over whatever `dir` holds. */
function boot(dir: string) {
  const system = { 'node:crypto': nodeCrypto, 'node:path': path, electron: { safeStorage } }
  const sealedFile = loadMainModule<typeof import('../main/sealed-file.ts')>('sealed-file', { ...system, 'node:fs': { promises: fsp } }, { Buffer })
  return loadMainModule<typeof import('../main/device/servers.ts')>('device/servers', { ...system, 'node:fs/promises': fsp, '../environment': { deviceDir: dir }, '../sealed-file': sealedFile, '../channel/crypto': channelCrypto }, { Buffer })
}
const heal = () => { Object.assign(keychain, { available: true, unseals: true }); Object.assign(fault, { read: undefined, cut: undefined }) }
/** A new profile with nothing saved, a working keychain and a working disk. */
function scene() {
  heal()
  killed = deferred()
  ops.length = 0
  const dir = path.join(mkdtempSync(path.join(root, 'profile-')), 'device')
  return { dir, file: path.join(dir, LIST), marker: path.join(dir, MARKER), app: boot(dir) }
}
const grant = (name: string): ServerRecord => ({ computerId: `id-${name}`, signKey: `sign-${name}`, name, profileId: `profile-${name}`, seed: channelCrypto.b64url(nodeCrypto.randomBytes(32)), urls: ['wss://server.invalid'], code: null })
const beta = grant('Beta')
const alpha = grant('Alpha')
const names = async (app: ReturnType<typeof boot>) => Array.from(await app.loadServers(), (r) => r.name).join()
const notTemp = () => ops.filter((op) => !op.endsWith('.tmp'))
const ownerOnlyAndSealed = (file: string) => (statSync(file).mode & 0o777) === 0o600 && [beta, alpha].every((r) => !readFileSync(file).includes(r.seed))

test('a grant is saved sealed and owner-only and a cold start reads it back; a missing list is an empty one', async () => {
  const { dir, file, app } = scene()
  assert.deepEqual([await names(app), ops], ['', []], 'reading a list that is not there gives none and writes nothing')
  await app.saveServers([beta])
  assert.equal(await names(boot(dir)), 'Beta')
  assert.deepEqual(readdirSync(dir), [LIST], 'no temp file is left')
  assert.ok(ownerOnlyAndSealed(file), 'owner-only, and no seed in plain text')
  assert.deepEqual(notTemp(), [`rename ${LIST}`], 'the list is only ever replaced whole, never rewritten in place')
  assert.match(ops.join(), /sync [^,]+\.tmp,rename/, 'the new list is flushed before it replaces the old one')
})

const unreadable: [string, (file: string) => void][] = [
  ['a read error (EIO)', () => { fault.read = LIST }],
  ['a failed unseal', () => { keychain.unseals = false }],
  ['an unavailable keychain', () => { keychain.available = false }],
  ['a plain-text list', (file) => writeFileSync(file, JSON.stringify([beta]))],
  ['a list cut to zero bytes', (file) => writeFileSync(file, '')],
  ['damaged JSON', (file) => writeFileSync(file, safeStorage.encryptString('[{'))],
  ['one damaged record', (file) => writeFileSync(file, safeStorage.encryptString(JSON.stringify([beta, { ...alpha, seed: 7 }])))],
]
for (const [what, damage] of unreadable) {
  test(`${what} is never taken for an empty list or a good one, and reading it changes nothing`, async () => {
    const { dir, file, app } = scene()
    await app.saveServers([beta])
    const good = readFileSync(file)
    damage(file)
    const damaged = readFileSync(file)
    ops.length = 0
    await assert.rejects(boot(dir).loadServers())
    assert.deepEqual([ops, readFileSync(file)], [[], damaged], 'a failed read writes nothing')
    // Restored (the disk reads again, the keychain unlocks, the file is put back): the grant works after a restart.
    heal()
    writeFileSync(file, good)
    assert.equal(await names(boot(dir)), 'Beta')
  })
}

for (const cut of ['write', 'rename', 'kill', 'locked'] as const) {
  test(`a second grant cut off (${cut}) leaves the first one's bytes as they were and working after a restart`, async () => {
    const { dir, file, app } = scene()
    await app.saveServers([beta])
    const before = readFileSync(file)
    ops.length = 0
    if (cut === 'locked') keychain.available = false
    else fault.cut = cut
    const save = app.saveServers([beta, alpha])
    await (cut === 'kill' ? killed.promise : assert.rejects(save))
    assert.deepEqual(readFileSync(file), before, 'the saved list is byte for byte what it was')
    assert.deepEqual(notTemp(), cut === 'rename' || cut === 'kill' ? [`rename ${LIST}`] : [], 'nothing but the temp file was written')
    if (cut === 'locked') assert.deepEqual(ops, [], 'with no keychain not even a temp file is written')
    const left = readdirSync(dir).filter((name) => name !== LIST).map((name) => path.join(dir, name))
    assert.equal(left.length, cut === 'kill' ? 1 : 0, 'a failed save removes its temp file; only a kill can leave one')
    assert.ok(left.every(ownerOnlyAndSealed), 'what a kill leaves behind is owner-only and sealed')
    heal()
    const cold = boot(dir)
    const [kept] = await cold.loadServers()
    assert.deepEqual([await names(cold), cold.publicKey(kept)], ['Beta', app.publicKey(beta)], 'Beta loads with the key the server knows')
    await cold.saveServers([beta, alpha])
    assert.equal(await names(boot(dir)), 'Beta,Alpha', 'the second grant can then be given')
  })
}

test('a Disconnect while the list is unreadable revokes just that key, with no keychain, and it never loads again', async () => {
  const { dir, file, marker, app } = scene()
  await app.saveServers([beta, alpha])
  const sealed = readFileSync(file)
  keychain.available = false
  await assert.rejects(app.loadServers())
  fault.cut = 'write'
  await assert.rejects(app.markRevoked(alpha))
  assert.deepEqual(readdirSync(dir), [LIST], 'a cut-off first marker leaves no half-written one to lock every server out')
  fault.cut = undefined
  await app.markRevoked(alpha)
  const marked = readFileSync(marker)
  assert.deepEqual(JSON.parse(marked.toString()), [app.publicKey(alpha)], 'the marker holds the public key only')
  assert.deepEqual(readFileSync(file), sealed, 'the sealed list is not touched')
  heal()
  assert.equal(await names(boot(dir)), 'Beta', 'Alpha stays revoked and Beta keeps its grant')
  // A marker that can't be read or is damaged can't be honored: no server is trusted and nothing is written.
  for (const damage of [() => { fault.read = MARKER }, () => writeFileSync(marker, '{"revoked":[]}'), () => writeFileSync(marker, '[7]')]) {
    damage()
    const held = readFileSync(marker)
    ops.length = 0
    const cold = boot(dir)
    for (const refused of [() => cold.loadServers(), () => cold.saveServers([beta]), () => cold.markRevoked(beta)]) await assert.rejects(refused())
    assert.deepEqual([ops, readFileSync(file), readFileSync(marker)], [[], sealed, held], 'an unreadable marker is never written over')
    heal()
    writeFileSync(marker, marked)
  }
  fault.cut = 'rename'
  await assert.rejects(app.markRevoked(beta))
  heal()
  assert.deepEqual([readFileSync(marker), readdirSync(dir).length], [marked, 2], 'a cut-off rewrite keeps the old marker and no temp file')
  const cold = boot(dir)
  await cold.saveServers([beta, alpha])
  assert.equal(await names(boot(dir)), 'Beta', 'a save that still carries the revoked key does not bring it back')
  await cold.saveServers([beta])
  assert.deepEqual([existsSync(marker), await names(boot(dir))], [false, 'Beta'], 'the revocation is done once the list no longer holds the key')
})
