import { app, ipcMain } from 'electron'
import { goneValue, type ErrorReport, type GoneDetails } from '../shared/error-report'
import type { HostController } from './host-controller'

/** Not crashes: a helper that exited normally, or was ended from outside (logout, shutdown, an update). */
const ENDED_FROM_OUTSIDE = new Set(['clean-exit', 'killed'])

/**
 * Error telemetry is disabled in Nimbus builds: log locally without sending reports off-device.
 */
export function registerErrorReports(_host: HostController): (report: ErrorReport) => void {
  const send = (_report: ErrorReport) => {}
  process.on('unhandledRejection', (reason) => {
    console.error('Unhandled rejection in the main process:', reason)
  })
  ipcMain.on('app:reportError', () => {})
  const gone = (type: string, details: GoneDetails) => {
    if (!ENDED_FROM_OUTSIDE.has(details.reason)) console.error(`${type}: ${goneValue(details, process.platform)}`)
  }
  app.on('render-process-gone', (_e, _contents, details) => gone('RendererGone', details))
  app.on('child-process-gone', (_e, details) => {
    const softwareRendering = details.type === 'GPU' && details.reason === 'launch-failed'
    if (!softwareRendering) gone(`${details.type}Gone`, { ...details, name: details.serviceName ?? details.name })
  })
  return send
}
