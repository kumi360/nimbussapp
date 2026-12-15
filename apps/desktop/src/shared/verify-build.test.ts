import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { test, type TestContext } from 'node:test'

const require = createRequire(import.meta.url)
const verifyBuild = require('../../tools/verify-build.cjs')
const { Arch } = require('electron-builder')
const { parse } = require('yaml')

/** What a Mac app cannot work without: the host, speech, and the screen helper, driver and WebRTC that Nimbus starts itself. */
const MAC_NATIVE = ['codync-host', 'codync-speech', 'nimbus-screen', 'agent-desktop', 'agent-desktop-macos-helper', 'WebRTC.framework/WebRTC']
const APP_ID = { dev: 'app.nimbus.mac.dev', main: 'app.nimbus.mac' } as const
type Variant = keyof typeof APP_ID
const WEIGHTS = ['light', 'regular', 'medium', 'semibold', 'bold', 'black']

function fixture(t: TestContext, platform = 'darwin', arch = Arch.x64, variant: Variant = 'dev') {
  const projectDir = mkdtempSync(join(tmpdir(), 'codync-verify-build-'))
  t.after(() => rmSync(projectDir, { recursive: true, force: true }))
  mkdirSync(join(projectDir, 'resources'))
  writeFileSync(join(projectDir, 'resources/account-config.json'), JSON.stringify({ environment: variant }))
  if (platform === 'win32') writeHost(projectDir, 0x8664)
  if (platform === 'darwin') for (const name of MAC_NATIVE) writeNative(projectDir, name, 'fixture')
  return { electronPlatformName: platform, arch, packager: { projectDir, appInfo: { id: APP_ID[variant] } } }
}

/** A Mac tree with everything packaging needs, so a rejection is caused by what the test then removes. */
function completeMac(t: TestContext, variant: Variant) {
  const context = fixture(t, 'darwin', Arch.arm64, variant)
  const symbols = join(context.packager.projectDir, 'out/renderer/symbols')
  mkdirSync(symbols, { recursive: true })
  writeFileSync(join(symbols, 'manifest.json'), JSON.stringify({ 'apple.logo': { w: 0.9, h: 1.15 } }))
  for (const weight of WEIGHTS) writeFileSync(join(symbols, `apple.logo.${weight}.png`), 'fixture')
  return context
}

/** A bundled Windows host with only the PE header fields the check reads. */
function writeHost(projectDir: string, machine: number) {
  const exe = Buffer.alloc(0x100)
  exe.writeUInt32LE(0x80, 0x3c)
  exe.write('PE\0\0', 0x80, 'latin1')
  exe.writeUInt16LE(machine, 0x84)
  writeNative(projectDir, 'codync-host.exe', exe)
}

function writeNative(projectDir: string, name: string, contents: string | Buffer) {
  const file = join(projectDir, 'build/native', name)
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, contents)
}

/** The refusal that names exactly `name` (`agent-desktop` is also the start of its helper's name). */
const missing = (name: string) => new RegExp(`missing ${name.replace(/[.*+?^${}()|[\]\\/]/g, '\\$&')}; `)

test('macOS packaging requires the Apple logo manifest entry and every rendered weight', async (t) => {
  const context = fixture(t)
  await assert.rejects(verifyBuild(context), /ENOENT/)
  const symbols = join(context.packager.projectDir, 'out/renderer/symbols')
  mkdirSync(symbols, { recursive: true })
  writeFileSync(join(symbols, 'manifest.json'), '{}')
  await assert.rejects(verifyBuild(context), /missing the Apple logo/)
  writeFileSync(join(symbols, 'manifest.json'), JSON.stringify({ 'apple.logo': { w: 0.9, h: 1.15 } }))
  await assert.rejects(verifyBuild(context), /ENOENT/)
  for (const weight of WEIGHTS) {
    writeFileSync(join(symbols, `apple.logo.${weight}.png`), 'fixture')
  }
  await assert.doesNotReject(verifyBuild(context))
})

for (const variant of ['dev', 'main'] as const) {
  test(`macOS ${variant} packaging refuses an app without its host, speech helper, screen helper, driver or WebRTC`, async (t) => {
    for (const name of MAC_NATIVE) {
      const context = completeMac(t, variant)
      await assert.doesNotReject(verifyBuild(context))
      rmSync(join(context.packager.projectDir, 'build/native', name))
      await assert.rejects(verifyBuild(context), missing(name))
    }
  })

  test(`macOS ${variant} packaging refuses a tree that only has the old nested screen app`, async (t) => {
    const context = completeMac(t, variant)
    rmSync(join(context.packager.projectDir, 'build/native/nimbus-screen'))
    const legacy = variant === 'dev' ? 'NimbusDevScreen' : 'NimbusScreen'
    writeNative(context.packager.projectDir, `${legacy}.app/Contents/MacOS/${legacy}`, 'fixture')
    writeNative(context.packager.projectDir, `${legacy}.app/Contents/Helpers/cua-driver`, 'fixture')
    await assert.rejects(verifyBuild(context), missing('nimbus-screen'))
  })

  test(`macOS ${variant} packaging checks every native file its configuration copies into the app`, async (t) => {
    // electron-builder skips a missing source without a word, so each one must be refused before packing.
    const config = variant === 'dev' ? require('../../tools/dev-builder.cjs') : parse(readFileSync(new URL('../../electron-builder.yml', import.meta.url), 'utf8'))
    const copied: string[] = [...config.mac.extraResources, ...config.mac.extraFiles]
      .map((f: { from: string }) => f.from)
      .filter((from: string) => from.startsWith('build/native/'))
    assert.ok(copied.length > 0)
    for (const from of copied) {
      const context = completeMac(t, variant)
      rmSync(join(context.packager.projectDir, from), { recursive: true })
      await assert.rejects(verifyBuild(context), /The macOS build is missing .+; run the matching dist script\./, from)
    }
    // And nothing is demanded that the app would not ship.
    for (const name of MAC_NATIVE) {
      const file = `build/native/${name}`
      assert.ok(copied.some((from) => file === from || file.startsWith(`${from}/`)), name)
    }
  })
}

test('Linux and Windows packaging does not require Apple-only SF Symbols', async (t) => {
  for (const platform of ['linux', 'win32']) {
    await assert.doesNotReject(verifyBuild(fixture(t, platform)))
  }
})

test('Windows packaging refuses a host built for the other architecture', async (t) => {
  const arm = fixture(t, 'win32', Arch.arm64)
  await assert.rejects(verifyBuild(arm), /Windows arm64 app with a host built for x64/)
  writeHost(arm.packager.projectDir, 0xaa64)
  await assert.doesNotReject(verifyBuild(arm))
})
