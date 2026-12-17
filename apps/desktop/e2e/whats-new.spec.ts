import { test, expect } from '@playwright/test'
import { resolve } from 'node:path'
import { announcements, due, phrases } from '../src/renderer/lib/whats-new.ts'
import { attach, setPref } from './sandbox.ts'

const fixture = `/@fs${resolve(__dirname, 'update-card-fixture.tsx')}`

test("Nimbus starts without What's new, while the standalone release sheet shows due announcements once", async () => {
  const { browser, page } = await attach()
  try {
    const version = await page.evaluate(() => window.codync.appVersion)
    const shown = due(announcements, '0.0.0', version, true)
    const sheet = page.getByRole('dialog').filter({ has: page.getByRole('heading', { name: "What's new" }) })
    const seen = () => page.evaluate(() => localStorage.getItem('whatsNewSeen'))

    await setPref(page, 'whatsNewSeen', '0.0.0')
    await page.reload()
    await expect(page.locator('.nav-rail')).toBeVisible()
    await expect(sheet).toHaveCount(0)
    expect(await seen()).toBe(JSON.stringify('0.0.0'))

    const mount = () => page.evaluate(async (path) => {
      const { mountReleaseSheet } = await import(path) as typeof import('./update-card-fixture.tsx')
      ;(window as unknown as { unmountSheet: () => void }).unmountSheet = mountReleaseSheet()
    }, fixture)
    await mount()
    if (shown.length === 0) {
      await expect.poll(seen).toBe(JSON.stringify(version))
      await expect(sheet).toBeHidden()
      return
    }
    await expect(sheet).toBeVisible()
    for (const phrase of phrases(shown)) await expect(sheet.getByText(phrase.replaceAll('Codync', 'Nimbus'), { exact: true })).toBeVisible()
    // Every clip is loaded and playing (muted, in a loop).
    const clips = sheet.locator('video')
    const withClip = shown.flatMap((a) => a.features ?? []).filter((f) => f.media)
    await expect(clips).toHaveCount(withClip.length)
    await expect(sheet.getByRole('button', { name: 'Watch the full video' })).toHaveCount(withClip.filter((f) => f.film).length)
    for (const clip of await clips.all()) await expect.poll(() => clip.evaluate((v: HTMLVideoElement) => v.readyState >= 2 && !v.paused && v.muted && v.loop)).toBe(true)
    await expect.poll(seen).toBe(JSON.stringify(version))
    await page.keyboard.press('Escape')
    await expect(sheet).toBeHidden()

    await page.reload()
    await expect(page.locator('.nav-rail')).toBeVisible()
    await expect(sheet).toHaveCount(0)
    await mount()
    await expect(page.locator('.e2e-release-sheet')).toHaveCount(1)
    await expect(sheet).toBeHidden()
  } finally {
    await page.evaluate(() => (window as unknown as { unmountSheet?: () => void }).unmountSheet?.())
    await page.evaluate(() => localStorage.setItem('whatsNewSeen', JSON.stringify(window.codync.appVersion)))
    await browser.close()
  }
})
