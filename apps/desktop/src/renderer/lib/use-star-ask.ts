export const STAR_REPO = ''

/** Upstream GitHub star prompts are disabled in Nimbus builds. */
export function useStarAsk() {
  return { due: null as 'first' | 'second' | null, prompts: 0, answer: (_starred: boolean) => {} }
}
