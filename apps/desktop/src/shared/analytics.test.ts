import assert from 'node:assert/strict'
import { test } from 'node:test'
import { maySendSetupFailure } from './analytics.ts'

test('Nimbus never sends host setup failures to PostHog', () => {
  assert.equal(maySendSetupFailure(true, true), false)
  assert.equal(maySendSetupFailure(undefined, false), false)
  assert.equal(maySendSetupFailure(false, false), false)
  assert.equal(maySendSetupFailure(false, true), false)
  assert.equal(maySendSetupFailure(undefined, true), false)
})
