import type { AnalyticsEvent } from '../shared/analytics'
import type { HostController } from './host-controller'

/** Where getting a working host failed. */
export type HostSetupStage = 'missing_binary' | 'install' | 'verify' | 'not_responding' | 'environment'

/** Analytics are disabled in Nimbus builds. */
export function noteAnalyticsSetting(_url: string, _method: string, _value: unknown) {}

/** Analytics are disabled in Nimbus builds; never contact PostHog. */
export function reportHostSetupFailure(_stage: HostSetupStage) {}

/** Analytics are disabled in Nimbus builds. */
export function track(_host: HostController, _event: AnalyticsEvent) {}
