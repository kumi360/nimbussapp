import { randomUUID } from 'node:crypto'
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { powerMonitor, type MenuItemConstructorOptions } from 'electron'
import { deviceDir } from '../environment'
import { setNodeScreen, stopScreenAgent } from '../screen'
import type { DeviceAccess } from '../../shared/computer-access'
import type { DevicePrompt } from '../../shared/ipc'
import type { SSHAttachment, SSHState } from '../../shared/ssh'
import {
  AppOutdated, type Binding, type Candidate, CHANGED, EnrollError, label, ManagementProfiles, type PinnedProfile, ServerOutdated, support,
} from './enroll'
import { ServerLink, type LinkState } from './link'
import { DeviceNode } from './node-child'
import { loadServers, markRevoked, saveServers, type ServerRecord } from './servers'

// The device role's computer use (NB-003 A6) inside the normal shell: the shell keeps its chat window, tray and SSH
// computers; this adds `codync-host device-node`, one direct channel per server that may use this Mac, and the opt-in.
// It never starts the local host, a bot, an account or a provider. Its questions are asked in the chat window's own
// dialog, shown without taking focus: no notification, no system alert that activates the app.

/** Servers already offered once (computer IDs): the first Allow is never shown again for them, whatever the answer. */
const askedFile = join(deviceDir, 'device-asked.json')

function readAsked(): Set<string> {
  try {
    const value = JSON.parse(readFileSync(askedFile, 'utf8')) as unknown
    return new Set(Array.isArray(value) ? value.filter((v): v is string => typeof v === 'string') : [])
  } catch {
    return new Set()
  }
}

const describe = (state: LinkState) => {
  switch (state.kind) {
    case 'connecting':
      return 'Connecting…'
    case 'connected':
      return 'Connected'
    case 'offline':
      return 'Offline, trying again'
    case 'removed':
      return state.message
    case 'updateServer':
      return 'Update the Nimbus server'
    case 'updateApp':
      return 'Update Nimbus on this Mac'
    case 'mismatch':
      return 'Update Nimbus here or on the server so they match'
  }
}

/** Which side a version refusal or `/health` hint asks to update, as the server's menu item says. */
type Update = 'updateServer' | 'updateApp'

const UPDATE_SUFFIX: Record<Update, string> = {
  updateServer: ', update Nimbus there first',
  updateApp: ', update Nimbus on this Mac first',
}

/** A `DevicePrompt` before it has a token. */
type Question = DevicePrompt extends infer P ? (P extends DevicePrompt ? Omit<P, 'token'> : never) : never

interface Pending {
  prompt: DevicePrompt
  done: Promise<boolean>
  resolve: (yes: boolean) => void
}

/** One open question per server and kind: asking again (the tray after a first offer) shows the same one. */
const questionKey = (q: Question) => (q.kind === 'notice' ? `notice:${q.title}:${q.message}` : `${q.kind}:${q.computerId}`)

const bindingOf = (profile: PinnedProfile): Binding => ({ profileId: profile.id, computerId: profile.computerId, name: label(profile) })

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error))

const UNREADABLE = "Nimbus couldn't read the servers already connected to this Mac, so it won't change them. Restart Nimbus and try again."

export class DeviceRuntime {
  private node = new DeviceNode()
  private links = new Map<string, ServerLink>()
  private records: ServerRecord[] = []
  /** The saved list couldn't be read: writing `records` now would erase it, so nothing is written. */
  private unreadable = false
  /** False until the saved list was read (or found unreadable): no offer, menu action or Allow before that. */
  private loaded = false
  /** Every write of the saved list, one at a time (see `persist`). */
  private writes: Promise<unknown> = Promise.resolve()
  /** `stop()` ran: a pairing is no longer saved (its link is closed and never dials). */
  private stopped = false
  private asked = readAsked()
  /** The tunnel each not-yet-asked server was last checked on: one check per attachment, again only after it
   *  re-attaches (as it does when the server restarts on an update). */
  private checked = new Map<string, SSHAttachment>()
  /** Servers (computer IDs) on another protocol, by the side to update: the menu says so until a newer attachment's
   *  `/health` finds them matching. */
  private updates = new Map<string, Update>()
  /** The server being enrolled (any of its pinned profiles), so its menu items show progress and it can't start twice. */
  private enrolling: Binding | null = null
  private screenProblem: string | null = null
  /** Questions for the chat window, oldest first; the window shows the first. */
  private pending: Pending[] = []

  /** `showPrompt` puts the chat window up without focus and tells it a question is open. */
  constructor(private profiles: ManagementProfiles, private changed: () => void, private showPrompt: () => void) {}

  async start() {
    try {
      this.records = await loadServers()
    } catch (error) {
      this.unreadable = true
      console.error('device: could not read the connected servers', error)
    }
    this.node.on('ready', (ready) => {
      for (const link of this.links.values()) {
        link.buildKnown()
        link.sendReady(ready)
      }
      this.changed()
    })
    this.node.on('reply', (reply) => this.links.get(reply.server)?.sendReply(reply))
    for (const record of this.records) this.addLink(record)
    this.syncRuntime()
    // Servers that attached while the list was read are offered now, once, from the latest SSH state.
    this.loaded = true
    for (const candidate of this.profiles.connected()) this.offerOnce(candidate)
    this.changed()
    // Sleep drops sockets quietly: every link dials again on wake. Unlock and fast user switching only hurry links
    // that are down, so a working link (and the step it runs) isn't cut.
    powerMonitor.on('resume', () => {
      for (const link of this.links.values()) link.redial()
    })
    const hurry = () => {
      for (const link of this.links.values()) if (link.state.kind !== 'connected') link.redial()
    }
    powerMonitor.on('unlock-screen', hurry)
    powerMonitor.on('user-did-become-active', hurry)
  }

  stop() {
    this.stopped = true
    for (const link of this.links.values()) link.close()
    this.node.stop()
    stopScreenAgent()
  }

  /** Every SSH state: a pinned management server that just attached is offered once (no focus taken). */
  sshChanged(state: SSHState) {
    this.profiles.changed(state)
    for (const candidate of this.profiles.connected(state)) this.offerOnce(candidate)
    this.changed()
  }

  // MARK: questions

  /** The question the chat window shows now, if any. */
  prompt(): DevicePrompt | null {
    return this.pending[0]?.prompt ?? null
  }

  /** The chat window's answer: it counts only for the question shown, by its token. */
  answer(token: string, yes: boolean) {
    const first = this.pending[0]
    if (first?.prompt.token !== token) return
    this.pending.shift()
    first.resolve(yes)
    if (this.pending.length > 0) this.showPrompt()
  }

  private ask(question: Question): Promise<boolean> {
    const key = questionKey(question)
    let open = this.pending.find((p) => questionKey(p.prompt) === key)
    if (!open) {
      let resolve: (yes: boolean) => void = () => undefined
      const done = new Promise<boolean>((r) => (resolve = r))
      open = { prompt: { ...question, token: randomUUID() }, done, resolve }
      this.pending.push(open)
    }
    this.showPrompt()
    return open.done
  }

  private notice(title: string, message: string) {
    void this.ask({ kind: 'notice', title, message })
  }

  /** This Mac's computer access for the chat window, from the same state as the menu: ready only while a server may
   *  use it and `device-node` reports the helper linked with its permissions granted. */
  access(): DeviceAccess {
    if (!this.loaded) return { ready: false, reason: 'Reading the servers connected to this Mac…' }
    if (this.unreadable) return { ready: false, reason: "Couldn't read the servers connected to this Mac. Restart Nimbus." }
    if (this.records.length === 0) return { ready: false, reason: 'No server uses this Mac yet. Allow one from the Nimbus menu.' }
    if (this.screenProblem) return { ready: false, reason: this.screenProblem }
    const ready = this.node.ready
    return ready.ready ? { ready: true, reason: null } : { ready: false, reason: ready.reason ?? 'Not ready for servers yet.' }
  }

  // MARK: menu

  items(): MenuItemConstructorOptions[] {
    const items: MenuItemConstructorOptions[] = []
    if (!this.loaded) return [{ label: 'Reading the servers connected to this Mac…', enabled: false }]
    if (this.unreadable) items.push({ label: "Couldn't read the servers connected to this Mac. Restart Nimbus.", enabled: false })
    if (this.records.length > 0) {
      const ready = this.node.ready
      items.push({ label: ready.ready ? 'Ready for servers' : (ready.reason ?? 'Not ready'), enabled: false })
    }
    if (this.screenProblem) items.push({ label: this.screenProblem, enabled: false })
    for (const record of this.records) {
      const state = this.links.get(record.computerId)?.state ?? { kind: 'offline' as const }
      items.push({
        label: `${record.name} is using this Mac`,
        submenu: [
          { label: describe(state), enabled: false },
          { label: `Server ID ${record.computerId}`, enabled: false },
          { type: 'separator' },
          { label: 'Disconnect…', click: () => void this.disconnect(record) },
        ],
      })
    }
    const enrolled = new Set(this.records.map((r) => r.computerId))
    const candidates = this.profiles.pinned.filter((p) => !enrolled.has(p.computerId))
    items.push({
      label: 'Let a server use this Mac',
      submenu: candidates.length === 0
        ? [{ label: 'No other servers. Connect one in Settings first.', enabled: false }]
        : candidates.map((p) => {
            const binding = bindingOf(p)
            const side = this.updates.get(p.computerId)
            const update = side ? UPDATE_SUFFIX[side] : ''
            return this.enrolling?.computerId === p.computerId
              ? { label: `${binding.name} (connecting…)`, enabled: false }
              : { label: `${binding.name} (${binding.computerId})${update}…`, enabled: this.enrolling === null, click: () => void this.allow(binding) }
          }),
    })
    return items
  }

  // MARK: servers

  private addLink(record: ServerRecord) {
    this.links.get(record.computerId)?.close()
    const link = new ServerLink(record, {
      toNode: (command) => this.node.send(command),
      paired: (paired) => this.paired(paired),
      changed: this.changed,
      ready: () => this.node.ready,
    })
    this.links.set(record.computerId, link)
    link.start()
  }

  /** Saved-list writes run one at a time, each writing `records` as they are when it runs: an older list never lands
   *  after a newer one, so a Disconnect can't be undone by an enrollment or a pairing that was saving meanwhile. */
  private queue(write: () => Promise<void>): Promise<void> {
    const run = this.writes.then(write)
    // The caller handles this write's failure through `run`; the chain only orders the next one after it.
    this.writes = run.catch(() => undefined)
    return run
  }

  private persist(): Promise<void> {
    return this.queue(() => this.save())
  }

  private save(): Promise<void> {
    return this.unreadable ? Promise.reject(new Error(UNREADABLE)) : saveServers(this.records)
  }

  /** Saves a paired grant with its spent code cleared; true only once that is on disk and the grant is still held
   *  (the link dials only then). Nothing is written once Nimbus is stopping or the grant was disconnected. */
  private async paired(record: ServerRecord): Promise<boolean> {
    const held = () => !this.stopped && this.records.some((r) => r.computerId === record.computerId && r.seed === record.seed)
    if (!held()) return false
    const prior = this.records.find((r) => r.computerId === record.computerId)
    this.records = this.records.map((r) => (r.computerId === record.computerId ? record : r))
    try {
      await this.queue(() => (held() ? this.save() : Promise.reject(new Error('stopped or disconnected before saving'))))
      return held()
    } catch (error) {
      // Fails closed: the spent code stays as saved (the next start finds it expired) and no other grant changes.
      this.records = this.records.map((r) => (r === record && prior ? prior : r))
      console.error('device: could not save the paired server', error)
      return false
    }
  }

  /** `device-node` and the screen helper run only while some server may use this Mac. Launch at login is the
   *  user's own setting and is never changed here. */
  private syncRuntime() {
    const any = this.links.size > 0
    if (any) this.node.start()
    else this.node.stop()
    try {
      setNodeScreen(any)
      this.screenProblem = null
    } catch (error) {
      this.screenProblem = error instanceof Error ? error.message : String(error)
    }
    this.changed()
  }

  /** The first Allow for a pinned server, once, when it first attaches: asked in the chat window, focus untouched.
   *  Never before the saved list was read or while it is unreadable, and only when the tunnel's `/health` says the
   *  server can enroll this Mac (no request to it), so a server on another version or in an account doesn't use it up. */
  private offerOnce({ profile, attachment }: Candidate) {
    const id = profile.computerId
    if (!this.loaded || this.checked.get(id) === attachment) return
    this.checked.set(id, attachment)
    const hint = support(attachment)
    if (hint === 'updateServer' || hint === 'updateApp') this.updates.set(id, hint)
    else this.updates.delete(id)
    if (hint !== 'ready' || this.unreadable || !this.unasked(id)) return
    void this.allow(bindingOf(profile))
  }

  /** True while the server is enrolling or holds a grant. */
  private held(id: string) {
    return this.enrolling?.computerId === id || this.records.some((r) => r.computerId === id)
  }

  /** False once the server was asked (either way) or holds a grant. */
  private unasked(id: string) {
    return !this.asked.has(id) && !this.records.some((r) => r.computerId === id)
  }

  private remember(id: string) {
    this.asked.add(id)
    this.saveAsked()
  }

  private forget(id: string) {
    if (this.asked.delete(id)) this.saveAsked()
  }

  private saveAsked() {
    try {
      writeFileSync(askedFile, JSON.stringify([...this.asked]), { mode: 0o600 })
    } catch (error) {
      console.error('device: could not save the servers already offered', error)
    }
  }

  /** The local opt-in. Its answer is the only thing that stores a grant, and only for the server it named. Asking
   *  counts as the server's one offer whichever path asks, so its tunnel attaching meanwhile (the menu's own Connect)
   *  never asks again, and a No is never asked again. */
  private async allow(binding: Binding) {
    const failed = `Nimbus couldn't connect ${binding.name} to this Mac.`
    // A menu closure kept from before the saved list was read: nothing to compare with yet.
    if (!this.loaded) return
    if (this.unreadable) return this.notice(failed, UNREADABLE)
    // A menu closure kept from before (or a second profile pinning the same computer) never asks again while that
    // computer is enrolling or holds a grant.
    if (this.held(binding.computerId)) return
    this.remember(binding.computerId)
    const yes = await this.ask({ kind: 'allow', name: binding.name, computerId: binding.computerId })
    // One shared question answers every path that asked it: only the first goes on.
    if (!yes || this.held(binding.computerId)) return
    if (this.enrolling) return this.notice(failed, 'Another server is connecting. Try again from the Nimbus menu.')
    this.enrolling = binding
    this.changed()
    try {
      await this.grant(await this.profiles.offer(binding), binding)
    } catch (error) {
      // A server on another version: the menu names the side to update, and once both match (its tunnel re-attaches
      // or this app restarts updated) it's asked once more. The refusal never counts as its one offer.
      if (error instanceof ServerOutdated || error instanceof AppOutdated) {
        this.updates.set(binding.computerId, error instanceof AppOutdated ? 'updateApp' : 'updateServer')
        this.forget(binding.computerId)
      }
      this.notice(failed, errorText(error))
    } finally {
      this.enrolling = null
      this.changed()
    }
  }

  /** Saves the allowed server's key, then dials it: saved before it dials (a key not sealed in the keychain is never
   *  used), and only while the profile still pins what the person allowed. */
  private async grant(record: ServerRecord, binding: Binding) {
    if (!this.profiles.bound(binding)) throw new EnrollError(CHANGED)
    if (this.records.some((r) => r.computerId === record.computerId)) return
    this.records = [...this.records, record]
    try {
      await this.persist()
    } catch (error) {
      await this.drop(record)
      throw error
    }
    // Disconnected while saving: it never dials.
    if (!this.records.some((r) => r.seed === record.seed)) return
    if (!this.profiles.bound(binding)) {
      await this.drop(record)
      throw new EnrollError(CHANGED)
    }
    this.addLink(record)
    this.syncRuntime()
  }

  /** Removes one grant, here at once and then on disk; no other server's record is touched. When the saved list can't
   *  be rewritten, a marker revokes just this key so it doesn't come back after a restart. False if neither could be
   *  written (it stays gone until Nimbus restarts). */
  private async drop(record: ServerRecord): Promise<boolean> {
    this.records = this.records.filter((r) => r.computerId !== record.computerId)
    try {
      await this.persist()
      return true
    } catch (error) {
      console.error('device: could not save a removed server', error)
    }
    try {
      await this.queue(() => markRevoked(record))
      return true
    } catch (error) {
      console.error('device: could not mark a removed server as revoked', error)
      return false
    }
  }

  /** Disconnect: this Mac stops at once and revokes the key on disk, even offline; the server is asked to forget
   *  this Mac if it can be reached. */
  private async disconnect(record: ServerRecord) {
    if (!this.loaded) return
    const yes = await this.ask({ kind: 'disconnect', name: record.name, computerId: record.computerId })
    if (!yes || !this.records.some((r) => r.computerId === record.computerId)) return
    const link = this.links.get(record.computerId)
    this.links.delete(record.computerId)
    const saved = this.drop(record)
    this.syncRuntime()
    if (link) {
      await link.forget()
      link.close()
    }
    if (!(await saved)) {
      this.notice(
        `Nimbus couldn't save that ${record.name} is disconnected.`,
        `${record.name} can't use this Mac now, but it may come back after Nimbus restarts. If it does, disconnect it again.`,
      )
    }
  }
}
