import assert from 'node:assert/strict'
import { test } from 'node:test'
import { computerAccessStep, computerPermissionSettings, shouldSyncScreenAgent, type ScreenAgentState } from './computer-access.ts'
import type { ScreenState } from './models.ts'

const screen: ScreenState = { enabled: true, connected: true, capture: false, input: false, platform: 'macos', displays: [], userControl: false, agentBot: null, computerUse: true, viewers: 0 }
const agent: ScreenAgentState = { available: true, registered: true }
/** What the app before single-app Nimbus recorded while its login item was registered. */
const legacyStamp = '/Applications/Nimbus.app/Contents/Library/LoginItems/NimbusScreen.app@1765700000000'

test('startup never starts a fresh helper, but restores an explicit choice and one made in the app before it', () => {
  // (host says the screen is on, this app's recorded choice, the old app's registration stamp, its update marker)
  assert.equal(shouldSyncScreenAgent(true, undefined, undefined, undefined), false, 'a fresh install has no choice to restore')
  assert.equal(shouldSyncScreenAgent(true, undefined, null, false), false, 'the old app had it off')
  assert.equal(shouldSyncScreenAgent(true, true, null, false), true, 'switched on in this app')
  assert.equal(shouldSyncScreenAgent(true, undefined, legacyStamp, false), true, 'registered by the old app')
  assert.equal(shouldSyncScreenAgent(true, undefined, null, true), true, 'unregistered by the old app only for its update')
  assert.equal(shouldSyncScreenAgent(true, false, null, false), false, 'switched off in this app')
  assert.equal(shouldSyncScreenAgent(true, false, legacyStamp, true), false, 'switching it off outlives what the old app recorded')
  for (const choice of [undefined, true, false]) {
    assert.equal(shouldSyncScreenAgent(false, choice, legacyStamp, true), false, 'the host has the remote screen off')
  }
})

test('macOS setup advances only with observed permissions, and recovers after revocation', () => {
  assert.equal(computerAccessStep('darwin', false, screen, agent), 'host')
  assert.equal(computerAccessStep('darwin', true, null, agent), 'host')
  assert.equal(computerAccessStep('darwin', true, screen, { ...agent, available: false }), 'unavailable')
  assert.equal(computerAccessStep('darwin', true, { ...screen, enabled: false }, agent), 'enable')
  assert.equal(computerAccessStep('darwin', true, screen, { ...agent, registered: false }), 'enable')
  assert.equal(computerAccessStep('darwin', true, { ...screen, connected: false }, agent), 'helper')
  assert.equal(computerAccessStep('darwin', true, screen, agent), 'capture')
  assert.equal(computerAccessStep('darwin', true, { ...screen, capture: true }, agent), 'input')
  assert.equal(computerAccessStep('darwin', true, { ...screen, capture: true, input: true }, agent), 'ready')
  assert.equal(computerAccessStep('darwin', true, { ...screen, input: true }, agent), 'capture')
})

test('macOS has no approval step of its own: a helper Nimbus has not started asks to enable, whatever the host reports', () => {
  const flags = [false, true]
  const steps = new Set<string>()
  for (const enabled of flags) for (const connected of flags) for (const capture of flags) for (const input of flags) {
    const state = { ...screen, enabled, connected, capture, input }
    // Even when the host already reports a connected helper with every grant.
    assert.equal(computerAccessStep('darwin', true, state, { available: true, registered: false }), 'enable')
    assert.equal(computerAccessStep('darwin', true, state, { available: false, registered: false }), 'unavailable')
    for (const available of flags) for (const registered of flags) steps.add(computerAccessStep('darwin', true, state, { available, registered }))
    steps.add(computerAccessStep('darwin', true, state, null))
  }
  assert.deepEqual([...steps].sort(), ['capture', 'enable', 'helper', 'input', 'ready', 'unavailable'])
})

test('macOS grants are opened in Screen Recording and Accessibility only, never Login Items', () => {
  assert.deepEqual(computerPermissionSettings, {
    capture: 'x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture',
    input: 'x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility',
  })
})

test('Linux requests a portal session and Windows never asks for macOS grants', () => {
  assert.equal(computerAccessStep('linux', true, screen, null), 'portal')
  assert.equal(computerAccessStep('linux', true, { ...screen, capture: true }, null), 'portal')
  assert.equal(computerAccessStep('linux', true, { ...screen, capture: true, input: true }, null), 'ready')
  assert.equal(computerAccessStep('win32', true, { ...screen, connected: false, enabled: false }, null), 'ready')
})

test('a device-role Mac follows device-node only: ready, or the device step whatever the host inputs say', () => {
  const ready = { ready: true, reason: null }
  const missing = { ready: false, reason: 'Allow Screen Recording and Accessibility for Nimbus.' }
  const granted = { ...screen, capture: true, input: true }
  for (const platform of ['darwin', 'linux', 'win32']) for (const online of [false, true]) {
    for (const state of [null, screen, granted]) for (const a of [null, agent, { available: false, registered: false }]) {
      assert.equal(computerAccessStep(platform, online, state, a, ready), 'ready')
      assert.equal(computerAccessStep(platform, online, state, a, missing), 'device', 'never "host", and never ready from host inputs')
    }
  }
  assert.equal(computerAccessStep('darwin', false, null, null, { ready: false, reason: null }), 'device')
})

test('without a device state the steps are unchanged', () => {
  const granted = { ...screen, capture: true, input: true }
  for (const [platform, online, state, a] of [
    ['darwin', false, screen, agent], ['darwin', true, null, agent], ['darwin', true, screen, agent],
    ['darwin', true, granted, agent], ['darwin', true, screen, { ...agent, registered: false }], ['linux', true, screen, null],
    ['win32', true, screen, null], ['win32', true, { ...screen, computerUse: false }, null],
  ] as const) {
    assert.equal(computerAccessStep(platform, online, state, a, null), computerAccessStep(platform, online, state, a))
  }
  assert.equal(computerAccessStep('darwin', false, null, agent, null), 'host')
  assert.equal(computerAccessStep('darwin', true, granted, agent, null), 'ready')
})
