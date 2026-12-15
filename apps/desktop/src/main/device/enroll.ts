import { hostname } from 'node:os'
import type { SSHComputers } from '../ssh'
import type { SSHAttachment, SSHProfile, SSHState } from '../../shared/ssh'
import { PROTOCOL } from './link'
import { newSeed, publicKey, type ServerRecord } from './servers'

// Enrollment (NB-003 B10): only over an SSH management profile this Mac already pinned (its known_hosts entry and
// computer ID), through the app's one `SSHComputers`. The tunnel it uses is the same one the chats use, and it stays
// attached afterwards. The server answers `deviceOffer` (`host/src/api/remote.rs`) with a one-time code bound to this
// Mac's new per-server key; the direct channel spends it. Nothing here trusts a new host key.

const ATTACH_TIMEOUT = 60_000
const OFFER_TIMEOUT = 15_000

export class EnrollError extends Error {}

export type PinnedProfile = SSHProfile & { computerId: string }

/** A pinned management server with its live tunnel: what the local opt-in names (name and real computer ID). */
export interface Candidate {
  profile: PinnedProfile
  attachment: SSHAttachment
}

/** The pinned name the opt-in shows and binds (the profile's own, never what a server says it is). */
export const label = (p: SSHProfile) => p.name || p.host

/** What the person allowed: the offer and the saved grant must still match it exactly, or nothing is granted. */
export interface Binding {
  profileId: string
  computerId: string
  name: string
}

export const CHANGED ="This server's identity changed. Ask the owner to check it."

/** This Mac's management profiles, read from the shared SSH manager; never a second store or tunnel. */
export class ManagementProfiles {
  private waiters = new Set<(state: SSHState) => void>()

  constructor(private ssh: SSHComputers) {}

  /** The shell forwards every SSH state here (`registerSSH`'s `changed`). */
  changed(state: SSHState) {
    for (const waiter of [...this.waiters]) waiter(state)
  }

  /** Only profiles that already connected once and pinned the server's computer ID can enroll. */
  get pinned(): PinnedProfile[] {
    return this.ssh.profiles.filter((p): p is PinnedProfile => typeof p.computerId === 'string')
  }

  /** Pinned profiles attached right now to the very computer they pinned. */
  connected(state: SSHState = this.ssh.state): Candidate[] {
    return this.pinned.flatMap((profile) => {
      const attachment = state.attachments.find((a) => a.profileId === profile.id)
      return attachment && attachment.computer.id === profile.computerId ? [{ profile, attachment }] : []
    })
  }

  /** The pinned profile exactly as the person allowed it, or null once it was removed, re-pinned or renamed. */
  bound(binding: Binding): PinnedProfile | null {
    const profile = this.pinned.find((p) => p.id === binding.profileId)
    return profile && profile.computerId === binding.computerId && label(profile) === binding.name ? profile : null
  }

  /** Asks the server (over the attached tunnel, connecting it first if it isn't) for an offer for a new key, for the
   *  allowed server only: the binding is checked before any request and again on the answer. The tunnel is left as it
   *  is: chats keep using it. */
  async offer(binding: Binding): Promise<ServerRecord> {
    const profile = this.bound(binding)
    if (!profile) throw new EnrollError(CHANGED)
    const attachment = await this.attach(profile)
    if (attachment.computer.id !== binding.computerId || !this.bound(binding)) throw new EnrollError(CHANGED)
    const seed = newSeed()
    const answer = await offerCall(attachment, { computerId: binding.computerId, deviceKey: publicKey({ seed }), name: macName() })
    if (answer.signKey !== attachment.computer.signKey || !this.bound(binding)) throw new EnrollError(CHANGED)
    if (answer.code === null) throw new EnrollError('The server already knows this key. Disconnect it there, then try again.')
    return { computerId: binding.computerId, signKey: answer.signKey, name: binding.name, profileId: binding.profileId, seed, urls: answer.urls, code: answer.code }
  }

  private attach(profile: PinnedProfile): Promise<SSHAttachment> {
    const now = this.connected().find((c) => c.profile.id === profile.id)
    if (now) return Promise.resolve(now.attachment)
    return new Promise((resolve, reject) => {
      const done = (result: { attachment: SSHAttachment } | { error: string }) => {
        clearTimeout(timer)
        this.waiters.delete(check)
        if ('attachment' in result) resolve(result.attachment)
        else reject(new EnrollError(result.error))
      }
      const check = (state: SSHState) => {
        const attachment = state.attachments.find((a) => a.profileId === profile.id)
        if (attachment) {
          // The pinned computer only: a different one behind the same address is never offered this Mac's key.
          if (attachment.computer.id !== profile.computerId) return done({ error: CHANGED })
          return done({ attachment })
        }
        const status = state.status[profile.id]
        if (status?.kind === 'confirmHostKey') return done({ error: "This server's SSH key changed, so Nimbus didn't connect. Ask the owner to check it." })
        if (status?.kind === 'failed') return done({ error: `Nimbus couldn't reach ${label(profile)} over SSH.` })
        if (status?.kind === 'notInstalled') return done({ error: `Nimbus isn't installed on ${label(profile)}.` })
      }
      const timer = setTimeout(() => done({ error: `Nimbus couldn't reach ${label(profile)} over SSH.` }), ATTACH_TIMEOUT)
      this.waiters.add(check)
      // The user's own Connect for that profile: it then stays attached like any other.
      this.ssh.reconnect(profile.id)
    })
  }
}

const macName = () => (hostname().replace(/\.local$/, '') || 'Mac').slice(0, 100)

/** `deviceOffer`'s answer: `code`/`expiresAt` only when the key isn't enrolled yet (else `enrolled: true`). */
interface Offer {
  computerId: string
  signKey: string
  name: string
  urls: string[]
  code: string | null
}

/** The server predates `deviceOffer`: it has to be updated before it can use this Mac. */
export class ServerOutdated extends EnrollError {
  constructor() {
    super('Update the Nimbus server, then connect this Mac again.')
  }
}

/** The server is newer than this app: this Mac's Nimbus has to be updated first. */
export class AppOutdated extends EnrollError {
  constructor() {
    super('Update Nimbus on this Mac, then connect this server again.')
  }
}

/** What an attached server's loopback `/health` says about enrolling this Mac (`SSHAttachment.nodeProtocol`), with no
 *  request of its own: only the one automatic Allow and the menu use it. `offerCall` decides on the real answer. */
export type Support = 'ready' | 'updateServer' | 'updateApp' | 'account'

export function support({ nodeProtocol }: SSHAttachment): Support {
  if (nodeProtocol === null) return 'account'
  if (nodeProtocol === undefined || nodeProtocol < PROTOCOL) return 'updateServer'
  return nodeProtocol > PROTOCOL ? 'updateApp' : 'ready'
}

const isStrings =(v: unknown): v is string[] => Array.isArray(v) && v.every((u) => typeof u === 'string')

const onThisMac = (attachment: SSHAttachment) => new URL(attachment.baseURL).hostname === '127.0.0.1'

async function offerCall(attachment: SSHAttachment, body: { computerId: string; deviceKey: string; name: string }): Promise<Offer> {
  if (!onThisMac(attachment)) throw new EnrollError('The SSH tunnel is not on this Mac.')
  let res: Response
  try {
    res = await fetch(`${attachment.baseURL}/api/deviceOffer`, {
      method: 'POST',
      headers: { Authorization: `Bearer ${attachment.token}`, 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(OFFER_TIMEOUT),
    })
  } catch {
    throw new EnrollError("The server didn't answer. Try again.")
  }
  // An older server has no `deviceOffer` (404 "unknown method", whatever the body): it needs updating first.
  if (res.status === 404) throw new ServerOutdated()
  let value: {
    computerId?: unknown; protocol?: unknown; signKey?: unknown; name?: unknown; urls?: unknown; code?: unknown; enrolled?: unknown; error?: unknown
  }
  try {
    value = (await res.json()) as typeof value
  } catch {
    throw new EnrollError("The server's answer couldn't be read.")
  }
  // The server's own reason (in an account, a different server, a bad key or name).
  if (!res.ok) throw new EnrollError(typeof value.error === 'string' ? value.error : `The server refused this Mac (${res.status}).`)
  if (value.computerId !== body.computerId) throw new EnrollError(CHANGED)
  // The channel's `link.ts` `PROTOCOL`, checked before anything is saved or paired: a server without it (protocol 1
  // never sent one) or with an older one needs updating; a newer one needs this Mac updated.
  if (value.protocol !== PROTOCOL) {
    throw typeof value.protocol === 'number' && value.protocol > PROTOCOL ? new AppOutdated() : new ServerOutdated()
  }
  const code = typeof value.code === 'string' ? value.code : null
  if (typeof value.signKey !== 'string' || typeof value.name !== 'string' || !isStrings(value.urls) || (code === null && value.enrolled !== true)) {
    throw new EnrollError("The server's answer couldn't be read.")
  }
  if (value.urls.length === 0) throw new EnrollError('The server has no address this Mac can reach. Ask the owner to check its network.')
  return { computerId: value.computerId, signKey: value.signKey, name: value.name, urls: value.urls, code }
}
