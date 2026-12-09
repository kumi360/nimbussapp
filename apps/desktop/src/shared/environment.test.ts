import assert from 'node:assert/strict'
import { test } from 'node:test'
import { environmentProfile, hostEnvironmentError } from './environment.ts'

test('development installations cannot share production resources and self-updates are disabled', () => {
  const prod = environmentProfile('main')
  const dev = environmentProfile('dev')
  assert.equal(prod.name, 'Nimbus')
  assert.equal(prod.userDataFolder, 'Nimbus Desktop')
  assert.equal(prod.appId, 'app.nimbus.mac')
  assert.equal(prod.scheme, 'nimbus')
  assert.equal(prod.port, 19422)
  assert.equal(prod.dataFolder, '.nimbus-host')
  assert.equal(prod.hostLabel, 'app.nimbus.mac.host')
  assert.equal(prod.screenLabel, 'app.nimbus.mac.screen')
  assert.equal(prod.screenName, 'NimbusScreen')
  assert.equal(prod.supervisor, 'codync-hostw.exe')
  assert.equal(prod.releaseUpdates, false)
  assert.equal(dev.releaseUpdates, false)
  for (const key of (Object.keys(prod) as (keyof typeof prod)[]).filter((k) => k !== 'releaseUpdates')) {
    assert.notEqual(dev[key], prod[key], key)
  }
})

test('a development app rejects production and old unidentified hosts', () => {
  assert.equal(hostEnvironmentError('main', undefined), null)
  assert.equal(hostEnvironmentError('main', 'main'), null)
  assert.equal(hostEnvironmentError('dev', 'dev'), null)
  assert.ok(hostEnvironmentError('dev', undefined))
  assert.ok(hostEnvironmentError('dev', 'main'))
  assert.ok(hostEnvironmentError('main', 'dev'))
})
