import { spawn, type ChildProcess } from 'node:child_process'
import { EventEmitter } from 'node:events'
import { homedir } from 'node:os'
import { join } from 'node:path'
import { app } from 'electron'
import { deviceDir } from '../environment'

// `codync-host device-node`: this Mac's only host process in the device role (NB-003 A6, C15). Its stdin and stdout
// are a private pipe of newline-delimited JSON that only this app holds; stdin EOF ends it.

/** What `DeviceNode` reports when it isn't running: never ready, with no generation a server could reuse. */
export interface NodeReady {
  ready: boolean
  reason?: string
  build: string
  generation: string
}

/** A step or cancel from one server, tagged with that server's stable ID. */
export type NodeCommand =
  | { type: 'step'; server: string; id: string; turn: string; tool: string; args: unknown; timeoutMs: number }
  | { type: 'nodeCancel'; server: string; turn: string }

/** `nodeStopped` or `nodeResult` for one server, with `type` and `server` already removed. */
export interface NodeReply {
  method: 'nodeStopped' | 'nodeResult'
  server: string
  body: Record<string, unknown>
}

/** One reply line past this is a broken child (results are capped at 4 MiB on the server). */
const MAX_LINE = 8 * 1024 * 1024
const RESTART_MS = 2000
const STARTING: NodeReady = { ready: false, reason: 'Nimbus on this Mac is starting.', build: '', generation: '' }

function binary() {
  if (app.isPackaged) return join(process.resourcesPath, 'codync-host')
  return process.env.CODYNC_HOST_BIN ?? join(__dirname, '../../build/native/codync-host')
}

const text = (value: unknown) => (typeof value === 'string' ? value : null)

export class DeviceNode extends EventEmitter<{ ready: [NodeReady]; reply: [NodeReply] }> {
  /** The last readiness the child pushed; `STARTING` while it's down. */
  ready: NodeReady = STARTING
  private child: ChildProcess | null = null
  private wanted = false
  private retry: NodeJS.Timeout | undefined
  private buffer = ''

  start() {
    this.wanted = true
    if (this.child) return
    const child = spawn(binary(), ['device-node'], {
      // Only what it needs: its own home for data and the role marker, never the server profile's.
      env: { PATH: '/usr/bin:/bin', HOME: homedir(), CODYNC_HOME: deviceDir },
      stdio: ['pipe', 'pipe', 'inherit'],
    })
    this.child = child
    this.buffer = ''
    child.on('error', (error) => console.error('device-node', error))
    child.stdout?.setEncoding('utf8')
    child.stdout?.on('data', (chunk: string) => this.read(child, chunk))
    child.once('close', (code) => {
      if (this.child !== child) return
      this.child = null
      this.setReady(STARTING)
      if (!this.wanted) return
      console.warn(`device-node exited (${code ?? 'signal'}); restarting`)
      this.retry = setTimeout(() => this.start(), RESTART_MS)
    })
  }

  stop() {
    this.wanted = false
    clearTimeout(this.retry)
    this.child?.stdin?.end()
  }

  /** Hands a step or cancel to the child; false when it isn't running (the caller answers the server). */
  send(command: NodeCommand): boolean {
    const stdin = this.child?.stdin
    if (!stdin || stdin.destroyed) return false
    stdin.write(`${JSON.stringify(command)}\n`)
    return true
  }

  private read(child: ChildProcess, chunk: string) {
    if (this.child !== child) return
    this.buffer += chunk
    if (this.buffer.length > MAX_LINE) {
      console.error('device-node: a reply line is too long; restarting it')
      this.buffer = ''
      child.kill()
      return
    }
    let newline = this.buffer.indexOf('\n')
    while (newline >= 0) {
      const line = this.buffer.slice(0, newline)
      this.buffer = this.buffer.slice(newline + 1)
      if (line.trim()) this.line(line)
      newline = this.buffer.indexOf('\n')
    }
  }

  private line(line: string) {
    let message: Record<string, unknown>
    try {
      message = JSON.parse(line) as Record<string, unknown>
    } catch {
      console.warn('device-node: a line that is not JSON')
      return
    }
    const { type, server, ...body } = message
    if (type === 'nodeReady') {
      return this.setReady({
        ready: body.ready === true,
        ...(text(body.reason) ? { reason: text(body.reason)! } : {}),
        build: text(body.build) ?? '',
        generation: text(body.generation) ?? '',
      })
    }
    const target = text(server)
    if ((type === 'nodeStopped' || type === 'nodeResult') && target) this.emit('reply', { method: type, server: target, body })
  }

  private setReady(ready: NodeReady) {
    this.ready = ready
    this.emit('ready', ready)
  }
}
