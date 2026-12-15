import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { ScreenState } from '../../shared/models'
import { accessPages, accessPageReady, resumedPage } from './access-onboarding.ts'

test('macOS setup asks only for the two Nimbus grants: no helper or Login Items page and no upstream GitHub star page', () => {
  const pages = accessPages('darwin')
  assert.deepEqual(pages.map((page) => page.id), ['capture', 'input'])
  // Privacy & Security lists one app, Nimbus: no page may send the user looking for a second one.
  for (const page of pages) assert.doesNotMatch(page.label, /Nimbus ?Screen|Codync ?Screen|Login Items|background/i)
})

test('other desktops only show supported permissions', () => {
  assert.deepEqual(accessPages('linux').map((page) => page.id), ['helper', 'portal'])
  assert.deepEqual(accessPages('win32').map((page) => page.id), ['control'])
})

test('a completed permission can continue before the whole computer is ready', () => {
  const screen = { enabled: true, connected: true, capture: true, input: false } as ScreenState
  assert.equal(accessPageReady('helper', 'input', screen), true)
  assert.equal(accessPageReady('capture', 'input', screen), true)
  assert.equal(accessPageReady('input', 'input', screen), false)
  assert.equal(accessPageReady('portal', 'portal', screen), false)
  // The helper page (Linux) stays open until the helper is both switched on and running.
  assert.equal(accessPageReady('helper', 'enable', screen), false)
  assert.equal(accessPageReady('helper', 'helper', screen), false)
  assert.equal(accessPageReady('helper', 'input', { ...screen, connected: false }), false)
  assert.equal(accessPageReady('helper', 'input', { ...screen, enabled: false }), false)
  assert.equal(accessPageReady('capture', 'host', screen), false)
  assert.equal(accessPageReady('capture', 'unavailable', screen), false)
  assert.equal(accessPageReady('helper', 'host', null), false)
  assert.equal(accessPageReady('star', 'ready', screen), false)
})

test('reopening mid-setup returns to the saved page, or past it once its permission is granted', () => {
  const pages = accessPages('darwin').map((page) => page.id)
  const screen = { enabled: true, connected: true, platform: 'macos', capture: false, input: false } as ScreenState
  assert.equal(resumedPage(pages, 'capture', 'capture', screen), 'capture')
  assert.equal(resumedPage(pages, 'capture', 'input', { ...screen, capture: true }), 'input')
  assert.equal(resumedPage(pages, 'capture', 'ready', { ...screen, capture: true, input: true }), 'capture')
  // Still waiting for the host or the helper: no decision yet.
  assert.equal(resumedPage(pages, 'capture', 'host', null), null)
  assert.equal(resumedPage(pages, 'capture', 'helper', { ...screen, connected: false }), null)
  // Nimbus has not started its helper yet (a relaunch, before the launch sync): no decision either.
  assert.equal(resumedPage(pages, 'input', 'enable', { ...screen, capture: true }), null)
  // A helper that just reconnected reads as connected with nothing granted until its first status.
  assert.equal(resumedPage(pages, 'capture', 'capture', { ...screen, platform: '' }), null)
  // Windows has no helper: its one page is decided by the host alone.
  assert.equal(resumedPage(accessPages('win32').map((page) => page.id), 'control', 'ready', { ...screen, platform: '', computerUse: true }), 'control')
})
