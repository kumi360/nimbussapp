import { test, expect, type Page } from '@playwright/test'
import { api, attach, setPref, steerBot, typeMessage, withPrefs } from './sandbox.ts'

const kofiAsk = async (page: Page) => JSON.parse((await page.evaluate(() => localStorage.getItem('kofiAsk'))) ?? 'null')

test('Nimbus does not track donation triggers or show Ko-fi on the third or thirtieth active day', async () => {
  const { browser, page } = await attach()
  const name = `Ko-fi invitation e2e ${Date.now()}`
  const restore = await withPrefs(page, { kofiAsk: { asked: 0, day: 0 }, activeDays: { count: 2, last: '2000-1-1' } })
  let botId: string | undefined
  try {
    const sheet = page.getByRole('dialog', { name: /^Support (Codync|Nimbus)$/ })
    botId = (await steerBot(page, name, 1)).id
    await page.reload()
    await page.locator('.roster-row', { hasText: name }).click()
    await typeMessage(page, 'the third active day')
    await expect(page.getByRole('log', { name: 'Messages' }).getByText(/Done/).first()).toBeVisible()
    const days = () => page.evaluate(() => localStorage.getItem('activeDays'))
    expect(await days()).toBe(JSON.stringify({ count: 2, last: '2000-1-1' }))
    await expect(sheet).toHaveCount(0)

    // Upgraded installations can already have reached either trigger, including a past dismissal.
    for (const [count, asked, day] of [[3, 0, 0], [30, 1, 3]]) {
      await setPref(page, 'activeDays', { count, last: '2000-1-1' })
      await setPref(page, 'kofiAsk', { asked, day })
      await page.reload()
      await expect(page.locator('.roster-row', { hasText: name })).toBeVisible()
      await expect(sheet).toHaveCount(0)
      await expect(page.getByText('ko-fi.com/leepokai')).toHaveCount(0)
      expect(await kofiAsk(page)).toEqual({ asked, day })
    }
  } finally {
    await restore()
    if (botId) await api(page, 'deleteBot', { botId }).catch(() => {})
    await browser.close()
  }
})
