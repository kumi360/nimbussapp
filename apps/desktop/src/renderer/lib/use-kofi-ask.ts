export const KOFI_URL = ''

/** No-op in Nimbus builds: upstream Ko-fi prompts are disabled. */
export function noteActiveDay() {}

/** Upstream Ko-fi prompts are disabled in Nimbus builds. */
export function useKofiAsk(_held: boolean, _online: boolean) {
  return { open: false, answer: (_opened: boolean) => {} }
}
