import type { ScreenState } from './models'

export interface ScreenAgentState {
  available: boolean
  registered: boolean
}

export type ComputerPermission = 'capture' | 'input' | 'portal'
export type ComputerAccessStep = 'host' | 'unavailable' | 'enable' | 'helper' | ComputerPermission | 'ready'
/** A page of the desktop's computer access setup. */
export type AccessPage = 'helper' | 'capture' | 'input' | 'portal' | 'control' | 'star'

/** Explicit opt-in survives restart, including the old app's update marker. */
export function shouldSyncScreenAgent(enabled: boolean, choice: unknown, stamp: unknown, resume: unknown): boolean {
  return enabled === true && (choice === true || (choice === undefined && (Boolean(stamp) || resume === true)))
}

/** OS-specific requirements, based only on observed state; opening Settings never grants access. */
export function computerAccessStep(platform: string, online: boolean, screen: ScreenState | null, agent: ScreenAgentState | null): ComputerAccessStep {
  if (!online || !screen) return 'host'
  if (platform === 'win32') return screen.computerUse ? 'ready' : 'host'
  if (platform === 'darwin' && agent?.available === false) return 'unavailable'
  if (!screen.enabled) return 'enable'
  if (platform === 'darwin' && agent?.registered === false) return 'enable'
  if (!screen.connected) return 'helper'
  if (platform === 'linux') return screen.capture && screen.input ? 'ready' : 'portal'
  if (!screen.capture) return 'capture'
  if (!screen.input) return 'input'
  return 'ready'
}

export const computerPermissionSettings = {
  capture: 'x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture',
  input: 'x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility',
} as const
