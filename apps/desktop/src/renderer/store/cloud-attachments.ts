import { useEffect } from 'react'
import type { Computer } from '@shared/models'
import { ChannelTransport } from '../client/host-client'
import { account } from './account'
import type { AppModel } from './app-model'
import { BotStore } from './bot-store'
import type { CloudComputer } from './cloud'

/**
 * The account's Codync Cloud computer, used from this app like the iPhone does: asked for access once per launch
 * (it approves this account's devices by itself), then attached as a store over the relay's encrypted channel,
 * and detached when it leaves the account. Its channel stays open only while someone looks at the window, so the
 * computer can sleep. Call once, from ChatWindow.
 */
export function useCloudAttachments(app: AppModel) {
  useEffect(() => {
    const attached = new Map<string, BotStore>()
    const asked = new Set<string>()
    let attended = false
    let offline = new Set<string>()

    const ask = (c: CloudComputer) => {
      if (asked.has(c.computerId)) return
      asked.add(c.computerId)
      void window.codync.cloud.requestAccess(c.computerId).then((res) => {
        if (!res.ok) console.warn('Codync Cloud access:', res.error.message ?? res.error.code)
        void app.cloud.refresh(true)
      })
    }

    const attach = (c: CloudComputer) => {
      const cached = app.computers.find((x) => x.id === c.computerId)
      const computer: Computer = {
        id: c.computerId,
        name: c.name,
        signKey: c.signKey,
        boxKey: c.boxKey ?? null,
        urls: [],
        cloud: account.cloudURL,
        device: c.device ?? cached?.device ?? null,
        color: cached?.color ?? null,
      }
      const store = new BotStore(computer, false, () => new ChannelTransport(c.computerId, c.signKey))
      store.setCloudHosting(c.cloud ?? null)
      if (!attended) store.pause()
      app.attach(computer, store)
      attached.set(c.computerId, store)
    }

    const sync = () => {
      const live = new Map<string, CloudComputer>()
      for (const c of app.cloud.computers) {
        if (!c.cloud) continue
        if (c.access === 'granted') live.set(c.computerId, c)
        else if (c.access === 'none') ask(c)
      }
      for (const [id, c] of live) {
        const store = attached.get(id)
        if (store && store.computer.signKey === c.signKey && app.store(id) === store) store.setCloudHosting(c.cloud ?? null)
        else attach(c)
      }
      for (const [id, store] of attached) {
        if (live.has(id)) continue
        attached.delete(id)
        if (app.store(id) === store) app.detach(id)
      }
      // Gone offline: the account's list says whether it's asleep (it wakes when this app connects) or off.
      const now = new Set([...attached].filter(([, s]) => s.connection.kind === 'computerOffline').map(([id]) => id))
      if ([...now].some((id) => !offline.has(id))) void app.cloud.refresh(true)
      offline = now
    }

    const setAttended = (on: boolean) => {
      if (on === attended) return
      attended = on
      for (const store of attached.values()) {
        if (on) store.resume()
        else store.pause()
      }
      if (on) void app.cloud.refresh(true)
    }

    sync()
    const offCloud = app.cloud.subscribe(sync)
    const offApp = app.subscribe(sync)
    const offAttended = window.codync.app.onAttended(setAttended)
    void window.codync.app.attended().then(setAttended)
    return () => {
      offCloud()
      offApp()
      offAttended()
      for (const [id, store] of attached) if (app.store(id) === store) app.detach(id)
    }
  }, [app])
}

/**
 * The relay servers this Mac keeps (`--relay-pair --keep`, docs/plans/nimbus-nb007-persistent-tester1.md), attached once as
 * stores over the same encrypted channel, beside the computers it already shows. They need no account. Like the account's
 * computer, a channel stays open only while someone looks at the window. Call once, from ChatWindow.
 */
export function useRelayServerAttachments(app: AppModel) {
  useEffect(() => {
    const attached = new Map<string, BotStore>()
    let attended = false
    let live = true
    const attach = () => window.codync.channel.relayServers().then((servers) => {
      if (!live) return
      for (const s of servers) {
        if (attached.has(s.computerId)) continue
        const computer: Computer = { id: s.computerId, name: s.name, signKey: s.signKey, boxKey: null, urls: [], color: null, device: null }
        const store = new BotStore(computer, false, () => new ChannelTransport(s.computerId, s.signKey))
        if (!attended) store.pause()
        app.attach(computer, store)
        attached.set(s.computerId, store)
      }
    })
    void attach()
    // The owner's Google sign-in verified a saved server: attach it if the window didn't have it yet, then open its lead
    // bot (or its first) as the window's selection, as soon as its roster is there.
    const stopWaiting = new Set<() => void>()
    const open = (store: BotStore, computerId: string) => {
      const bot = store.roster.find((b) => b.lead) ?? store.roster[0]
      if (bot) app.select({ computerId, botId: bot.id })
      return !!bot
    }
    const offSelected = window.codync.channel.onRelaySelected((computerId) => void attach().then(() => {
      const store = attached.get(computerId)
      if (!live || !store || open(store, computerId)) return
      const stop = store.subscribe(() => {
        if (!open(store, computerId)) return
        stop()
        stopWaiting.delete(stop)
      })
      stopWaiting.add(stop)
    }))
    const setAttended = (on: boolean) => {
      attended = on
      for (const store of attached.values()) {
        if (on) store.resume()
        else store.pause()
      }
    }
    const offAttended = window.codync.app.onAttended(setAttended)
    void window.codync.app.attended().then(setAttended)
    return () => {
      live = false
      offSelected()
      for (const stop of stopWaiting) stop()
      offAttended()
      for (const [id, store] of attached) if (app.store(id) === store) app.detach(id)
    }
  }, [app])
}
