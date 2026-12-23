import { expect, test } from '@playwright/test'
import {
  cleanupAccount,
  cleanupFixture,
  componentBalance,
  createSession,
  installSession,
  seedKioskCatalog,
  seedMember,
} from './support/fixtures'

test('signed-in member can check out, return, and take consumables from any browser', async ({ page }) => {
  const member = await seedMember('E2E Lab Member')
  const memberSession = await createSession('MEMBER', 'ACTIVE', member.memberId)
  const catalog = await seedKioskCatalog()

  try {
    await installSession(page, memberSession)
    await page.goto('/browse')
    await expect(page.locator('.component-card').filter({ hasText: catalog.openComponentName })).toBeVisible()
    const openCard = page.locator('.component-card').filter({ hasText: catalog.openComponentName })
    await openCard.getByLabel(`Quantity for ${catalog.openComponentName}`).fill('2')
    await openCard.getByRole('button', { name: 'Add' }).click()
    const consumableCard = page.locator('.component-card').filter({ hasText: catalog.consumableComponentName })
    await consumableCard.getByRole('button', { name: 'Add' }).click()
    await page.getByRole('link', { name: /Review basket/ }).click()
    await page.getByRole('button', { name: 'Submit available groups' }).click()
    await expect(page.getByRole('heading', { name: 'Your items are submitted' })).toBeVisible()
    await expect.poll(async () => (await componentBalance(catalog.openComponentId))?.borrowed).toBe(2)
    await expect.poll(async () => (await componentBalance(catalog.consumableComponentId))?.available).toBe(4)

    await page.goto('/returns')
    await page.getByLabel(`Working quantity for ${catalog.openComponentName}`).fill('1')
    await page.getByLabel(`Damaged quantity for ${catalog.openComponentName}`).fill('1')
    await page.getByRole('button', { name: 'Record return' }).click()
    await expect(page.getByRole('heading', { name: 'Return submitted' })).toBeVisible()
    await expect.poll(async () => (await componentBalance(catalog.openComponentId))?.damaged).toBe(1)
    await expect.poll(async () => (await componentBalance(catalog.openComponentId))?.borrowed).toBe(0)
  } finally {
    await cleanupAccount(memberSession)
    await cleanupFixture({ memberId: member.memberId, categoryId: catalog.categoryId, componentIds: [catalog.openComponentId, catalog.consumableComponentId, catalog.lockedComponentId] })
  }
})
