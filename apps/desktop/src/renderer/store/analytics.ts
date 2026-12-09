import type { AnalyticsEvent, Link, Screen } from '@shared/analytics'

/** Analytics are disabled in Nimbus builds. */
export const analytics = {
  connect(_send: ((event: AnalyticsEvent) => Promise<void>) | null) {},
  track(_event: AnalyticsEvent) {},
}

/** Analytics are disabled in Nimbus builds. */
export function useScreenViewed(_screen: Screen | null, _key: unknown = null) {}

/** Analytics are disabled in Nimbus builds. */
export function useHeadingMarkReported(_coral: { source: 'user' | 'bot'; botStatus: boolean } | null) {}

/** Analytics are disabled in Nimbus builds. */
export function reportMarkdownMarker() {}

/** Opens an outbound link in the browser. */
export function openLink(url: string, _link: Link) {
  window.codync.app.openExternal(url)
}
