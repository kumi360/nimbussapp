import { app } from 'electron'
import { appHeader } from '../../shared/compat'
import { signatureHeader, type Identity } from '../cloud'
import type { Socket } from './relay-channel.ts'

/**
 * `GET {url}` as a relay WebSocket (remote-relay.md §7.1), signed with the device key (`Codync-Sig`). Logs each close
 * but a normal one, unless `logClose` is off: a run that must never print a relay's text (its close reason).
 */
export function dialRelay(url: URL, id: Identity, computerId: string, logClose = true): Socket {
  const target = new URL(url)
  const headers = { 'Codync-Sig': signatureHeader(id, 'GET', target, Buffer.alloc(0)), 'Codync-App': appHeader(app.getVersion()) }
  target.protocol = target.protocol === 'http:' ? 'ws:' : 'wss:'
  // Node's WebSocket (undici) takes request headers in its init object.
  const socket = new WebSocket(target, { headers } as unknown as string[])
  if (logClose) socket.addEventListener('close', (e) => e.code !== 1000 && console.warn(`relay channel to ${computerId} closed (${e.code} ${e.reason})`))
  return socket as unknown as Socket
}
