export const HEALTH_PROBE_TIMEOUT_MS = 8_000
export const TUNNEL_STARTUP_TIMEOUT_MS = 30_000
export const HEALTH_POLL_INTERVAL_MS = 250

export interface TunnelHealth {
  computerId?: string
}

const defaultSleep = (ms: number, signal?: AbortSignal) =>
  new Promise<void>((resolve) => {
    if (signal?.aborted) {
      resolve()
      return
    }
    const onAbort = () => {
      clearTimeout(timer)
      resolve()
    }
    const timer = setTimeout(() => {
      signal?.removeEventListener('abort', onAbort)
      resolve()
    }, ms)
    signal?.addEventListener('abort', onAbort, { once: true })
  })

/** Probes `/health` through the local SSH tunnel port, tolerating high-latency links. */
export async function healthOf(
  baseURL: string,
  timeoutMs = HEALTH_PROBE_TIMEOUT_MS,
  signal?: AbortSignal,
): Promise<TunnelHealth | null> {
  try {
    const timeout = AbortSignal.timeout(Math.max(1, timeoutMs))
    const combined = signal ? AbortSignal.any([timeout, signal]) : timeout
    const res = await fetch(`${baseURL}/health`, { signal: combined })
    if (!res.ok) {
      await res.body?.cancel()
      return null
    }
    return (await res.json()) as TunnelHealth
  } catch {
    return null
  }
}

export interface WaitForTunnelHealthOptions {
  baseURL: string
  alive: () => boolean
  cancelled: () => boolean
  signal?: AbortSignal
  deadlineMs?: number
  probeTimeoutMs?: number
  pollIntervalMs?: number
  probe?: (baseURL: string, timeoutMs: number, signal?: AbortSignal) => Promise<TunnelHealth | null>
  now?: () => number
  sleep?: (ms: number, signal?: AbortSignal) => Promise<void>
}

/**
 * Polls `/health` until it responds, the tunnel exits, the attempt is cancelled, or the wall-clock
 * startup deadline expires. Each probe is bounded by the remaining deadline.
 */
export async function waitForTunnelHealth({
  baseURL,
  alive,
  cancelled,
  signal,
  deadlineMs = TUNNEL_STARTUP_TIMEOUT_MS,
  probeTimeoutMs = HEALTH_PROBE_TIMEOUT_MS,
  pollIntervalMs = HEALTH_POLL_INTERVAL_MS,
  probe = healthOf,
  now = Date.now,
  sleep = defaultSleep,
}: WaitForTunnelHealthOptions): Promise<TunnelHealth | null> {
  const deadline = now() + deadlineMs
  while (alive() && !cancelled() && !signal?.aborted) {
    const remaining = deadline - now()
    if (remaining <= 0) break
    const health = await probe(baseURL, Math.min(probeTimeoutMs, remaining), signal)
    if (health) return health
    if (!alive() || cancelled() || signal?.aborted) break
    const waitMs = Math.min(pollIntervalMs, deadline - now())
    if (waitMs <= 0) break
    await sleep(waitMs, signal)
  }
  return null
}
