import assert from 'node:assert/strict'
import * as nodeCrypto from 'node:crypto'
import * as path from 'node:path'
import { test } from 'node:test'
import * as channelCrypto from './crypto.ts'
import { loadMainModule } from '../../shared/test-support/main-module.ts'

// NB-007 kept relay servers (docs/plans/nimbus-nb007-persistent-tester1.md): the real `relay-servers.ts` and the real
// `channel/index.ts` routing, loaded by `loadMainModule` behind fail-closed boundaries. The sealed file is an in-memory
// stand-in (one map per simulated Mac, shared across simulated relaunches); every key is made up here.

const PROFILE = '/synthetic/app-data/Nimbus Desktop'
const FILE = path.join(PROFILE, 'relay-servers.bin')
const ORIGIN = 'https://relay.keep.fixture.test'
/** The module runs in its own realm: compare its values as plain data. */
const plain = (value: unknown): unknown => (value === undefined ? undefined : JSON.parse(JSON.stringify(value)))

type Disk = Map<string, string> & { locked?: boolean; writes?: number }

function sealed(disk: Disk) {
  return {
    readSealedStrict: async (file: string) => {
      if (disk.locked) throw new Error('The keychain is unavailable.')
      return disk.get(file) ?? null
    },
    writeSealedStrict: async (file: string, text: string) => {
      if (disk.locked) throw new Error('The keychain is unavailable.')
      disk.writes = (disk.writes ?? 0) + 1
      disk.set(file, text)
    },
  }
}

const servers = loadMainModule<{ newSeed: () => string; publicKey: (r: { seed: string }) => string; deviceKey: (r: { seed: string }) => { key: nodeCrypto.KeyObject } }>('device/servers', {
  'node:crypto': nodeCrypto,
  'node:fs/promises': {},
  'node:path': path,
  electron: { safeStorage: {} },
  '../environment': { deviceDir: path.join(PROFILE, 'device') },
  '../sealed-file': {},
  '../channel/crypto': channelCrypto,
}, { Buffer })

interface Kept {
  computerId: string
  signKey: string
  name: string
  origin: string
  seed: string
}
interface RelayServers {
  addRelayServer: (s: Kept) => Promise<void>
  removeRelayServer: (id: string) => Promise<void>
  loadRelayServers: () => Promise<Kept[]>
  relayServerFor: (id: string, signKey: string) => Promise<Kept | null>
  listRelayServers: () => Promise<{ computerId: string; signKey: string; name: string }[]>
  relayIdentity: (s: { seed: string }) => { key: nodeCrypto.KeyObject; publicKey: string }
}

/** One app start's `relay-servers.ts` over `disk`. */
const relayServers = (disk: Disk, errors: unknown[] = []) => loadMainModule<RelayServers>('channel/relay-servers', {
  'node:path': path,
  '../device/servers': servers,
  '../environment': { profileDir: PROFILE },
  '../sealed-file': sealed(disk),
}, { JSON, console: { error: (...args: unknown[]) => void errors.push(args) } })

const keptFor = (seed = servers.newSeed()): Kept => {
  const sign = nodeCrypto.generateKeyPairSync('ed25519')
  const signKey = (sign.publicKey.export({ format: 'jwk' }) as { x: string }).x
  const computerId = channelCrypto.b64url(nodeCrypto.createHash('sha256').update(channelCrypto.unb64url(signKey)).digest().subarray(0, 16))
  return { computerId, signKey, name: 'Tester1', origin: ORIGIN, seed }
}

/** One app start's `channel/index.ts`, registered: every RelayChannel it builds, every dial and account identity asked for. */
async function registered(disk: Disk, user: string | null) {
  const c = {
    handlers: new Map<string, (...args: unknown[]) => unknown>(),
    built: [] as { computerId: string; signKey: string; pub: string; dial: () => unknown }[],
    dials: [] as { url: string; publicKey: string }[],
    accountIdentities: [] as string[],
    account: { state: { cloudURL: user ? 'https://cloud.fixture.test' : null, user: user ? { userId: user } : null }, on: () => {} },
  }
  const mod = loadMainModule<{ registerChannels: (a: unknown) => void }>('channel/index', {
    electron: {
      BrowserWindow: { getAllWindows: () => [] },
      ipcMain: { handle: (name: string, fn: (...args: unknown[]) => unknown) => void c.handlers.set(name, fn), on: () => {} },
    },
    '../attention': { isAttended: () => true, onAttention: () => {} },
    '../cloud': { identity: async (id: string) => { c.accountIdentities.push(id); throw new Error('account identity must not be used here') } },
    './crypto.ts': channelCrypto,
    './dial.ts': { dialRelay: (url: URL, id: { publicKey: string }) => void c.dials.push({ url: String(url), publicKey: id.publicKey }) },
    './relay-servers': relayServers(disk),
    './relay-channel.ts': {
      RelayChannel: class {
        state = 'idle'
        readonly signKey: string
        constructor(setup: { computerId: string; signKey: string; device: { pub: Uint8Array }; dial: () => unknown }) {
          this.signKey = setup.signKey
          c.built.push({ computerId: setup.computerId, signKey: setup.signKey, pub: channelCrypto.b64url(setup.device.pub), dial: setup.dial })
        }
        setAttended() {}
        close() {}
        async call(method: string) {
          return { method }
        }
      },
      unreachable: () => ({ status: 503, message: 'unreachable' }),
    },
  }, { URL, console })
  mod.registerChannels(c.account)
  const call = (computerId: string, signKey: string) =>
    c.handlers.get('channel:call')!(null, computerId, signKey, 'hello', {}, 1000) as Promise<{ ok: boolean; value?: unknown; error?: { status: number; message: string } }>
  return { ...c, call }
}

test('a kept record round-trips sealed; another computer is kept beside it; forget removes only its own', async () => {
  const disk: Disk = new Map()
  const rs = relayServers(disk)
  assert.deepEqual(plain(await rs.loadRelayServers()), [], 'a missing file is an empty list')
  const a = keptFor()
  const b = keptFor()
  await rs.addRelayServer(a)
  await rs.addRelayServer(b)
  const a2 = { ...keptFor(), computerId: a.computerId, signKey: a.signKey }
  await rs.addRelayServer(a2)
  assert.deepEqual(plain((await rs.loadRelayServers()).map((s) => s.seed)), [b.seed, a2.seed], 'the same computer is replaced, the other kept')
  assert.deepEqual([...disk.keys()], [FILE], 'one file, in the profile folder itself (not device/)')
  await rs.removeRelayServer(b.computerId)
  assert.deepEqual(plain((await rs.loadRelayServers()).map((s) => s.computerId)), [a.computerId])
})

test('only the exact computer and sign key match; the list never carries the seed or origin', async () => {
  const disk: Disk = new Map()
  const rs = relayServers(disk)
  const a = keptFor()
  await rs.addRelayServer(a)
  const other = keptFor()
  assert.equal((await rs.relayServerFor(a.computerId, a.signKey))?.seed === a.seed, true)
  assert.equal(await rs.relayServerFor(a.computerId, other.signKey), null, 'wrong sign key')
  assert.equal(await rs.relayServerFor(other.computerId, a.signKey), null, 'wrong computer')
  const listed = await rs.listRelayServers()
  assert.deepEqual(plain(listed), [{ computerId: a.computerId, signKey: a.signKey, name: 'Tester1' }])
  assert.ok(!JSON.stringify(listed).includes(a.seed) && !JSON.stringify(listed).includes(ORIGIN))
  assert.equal(rs.relayIdentity(a).publicKey, servers.publicKey(a), 'the identity signs with the saved seed')
})

test('a damaged file or locked keychain: lookups say none, writes refuse, and the file is never written over', async () => {
  for (const damage of ['not json', '{"a":1}', '[{"computerId":"x"}]', JSON.stringify([{ ...keptFor(), origin: 'http://plain.fixture.test' }])]) {
    const disk: Disk = new Map([[FILE, damage]])
    const errors: unknown[] = []
    const rs = relayServers(disk, errors)
    assert.equal(await rs.relayServerFor('x', 'y'), null)
    assert.deepEqual(plain(await rs.listRelayServers()), [])
    await assert.rejects(rs.addRelayServer(keptFor()))
    await assert.rejects(rs.removeRelayServer('x'))
    assert.deepEqual([disk.get(FILE), disk.writes ?? 0], [damage, 0], 'never written over')
    assert.ok(errors.length >= 2, 'logged')
  }
  const disk: Disk = new Map()
  disk.locked = true
  const rs = relayServers(disk, [])
  assert.equal(await rs.relayServerFor('x', 'y'), null)
  await assert.rejects(rs.addRelayServer(keptFor()))
  assert.equal(disk.size, 0)
})

test('with no account, a kept server opens its channel over its own relay with its own key (no "Sign in again")', async () => {
  const disk: Disk = new Map()
  const kept = keptFor()
  await relayServers(disk).addRelayServer(kept)
  const app = await registered(disk, null)
  const answer = await app.call(kept.computerId, kept.signKey)
  assert.deepEqual(plain(answer), { ok: true, value: { method: 'hello' } })
  assert.equal(app.built.length, 1)
  assert.deepEqual([app.built[0]!.computerId, app.built[0]!.signKey, app.built[0]!.pub], [kept.computerId, kept.signKey, servers.publicKey(kept)])
  app.built[0]!.dial()
  assert.deepEqual(app.dials, [{ url: `${ORIGIN}/v1/relay/device/${kept.computerId}?v=1`, publicKey: servers.publicKey(kept) }])
  assert.deepEqual(app.accountIdentities, [], 'the account identity is never asked for')
  await app.call(kept.computerId, kept.signKey)
  assert.equal(app.built.length, 1, 'the open channel is reused')
  const listed = await (app.handlers.get('channel:relayServers')!() as Promise<unknown>)
  assert.deepEqual(plain(listed), [{ computerId: kept.computerId, signKey: kept.signKey, name: 'Tester1' }])
})

test('a pin that does not match the kept record falls back to the account path and never uses the kept key', async () => {
  const disk: Disk = new Map()
  const kept = keptFor()
  await relayServers(disk).addRelayServer(kept)
  const before = disk.get(FILE)
  const app = await registered(disk, null)
  for (const [cid, sk] of [[kept.computerId, keptFor().signKey], [keptFor().computerId, kept.signKey]] as const) {
    const answer = await app.call(cid, sk)
    assert.deepEqual([answer.ok, answer.error?.status, /Sign in again/.test(answer.error?.message ?? '')], [false, 0, true])
  }
  assert.deepEqual([app.built.length, app.dials.length, disk.get(FILE) === before], [0, 0, true])
})

test('simulated relaunch: a new app start over the same profile reattaches with the same key and no new pairing', async () => {
  const disk: Disk = new Map()
  const kept = keptFor()
  await relayServers(disk).addRelayServer(kept)
  const writes = disk.writes
  const pubs: string[] = []
  for (let start = 0; start < 2; start++) {
    const app = await registered(disk, null)
    assert.equal((await app.call(kept.computerId, kept.signKey)).ok, true)
    pubs.push(app.built[0]!.pub)
  }
  assert.deepEqual(pubs, [servers.publicKey(kept), servers.publicKey(kept)])
  assert.equal(disk.writes, writes, 'nothing written on relaunch')
})
