import assert from 'node:assert/strict'
import { createRequire } from 'node:module'
import { existsSync, readFileSync } from 'node:fs'
import { test } from 'node:test'
const require = createRequire(import.meta.url)
const dev = require('../../tools/dev-builder.cjs')
const { AppInfo } = require('app-builder-lib/out/appInfo')
const { getWindowsInstallationDirName, getWindowsInstallationAppPackageName } = require('app-builder-lib/out/targets/targetUtil')
const { parse } = require('yaml')
const prod = parse(readFileSync(new URL('../../electron-builder.yml', import.meta.url), 'utf8'))
const metadata = JSON.parse(readFileSync(new URL('../../package.json', import.meta.url), 'utf8'))

/** One electron-builder copy rule; `from` is relative to `apps/desktop`. */
interface Copy { from: string; to: string; filter?: string[] }
const variants = [['Nimbus', prod], ['Nimbus Dev', dev]] as const

test('Linux packages and Windows installation resources have separate development names', () => {
  const mainInfo = new AppInfo({ config: prod, metadata })
  const devInfo = new AppInfo({ config: dev, metadata: { ...metadata, ...dev.extraMetadata } })
  assert.equal(mainInfo.linuxPackageName, 'codync-desktop')
  assert.equal(devInfo.linuxPackageName, 'codync-desktop-dev')
  assert.notEqual(devInfo.updaterCacheDirName, mainInfo.updaterCacheDirName)
  assert.notEqual(getWindowsInstallationDirName(devInfo, true), getWindowsInstallationDirName(mainInfo, true))
  assert.notEqual(getWindowsInstallationAppPackageName(devInfo.name), getWindowsInstallationAppPackageName(mainInfo.name))
  assert.equal(dev.extraMetadata.desktopName, 'nimbus-dev.desktop')
})

test('macOS packaging declares local network access and disables upstream publish/notarize', () => {
  for (const config of [prod, dev]) {
    assert.ok(config.mac.extendInfo.NSLocalNetworkUsageDescription)
    assert.equal(config.publish, null)
    assert.equal(config.mac.notarize, false)
    assert.equal(config.mac.identity, null)
  }
  assert.equal(prod.appId, 'app.nimbus.mac')
  assert.equal(prod.productName, 'Nimbus')
  assert.deepEqual(prod.protocols.flatMap((p: { schemes: string[] }) => p.schemes), ['nimbus', 'app.nimbus.mac'])
})

for (const [name, config] of variants) {
  test(`${name}: the screen helper and the driver ship as plain executables inside the one app`, () => {
    // `extraFiles` land in `Contents/`. Nimbus starts these itself, so macOS attributes their grants to Nimbus.
    assert.deepEqual(config.mac.extraFiles, [
      { from: 'build/native/nimbus-screen', to: 'Helpers/nimbus-screen' },
      { from: 'build/native/agent-desktop', to: 'Helpers/agent-desktop' },
      { from: 'build/native/agent-desktop-macos-helper', to: 'Helpers/agent-desktop-macos-helper' },
      { from: 'build/native/WebRTC.framework', to: 'Frameworks/WebRTC.framework' },
    ])
    // Privacy & Security lists one app: no nested application, login item, launchd job or legacy driver.
    const payload: Copy[] = [...config.extraResources, ...config.mac.extraResources, ...config.mac.extraFiles]
    for (const { from, to } of payload) {
      for (const path of [from, to]) {
        assert.doesNotMatch(path, /\.app(\/|$)|LoginItems|LaunchAgents|\.plist$|Nimbus(Dev)? ?Screen|cua-driver/i, `${name} ships ${path}`)
      }
    }
    // Nothing shipped is exempt from the app's signature either (the old nested driver was).
    assert.deepEqual(config.mac.signIgnore ?? [], [])
  })

  test(`${name}: the driver is only the pinned agent-desktop build, shipped with its licence and provenance`, () => {
    const notices = config.mac.extraResources.filter((f: Copy) => f.to === 'agent-desktop')
    assert.deepEqual(notices, [{ from: '../../packaging/agent-desktop', to: 'agent-desktop', filter: ['LICENSE', 'provenance.json'] }])
    const source = new URL(`../../${notices[0].from}/`, import.meta.url)
    assert.ok(existsSync(new URL('LICENSE', source)), 'the licence that ships exists')
    const pin = JSON.parse(readFileSync(new URL('provenance.json', source), 'utf8'))
    // Every pinned binary ships, and no driver binary ships without a pin.
    const drivers = config.mac.extraFiles.filter((f: Copy) => /agent-desktop/.test(f.to))
    assert.deepEqual(
      drivers.map((f: Copy) => [f.from, f.to]).sort(),
      Object.keys(pin.binaries).map((binary) => [`build/native/${binary}`, `Helpers/${binary}`]).sort(),
    )
    assert.ok(drivers.length > 0)
    assert.match(pin.commit, /^[0-9a-f]{40}$/)
    assert.equal(pin.target, `darwin-${config.mac.target[0].arch}`, 'pinned for the architecture that is packaged')
    for (const binary of Object.values(pin.binaries) as { sha256: string; size: number }[]) {
      assert.match(binary.sha256, /^[0-9a-f]{64}$/)
      assert.ok(Number.isInteger(binary.size) && binary.size > 0)
    }
  })
}

test('development packaging registers only development callbacks and installation names', () => {
  assert.equal(dev.appId, 'app.nimbus.mac.dev')
  assert.equal(dev.productName, 'Nimbus Dev')
  assert.equal(dev.publish, null)
  assert.deepEqual(dev.protocols.flatMap((p: { schemes: string[] }) => p.schemes), ['nimbus-dev', 'app.nimbus.mac.dev'])
  assert.ok(dev.win.extraResources.some((f: { to: string }) => f.to === 'codync-dev-hostw.exe'))
  assert.ok(!dev.win.extraResources.some((f: { to: string }) => f.to === 'codync-hostw.exe'))
  assert.equal(dev.linux.executableName, 'codync-dev')
})
