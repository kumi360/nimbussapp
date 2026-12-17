import { test, expect } from '@playwright/test'
import { api, attach, setPref, steerBot, typeMessage, withPrefs } from './sandbox.ts'

test('Nimbus keeps GitHub invitations out of setup and the fifth prompt', async () => {
  const { browser, page } = await attach()
  const name = `Star invitation e2e ${Date.now()}`
  const restore = await withPrefs(page, { promptsSent: 3, githubStarAsk: { kind: 'never' } })
  let botId: string | undefined
  try {
    botId = (await steerBot(page, name, 1)).id
    await page.reload()
    const row = page.locator('.roster-row', { hasText: name })
    await expect(row).toBeVisible()
    const prompt = page.getByRole('dialog').filter({ hasText: /Star on GitHub|Star (Codync|Nimbus) on GitHub|Enjoying (Codync|Nimbus)\?/ })
    await expect(prompt).toHaveCount(0)
    await row.click()

    // An older installation that declined the first invitation would be asked again on its fifth prompt.
    await setPref(page, 'githubStarAsk', { kind: 'asked' })
    for (const [i, text] of ['fourth', 'fifth', 'sixth'].entries()) {
      await typeMessage(page, text)
      await expect.poll(() => page.evaluate(() => localStorage.getItem('promptsSent'))).toBe(String(i + 4))
      const messages = page.getByRole('log', { name: 'Messages' })
      await expect(messages.getByText(text, { exact: true })).toBeVisible()
      await expect(messages.getByText(/Done$/).nth(i)).toBeVisible()
      await expect(prompt).toHaveCount(0)
    }
    expect(await page.evaluate(() => localStorage.getItem('githubStarAsk'))).toBe('{"kind":"asked"}')
  } finally {
    await restore()
    if (botId) await api(page, 'deleteBot', { botId }).catch(() => {})
    await browser.close()
  }
})
