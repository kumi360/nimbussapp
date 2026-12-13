import assert from 'node:assert/strict'
import { createServer as createHttpServer, type IncomingMessage, type ServerResponse } from 'node:http'
import { createServer as createNetServer } from 'node:net'
import { test } from 'node:test'
import {
  HEALTH_PROBE_TIMEOUT_MS,
  TUNNEL_STARTUP_TIMEOUT_MS,
  healthOf,
  waitForTunnelHealth,
} from '../main/ssh-health.ts'
import { SSH_CONNECT_TIMEOUT_SECONDS } from '../main/ssh-command.ts'

async function withServer(
  handler: (req: IncomingMessage, res: ServerResponse) => void,
  fn: (baseURL: string) => Promise<void>,
) {
  const server = createHttpServer(handler)
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const address = server.address()
  assert.ok(address && typeof address === 'object')
  const baseURL = `http://127.0.0.1:${address.port}`
  try {
    await fn(baseURL)
  } finally {
    server.closeAllConnections()
    await new Promise<void>((resolve) => server.close(() => resolve()))
  }
}

async function unusedPort(): Promise<number> {
  const server = createNetServer()
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const address = server.address()
  assert.ok(address && typeof address === 'object')
  const { port } = address
  await new Promise<void>((resolve) => server.close(() => resolve()))
  return port
}

test('default timeouts tolerate high-latency links while keeping startup bounded', () => {
  assert.ok(HEALTH_PROBE_TIMEOUT_MS >= 5_000 && HEALTH_PROBE_TIMEOUT_MS <= 10_000)
  assert.equal(TUNNEL_STARTUP_TIMEOUT_MS, 45_000)
  assert.ok(TUNNEL_STARTUP_TIMEOUT_MS > SSH_CONNECT_TIMEOUT_SECONDS * 1_000 + HEALTH_PROBE_TIMEOUT_MS)
})

test('slow /health (>1s, simulating high-latency DERP tunnel) succeeds with default probe timeout', async () => {
  await withServer((req, res) => {
    if (req.url !== '/health') {
      res.writeHead(404).end()
      return
    }
    const timer = setTimeout(() => {
      if (res.destroyed) return
      res.writeHead(200, { 'content-type': 'application/json' })
      res.end(JSON.stringify({ computerId: 'mac-mini-derp' }))
    }, 1_600)
    res.on('close', () => clearTimeout(timer))
  }, async (baseURL) => {
    const start = Date.now()
    const health = await waitForTunnelHealth({
      baseURL,
      alive: () => true,
      cancelled: () => false,
    })
    const elapsed = Date.now() - start
    assert.deepEqual(health, { computerId: 'mac-mini-derp' })
    assert.ok(elapsed >= 1_500, `expected slow response (>1.5s), took ${elapsed}ms`)
    assert.ok(elapsed < 5_000, `expected single slow probe to succeed promptly, took ${elapsed}ms`)
  })
})

test('fast local /health succeeds immediately without added delay', async () => {
  await withServer((_req, res) => {
    res.writeHead(200, { 'content-type': 'application/json' })
    res.end(JSON.stringify({ computerId: 'local-fast' }))
  }, async (baseURL) => {
    const start = Date.now()
    const health = await waitForTunnelHealth({
      baseURL,
      alive: () => true,
      cancelled: () => false,
    })
    const elapsed = Date.now() - start
    assert.deepEqual(health, { computerId: 'local-fast' })
    assert.ok(elapsed < 500, `expected fast local check (<500ms), took ${elapsed}ms`)
  })
})

test('never-responding /health aborts within probe timeout and startup deadline', async () => {
  await withServer((_req, _res) => {
    // Intentionally never respond.
  }, async (baseURL) => {
    const probeStart = Date.now()
    const single = await healthOf(baseURL, 250)
    const probeElapsed = Date.now() - probeStart
    assert.equal(single, null)
    assert.ok(probeElapsed < 1_000, `expected single probe abort promptly, took ${probeElapsed}ms`)

    // Remaining deadline (500ms) is smaller than probeTimeoutMs (5000ms), so the probe must be
    // bounded by the remaining startup deadline rather than waiting the full 5s.
    const loopStart = Date.now()
    const waited = await waitForTunnelHealth({
      baseURL,
      alive: () => true,
      cancelled: () => false,
      deadlineMs: 500,
      probeTimeoutMs: 5_000,
      pollIntervalMs: 50,
    })
    const loopElapsed = Date.now() - loopStart
    assert.equal(waited, null)
    assert.ok(loopElapsed >= 450 && loopElapsed < 1_500, `expected bounded deadline exit (~500ms), took ${loopElapsed}ms`)
  })
})

test('connection refused returns null without hanging and fails cleanly at deadline', async () => {
  const port = await unusedPort()
  const baseURL = `http://127.0.0.1:${port}`

  const singleStart = Date.now()
  assert.equal(await healthOf(baseURL, 5_000), null)
  assert.ok(Date.now() - singleStart < 1_000)

  const loopStart = Date.now()
  const waited = await waitForTunnelHealth({
    baseURL,
    alive: () => true,
    cancelled: () => false,
    deadlineMs: 300,
    probeTimeoutMs: 5_000,
    pollIntervalMs: 50,
  })
  const loopElapsed = Date.now() - loopStart
  assert.equal(waited, null)
  assert.ok(loopElapsed < 1_000, `expected refused tunnel to fail near deadline, took ${loopElapsed}ms`)
})

test('non-OK HTTP status returns null and retries until healthy or deadline expires', async () => {
  let requests = 0
  await withServer((_req, res) => {
    requests++
    if (requests < 3) {
      res.writeHead(503, { 'content-type': 'text/plain' })
      res.end('starting')
      return
    }
    res.writeHead(200, { 'content-type': 'application/json' })
    res.end(JSON.stringify({ computerId: 'recovered' }))
  }, async (baseURL) => {
    assert.equal(await healthOf(baseURL), null)
    const health = await waitForTunnelHealth({
      baseURL,
      alive: () => true,
      cancelled: () => false,
      deadlineMs: 2_000,
      pollIntervalMs: 25,
    })
    assert.deepEqual(health, { computerId: 'recovered' })
    assert.equal(requests, 3)
  })

  await withServer((_req, res) => {
    res.writeHead(500)
    res.end('error')
  }, async (baseURL) => {
    const health = await waitForTunnelHealth({
      baseURL,
      alive: () => true,
      cancelled: () => false,
      deadlineMs: 200,
      pollIntervalMs: 40,
    })
    assert.equal(health, null)
  })
})

test('cancellation aborts an in-flight hung probe immediately', async () => {
  await withServer((_req, _res) => {
    // Intentionally never respond.
  }, async (baseURL) => {
    const controller = new AbortController()
    let isCancelled = false
    setTimeout(() => {
      isCancelled = true
      controller.abort()
    }, 150)

    const start = Date.now()
    const health = await waitForTunnelHealth({
      baseURL,
      alive: () => true,
      cancelled: () => isCancelled,
      signal: controller.signal,
      deadlineMs: 10_000,
      probeTimeoutMs: 8_000,
    })
    const elapsed = Date.now() - start
    assert.equal(health, null)
    assert.ok(elapsed < 1_000, `expected immediate abort on cancel, took ${elapsed}ms`)
  })
})

test('exits immediately when tunnel process dies and bounds each probe by remaining wall-clock deadline', async () => {
  let clock = 1_000
  const seenTimeouts: number[] = []
  let isAlive = true

  const deadResult = await waitForTunnelHealth({
    baseURL: 'http://127.0.0.1:1',
    alive: () => isAlive,
    cancelled: () => false,
    deadlineMs: 30_000,
    probeTimeoutMs: 8_000,
    pollIntervalMs: 250,
    now: () => clock,
    sleep: async (ms) => { clock += ms },
    probe: async (_url, timeoutMs) => {
      seenTimeouts.push(timeoutMs)
      clock += 100
      isAlive = false
      return null
    },
  })
  assert.equal(deadResult, null)
  assert.deepEqual(seenTimeouts, [8_000])

  clock = 0
  const deadlineTimeouts: number[] = []
  const timedOutResult = await waitForTunnelHealth({
    baseURL: 'http://127.0.0.1:1',
    alive: () => true,
    cancelled: () => false,
    deadlineMs: 20_000,
    probeTimeoutMs: 8_000,
    pollIntervalMs: 250,
    now: () => clock,
    sleep: async (ms) => { clock += ms },
    probe: async (_url, timeoutMs) => {
      deadlineTimeouts.push(timeoutMs)
      clock += timeoutMs
      return null
    },
  })
  assert.equal(timedOutResult, null)
  // 0 -> 8000 (+250=8250) -> 16250 (+250=16500) -> 3500 remaining -> 20000
  assert.deepEqual(deadlineTimeouts, [8_000, 8_000, 3_500])
})
