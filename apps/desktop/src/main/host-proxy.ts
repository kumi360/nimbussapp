import { app, ipcMain, type BrowserWindow, type IpcMainInvokeEvent, type WebContents } from 'electron'
import { connect } from 'node:net'
import { join } from 'node:path'
import type { CallError, LocalHost } from '../shared/ipc'
import { noteAnalyticsSetting } from './analytics'
import { dataDir } from './host-controller'

type CallResult = { ok: true; value: unknown } | { ok: false; error: CallError }

/** What tells the person's own chat send from any other caller of this computer's host. */
export interface DesktopOrigin {
  chat: () => BrowserWindow | null
  local: () => LocalHost | null
}

// Loopback HTTP + SSE for the renderer. The host has no CORS (it's a loopback API for local
// apps), so requests leave from the main process.

/** Open streams by `<window>:<id>`: each window's page numbers its streams from 1. */
const streams = new Map<string, AbortController>()

function isLoopback(url: string) {
  try {
    const host = new URL(url).hostname
    return host === '127.0.0.1' || host === 'localhost' || host === '[::1]'
  } catch {
    return false
  }
}

async function call(baseURL: string, token: string, method: string, body: unknown, timeoutMs: number): Promise<unknown> {
  if (!isLoopback(baseURL)) throw { status: 0, message: 'Not a loopback host.' } satisfies CallError
  let res: Response
  try {
    res = await fetch(`${baseURL}/api/${method}`, {
      method: 'POST',
      headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
      body: JSON.stringify(body ?? {}),
      signal: AbortSignal.timeout(timeoutMs),
    })
  } catch {
    throw { status: 0, message: "Can't reach your computer. Is it on and connected to the internet?" } satisfies CallError
  }
  const text = await res.text()
  if (!res.ok) {
    let message = `Host error ${res.status}`
    try {
      message = (JSON.parse(text) as { error?: string }).error ?? message
    // eslint-disable-next-line no-restricted-syntax -- a body that isn't JSON keeps the status as the message
    } catch {}
    throw { status: res.status, message } satisfies CallError
  }
  const value: unknown = text ? JSON.parse(text) : {}
  // The main process keeps the analytics setting for when there's no host (`host_setup_failed`).
  noteAnalyticsSetting(baseURL, method, value)
  return value
}

function close(key: string) {
  const controller = streams.get(key)
  streams.delete(key)
  controller?.abort()
}

/** A crashed page's streams (a page that unloads closes its own, preload/index.ts): left open, they'd feed the reloaded page. */
function closePage(contents: WebContents) {
  const prefix = `${contents.id}:`
  for (const key of streams.keys()) if (key.startsWith(prefix)) close(key)
}

function stream(sender: WebContents, id: string, url: string, token: string) {
  const key = `${sender.id}:${id}`
  const controller = new AbortController()
  streams.set(key, controller)
  // A closed stream sends nothing more: the page that reloaded may have given its id to a new stream.
  const open = () => streams.get(key) === controller
  const send = (channel: string, payload: unknown) => {
    if (open() && !sender.isDestroyed()) sender.send(channel, id, payload)
  }
  void (async () => {
    // Idle timeout, not a total one: the host pings every 15 s, so silence this long means it's gone.
    let idle: NodeJS.Timeout | null = null
    const arm = () => {
      if (idle) clearTimeout(idle)
      idle = setTimeout(() => controller.abort(), 45_000)
    }
    try {
      if (!isLoopback(url)) throw { status: 0, message: 'Not a loopback host.' }
      arm()
      const res = await fetch(url, {
        headers: { Authorization: `Bearer ${token}`, Accept: 'text/event-stream' },
        signal: controller.signal,
      })
      if (res.status !== 200 || !res.body) throw { status: res.status, message: `Host error ${res.status}` }
      const reader = res.body.getReader()
      const decoder = new TextDecoder()
      let buffer = ''
      for (;;) {
        const { value, done } = await reader.read()
        if (done) break
        arm()
        buffer += decoder.decode(value, { stream: true })
        let nl: number
        while ((nl = buffer.indexOf('\n')) >= 0) {
          const line = buffer.slice(0, nl).replace(/\r$/, '')
          buffer = buffer.slice(nl + 1)
          if (line.startsWith('data:')) send('host:stream:data', line.slice(5).trimStart())
        }
      }
      send('host:stream:end', null)
    } catch (error) {
      const e = error as Partial<CallError>
      send('host:stream:end', controller.signal.aborted
        ? { status: 0, message: "Can't reach your computer." }
        : { status: e.status ?? 0, message: e.message ?? "Can't reach your computer." })
    } finally {
      if (idle) clearTimeout(idle)
      if (open()) streams.delete(key)
    }
  })()
}

/**
 * How a call goes to this computer's host. `bearer`: not the person's own act. `send`: a chat message the host takes
 * as the person's own; an older host that sent nothing back gets the bearer retry (the `clientNonce` makes it a
 * no-op). `grant`: allowing computer use on another Mac (Allow once or Always allow on a computer card, or turning a
 * Mac's Always allow on), which the host refuses over a bearer token (`api::bots::check_computer_grant`,
 * `api::remote`), so it's never retried there.
 */
type Signed = 'bearer' | 'send' | 'grant'

/** Which of this computer's host methods `body` asks as the person's own act (`Signed`). */
function signedKind(method: string, body: unknown): Signed {
  const b = body as { clientNonce?: unknown; entryId?: unknown; optionId?: unknown; id?: unknown; on?: unknown } | null
  switch (method) {
    case 'send':
      return typeof b?.clientNonce === 'string' && b.clientNonce !== '' ? 'send' : 'bearer'
    case 'respondPermission':
      return typeof b?.entryId === 'string' && (b.optionId === 'allow' || b.optionId === 'always') ? 'grant' : 'bearer'
    case 'setDeviceAutoApprove':
      return typeof b?.id === 'string' && b.on === true ? 'grant' : 'bearer'
    default:
      return 'bearer'
  }
}

/**
 * A person's act (`signedKind`) from the chat window's own page to this computer's host, in the signed app: the only
 * calls the host may take as the person's own. Dev runs and a debugging port (anything could drive the page) stay on
 * the bearer path.
 */
function personCall(e: IpcMainInvokeEvent, origin: DesktopOrigin, baseURL: string, token: string, method: string, body: unknown): Signed {
  const local = origin.local()
  const trusted = process.platform === 'darwin' && app.isPackaged
    && !app.commandLine.hasSwitch('remote-debugging-port') && !app.commandLine.hasSwitch('remote-debugging-pipe')
    && local !== null && local.baseURL === baseURL && local.token === token
    && e.sender === origin.chat()?.webContents && e.senderFrame === e.sender.mainFrame
  return trusted ? signedKind(method, body) : 'bearer'
}

/**
 * The call over `desktop.sock`, where the host checks this app's signature (`api::desktop_origin`). `null` when the
 * host sent nothing back (no socket, an older host, or this peer refused before reading).
 */
function signedCall(method: string, body: unknown, timeoutMs: number): Promise<CallResult | null> {
  return new Promise((resolve, reject) => {
    const socket = connect(join(dataDir, 'desktop.sock'))
    let reply = ''
    socket.setEncoding('utf8')
    socket.setTimeout(timeoutMs, () => socket.destroy(new Error('timed out')))
    socket.on('connect', () => socket.end(`${JSON.stringify({ method, body })}\n`))
    socket.on('data', (chunk: string) => {
      reply += chunk
    })
    socket.on('end', () => {
      if (!reply) {
        resolve(null)
        return
      }
      try {
        const result = JSON.parse(reply) as CallResult
        if (typeof result.ok !== 'boolean') throw new Error('malformed reply')
        resolve(result)
      } catch (error) {
        reject(error as Error)
      }
    })
    socket.on('error', (error: NodeJS.ErrnoException) =>
      error.syscall === 'connect' && (error.code === 'ENOENT' || error.code === 'ECONNREFUSED') ? resolve(null) : reject(error))
  })
}

export function registerHostProxy(origin: DesktopOrigin) {
  ipcMain.handle('host:call', (e, baseURL: string, token: string, method: string, body: unknown, timeoutMs: number) => {
    const bearer = (): Promise<CallResult> => call(baseURL, token, method, body, timeoutMs).then(
      (value) => ({ ok: true, value }),
      (error: CallError) => ({ ok: false, error }),
    )
    const kind = personCall(e, origin, baseURL, token, method, body)
    if (kind === 'bearer') return bearer()
    if (kind === 'grant') {
      return signedCall(method, body, timeoutMs).then(
        (result): CallResult => result ?? { ok: false, error: { status: 0, message: "Nimbus couldn't reach this computer's host to allow it. Nothing was allowed." } },
        // It may have been taken: the person decides again on what the card shows next.
        (): CallResult => ({ ok: false, error: { status: 0, message: "Can't confirm the answer reached this computer's host." } }),
      )
    }
    return signedCall(method, body, timeoutMs).then(
      (result) => result ?? bearer(),
      // It may have been posted: a retry could race it, so the page's own retry (same nonce) decides.
      (): CallResult => ({ ok: false, error: { status: 0, message: "Can't confirm the message was sent." } }),
    )
  })
  ipcMain.on('host:stream:open', (e, id: string, url: string, token: string) => stream(e.sender, id, url, token))
  ipcMain.on('host:stream:close', (e, id: string) => close(`${e.sender.id}:${id}`))
  app.on('render-process-gone', (_e, contents) => closePage(contents))
}
