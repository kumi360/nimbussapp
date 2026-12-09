import assert from 'node:assert/strict'
import { createRequire } from 'node:module'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
const require = createRequire(import.meta.url)
const dev = require('../../tools/dev-builder.cjs')
const { AppInfo } = require('app-builder-lib/out/appInfo')
const { getWindowsInstallationDirName, getWindowsInstallationAppPackageName } = require('app-builder-lib/out/targets/targetUtil')
const { parse } = require('yaml')
const prod = parse(readFileSync(new URL('../../electron-builder.yml', import.meta.url), 'utf8'))
const metadata = JSON.parse(readFileSync(new URL('../../package.json', import.meta.url), 'utf8'))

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
  assert.ok(new RegExp(prod.mac.signIgnore[0]).test('NimbusScreen.app/Contents/Helpers/cua-driver'))
  assert.deepEqual(prod.protocols.flatMap((p: { schemes: string[] }) => p.schemes), ['nimbus', 'app.nimbus.mac'])
  assert.deepEqual(prod.mac.extraFiles.map((f: { to: string }) => f.to), [
    'Library/LoginItems/NimbusScreen.app',
    'Library/LaunchAgents/app.nimbus.mac.screen.plist',
  ])
})

test('development packaging registers only development callbacks and background helpers', () => {
  assert.equal(dev.appId, 'app.nimbus.mac.dev')
  assert.equal(dev.productName, 'Nimbus Dev')
  assert.equal(dev.publish, null)
  assert.ok(new RegExp(dev.mac.signIgnore[0]).test('NimbusDevScreen.app/Contents/Helpers/cua-driver'))
  assert.deepEqual(dev.protocols.flatMap((p: { schemes: string[] }) => p.schemes), ['nimbus-dev', 'app.nimbus.mac.dev'])
  assert.deepEqual(dev.mac.extraFiles.map((f: { to: string }) => f.to), [
    'Library/LoginItems/NimbusDevScreen.app',
    'Library/LaunchAgents/app.nimbus.mac.dev.screen.plist',
  ])
  assert.ok(dev.win.extraResources.some((f: { to: string }) => f.to === 'codync-dev-hostw.exe'))
  assert.ok(!dev.win.extraResources.some((f: { to: string }) => f.to === 'codync-hostw.exe'))
  assert.equal(dev.linux.executableName, 'codync-dev')
})
