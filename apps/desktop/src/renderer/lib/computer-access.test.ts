import assert from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { registerHooks } from 'node:module'
import { test } from 'node:test'
import type { AppModel } from '../store/app-model'

registerHooks({ resolve(specifier, context, nextResolve) {
  if (specifier.startsWith('@shared/')) return nextResolve(new URL(`../../shared/${specifier.slice(8)}.ts`, import.meta.url).href, context)
  if (specifier.startsWith('.') && context.parentURL && !/\.[a-z]+$/.test(specifier)) {
    const url = new URL(`${specifier}.ts`, context.parentURL)
    if (existsSync(url)) return nextResolve(url.href, context)
  }
  return nextResolve(specifier, context)
} })

test('permission setup uses the local host identity even when a remote computer is selected', async () => {
  Object.assign(globalThis, { window: { codync: { computerName: 'OS computer name' } } })
  const local = { hostName: 'Local host' }
  const state = { local: local as typeof local | null, selectedStore: { hostName: 'Remote host' } }
  const { ComputerAccess } = await import('../store/computer-access.ts')
  const access = new ComputerAccess(state as unknown as AppModel)
  assert.equal(access.computerName, 'Local host')
  local.hostName = 'Renamed local host'
  assert.equal(access.computerName, 'Renamed local host')
  state.local = null
  assert.equal(access.computerName, 'OS computer name')
  window.codync.computerName = ''
  assert.equal(access.computerName, 'Your computer')
})

test('repeated checks never request permissions; explicit actions and failures stay reviewable', async () => {
  const calls: string[] = []
  let fail = false
  let capture = false
  let settings = ''
  Object.assign(globalThis, { window: { codync: { platform: 'darwin', app: {
    screenAgentState: async () => ({ available: true, registered: true }),
    // Not a device-role Mac: the local host is asked.
    deviceAccess: async () => null,
    openSettings: (url: string) => { settings = url },
  } } } })
  const app = { local: { connection: { kind: 'online' }, client: { call: async (method: string) => {
    calls.push(method)
    if (method === 'requestScreenPermission' && fail) throw new Error('Permission denied')
    return { enabled: true, connected: true, capture, input: false, permissionApp: 'Nimbus Dev' }
  } } }, setRemoteScreen: async () => { calls.push('enable') }, screenError: null } as unknown as AppModel
  const { ComputerAccess } = await import('../store/computer-access.ts')
  const access = new ComputerAccess(app)
  assert.equal(access.helperName, 'Nimbus', 'until the helper names its app, the grants are asked for Nimbus')
  await access.refresh()
  await access.refresh()
  assert.deepEqual(calls, ['screenStatus', 'screenStatus'])
  assert.equal(access.helperName, 'Nimbus Dev')
  assert.equal(access.step, 'capture')
  access.openSettings('input')
  assert.match(settings, /Privacy_Accessibility/)
  assert.equal(access.step, 'capture')
  fail = true
  await access.request('capture')
  assert.equal(access.busy, null)
  assert.equal(access.error, 'Permission denied')
  assert.equal(access.requested.has('capture'), true)
  fail = false
  capture = true
  await access.request('capture')
  assert.equal(access.error, null)
  assert.equal(access.step, 'input')
  await access.enable()
  assert.ok(calls.includes('enable'))
})

test('a device-role Mac reads its own state and never asks a local host for screenStatus', async () => {
  const calls: string[] = []
  let device: { ready: boolean, reason: string | null } | null = { ready: false, reason: 'Allow Screen Recording and Accessibility for Nimbus.' }
  Object.assign(globalThis, { window: { codync: { platform: 'darwin', app: {
    screenAgentState: async () => ({ available: true, registered: true }),
    deviceAccess: async () => device,
  } } } })
  // Even if a local host looked online, the device state wins and the host is not called.
  const app = { local: { connection: { kind: 'online' }, client: { call: async (method: string) => {
    calls.push(method)
    return { enabled: true, connected: true, capture: true, input: true }
  } } }, screenError: null } as unknown as AppModel
  const { ComputerAccess } = await import('../store/computer-access.ts')
  const access = new ComputerAccess(app)
  await access.refresh()
  assert.deepEqual(calls, [])
  assert.equal(access.screen, null)
  assert.equal(access.step, 'device')
  assert.equal(access.device?.reason, 'Allow Screen Recording and Accessibility for Nimbus.')
  assert.equal(access.error, null)
  device = { ready: true, reason: null }
  await access.refresh()
  assert.deepEqual(calls, [])
  assert.equal(access.step, 'ready')
  device = null
  await access.refresh()
  assert.deepEqual(calls, ['screenStatus'], 'a non-device Mac asks its local host again')
  assert.equal(access.device, null)
})

test('a device-role Mac with no local host is never "waiting for the host"', async () => {
  Object.assign(globalThis, { window: { codync: { platform: 'darwin', app: {
    screenAgentState: async () => ({ available: true, registered: true }),
    deviceAccess: async () => ({ ready: false, reason: 'No server uses this Mac yet. Allow one from the Nimbus menu.' }),
  } } } })
  const { ComputerAccess } = await import('../store/computer-access.ts')
  const access = new ComputerAccess({ local: null, screenError: null } as unknown as AppModel)
  assert.equal(access.step, 'host', 'before the first check, nothing is known')
  await access.refresh()
  assert.equal(access.step, 'device')
})
