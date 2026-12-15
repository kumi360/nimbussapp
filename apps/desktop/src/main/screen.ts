import { spawn, spawnSync, type ChildProcess } from 'node:child_process'
import { existsSync } from 'node:fs'
import { join } from 'node:path'
import { app, ipcMain } from 'electron'
import { dataDir, prefs } from './host-controller'
import { deviceDir, identity, role } from './environment'
import { shouldSyncScreenAgent } from '../shared/computer-access'

// The screen helper (capture, input and the computer driver): on macOS the signed `Helpers/nimbus-screen`
// executable inside Nimbus.app, started by this app so its grants belong to Nimbus. Linux starts its helper
// from the host, so nothing happens here. It runs while either this Mac's own computer access (`localWanted`,
// the saved setting) or a server using this Mac as a device (`nodeWanted`, never saved) wants it.

const packagedMac = process.platform === 'darwin' && app.isPackaged
const executable = join(process.resourcesPath, '..', 'Helpers', 'nimbus-screen')
/** The device role shares the helper's socket with `device-node` in its own home, never the server profile's.
 *  Read at spawn time: the bundler may place this module before `host-controller`'s `dataDir`. */
const helperDir = () => (role === 'device' ? deviceDir : dataDir)
let child: ChildProcess | null = null
let localWanted = false
let nodeWanted = false
let retry: NodeJS.Timeout | undefined

const wanted = () => localWanted || nodeWanted

function start() {
  if (!wanted() || child) return
  // Only a confirmed absent job is safe. Never unload another installation or change its grants.
  const job = `gui/${process.getuid!()}/${identity.screenLabel}`
  const legacy = spawnSync('/bin/launchctl', ['print', job], { stdio: 'ignore', timeout: 2000 })
  if (legacy.status !== 113) throw new Error('Cannot confirm the old Nimbus Screen service has stopped. Computer access is paused.')
  if (!existsSync(executable)) throw new Error('Nimbus computer access is missing.')
  // A private stdin keeps the helper alive only while this app is running.
  const next = spawn(executable, ['--data-dir', helperDir()], { stdio: ['pipe', 'ignore', 'inherit'], env: { PATH: '/usr/bin:/bin' } })
  child = next
  next.on('error', (error) => console.error('Nimbus screen helper', error))
  next.once('close', (code) => {
    if (child !== next) return
    child = null
    if (!wanted() || code === 77) return
    retry = setTimeout(() => {
      try { start() } catch (error) { console.error('Nimbus screen restart', error) }
    }, code === 0 ? 250 : 5000)
  })
}

function stopChild() {
  clearTimeout(retry)
  child?.stdin?.end()
}

/** Runs or stops the helper for the current wants; `restart` replaces a running one (its close starts the next). */
function apply(restart: boolean) {
  if (!wanted()) return stopChild()
  if (restart && child) return stopChild()
  if (!child) start()
}

export function stopScreenAgent() {
  localWanted = false
  nodeWanted = false
  stopChild()
}

/** Before the app is replaced: stops the helper and returns what restarts it if the update is cancelled. */
export function suspendScreenAgent() {
  const resume = { localWanted, nodeWanted }
  stopScreenAgent()
  return () => {
    localWanted = resume.localWanted
    nodeWanted = resume.nodeWanted
    try { apply(false) } catch (error) { console.error('Nimbus screen resume', error) }
  }
}

/** A server uses this Mac (device role): runs the helper without touching the saved local setting. */
export function setNodeScreen(on: boolean) {
  if (!packagedMac) return
  nodeWanted = on
  apply(false)
}

export function setScreenAgent(on: boolean, restart = false) {
  if (!packagedMac) return
  localWanted = on
  apply(restart)
  prefs.set('screenHelperEnabled', on)
  prefs.set('screenHelperStamp', null)
  prefs.set('screenHelperResumeAfterUpdate', false)
}

export function registerScreenIPC() {
  app.on('will-quit', stopScreenAgent)
  ipcMain.handle('screen:state', () => ({
    available: process.platform !== 'darwin' || (packagedMac && existsSync(executable)),
    registered: wanted() && child !== null,
  }))
  ipcMain.handle('screen:setAgent', (_e, on: boolean) => setScreenAgent(on === true, true))
  ipcMain.handle('screen:syncAgent', (_e, enabled: boolean) => {
    if (packagedMac && shouldSyncScreenAgent(enabled, prefs.get('screenHelperEnabled'), prefs.get('screenHelperStamp'), prefs.get('screenHelperResumeAfterUpdate'))) {
      setScreenAgent(true)
    }
  })
}
