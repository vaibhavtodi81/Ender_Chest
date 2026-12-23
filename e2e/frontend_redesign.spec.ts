import AxeBuilder from '@axe-core/playwright'
import { expect, test } from '@playwright/test'
import {
  cleanupAccount,
  cleanupFixture,
  createSession,
  installSession,
  seedKioskCatalog,
  seedMember,
} from './support/fixtures'

test('home and admin layouts stay usable at the target viewport widths', async ({ page }) => {
  const admin = await createSession('ADMIN')
  try {
  await page.goto('/')
  await page.keyboard.press('Tab')
  const skipLink = page.getByRole('link', { name: 'Skip to main content' })
  await expect(skipLink).toBeFocused()
  await expect(skipLink).toBeVisible()
  await page.keyboard.press('Enter')
  await expect(page.locator('#home-content')).toBeFocused()
  for (const width of [360, 390, 768, 1024, 1440, 1920]) {
    await page.setViewportSize({ width, height: 900 })
    await expect(page.getByRole('heading', { name: 'Make room for the next build.' })).toBeVisible()
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width)
  }

  await page.setViewportSize({ width: 390, height: 844 })
  await installSession(page, admin)
  await page.goto('/admin')
  const mobileNav = page.getByRole('navigation', { name: 'Admin quick navigation' })
  await expect(mobileNav).toBeVisible()
  const moreMenu = page.locator('.mobile-admin-more')
  const moreSummary = moreMenu.locator('summary')
  await moreSummary.focus()
  await page.keyboard.press('Enter')
  await expect(moreMenu).toHaveAttribute('open', '')
  await expect(page.getByRole('navigation', { name: 'More admin sections' }).getByRole('link', { name: 'Reconciliation' })).toBeVisible()
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390)
  } finally {
    await cleanupAccount(admin)
  }
})

test('protected routes redirect unauthenticated and wrong-role accounts safely', async ({ page }) => {
  await page.goto('/admin/settings')
  await expect(page).toHaveURL(/\/login$/)
  await expect(page.getByRole('heading', { name: 'Welcome back.' })).toBeVisible()

  const seededMember = await seedMember('E2E Guarded Member')
  const member = await createSession('MEMBER', 'ACTIVE', seededMember.memberId)
  try {
    await installSession(page, member)
    await page.goto('/admin')
    await expect(page).toHaveURL(/\/my$/)
    await expect(page.getByRole('heading', { name: 'Your lab activity' })).toBeVisible()
  } finally {
    await cleanupAccount(member)
    await cleanupFixture({ memberId: seededMember.memberId })
  }
})

test('unknown routes show a not-found page with working navigation', async ({ page }) => {
  await page.goto('/not-a-real-page')
  await expect(page.getByRole('heading', { name: 'That page isn’t here.' })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Go to home' })).toHaveAttribute('href', '/')
  await expect(page.getByRole('link', { name: 'Sign in' })).toHaveAttribute('href', '/login')
})

test('public home matches desktop and mobile visual baselines', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' })
  await page.setViewportSize({ width: 1440, height: 1000 })
  await page.goto('/')
  await expect(page.getByRole('heading', { name: 'Make room for the next build.' })).toBeVisible()
  await expect(page).toHaveScreenshot('home-desktop.png', { animations: 'disabled', caret: 'hide' })

  await page.setViewportSize({ width: 390, height: 844 })
  await expect(page).toHaveScreenshot('home-mobile.png', { animations: 'disabled', caret: 'hide' })
})

test('member catalog search and grid/list controls preserve inventory actions', async ({ page }) => {
  const seededMember = await seedMember('E2E Catalog Member')
  const member = await createSession('MEMBER', 'ACTIVE', seededMember.memberId)
  const catalog = await seedKioskCatalog()
  try {
    await installSession(page, member)
    await page.goto('/browse')
    await expect(page.getByRole('heading', { name: 'Browse inventory' })).toBeVisible()
    const grid = page.getByRole('region', { name: 'Inventory components' })
    await expect(grid).toBeVisible()
    await page.getByRole('button', { name: 'List' }).click()
    await expect(grid).toHaveClass(/is-list/)
    await page.getByRole('button', { name: 'Grid' }).click()
    await expect(grid).not.toHaveClass(/is-list/)
    await page.getByLabel('Search inventory').fill(catalog.openComponentName)
    await expect(page.getByRole('heading', { name: catalog.openComponentName })).toBeVisible()
    await expect(page.getByRole('heading', { name: catalog.lockedComponentName })).toHaveCount(0)
    const catalogResults = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
    expect(catalogResults.violations).toEqual([])
  } finally {
    await cleanupAccount(member)
    await cleanupFixture({ memberId: seededMember.memberId, categoryId: catalog.categoryId, componentIds: [catalog.openComponentId, catalog.consumableComponentId, catalog.lockedComponentId] })
  }
})

test('homepage and sign-in have no automated WCAG 2.2 AA violations', async ({ page }) => {
  await page.goto('/')
  const homeResults = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(homeResults.violations).toEqual([])

  await page.goto('/login')
  await expect(page.getByRole('heading', { name: 'Welcome back.' })).toBeVisible()
  await page.keyboard.press('Tab')
  const loginSkipLink = page.getByRole('link', { name: 'Skip to main content' })
  await expect(loginSkipLink).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(page.locator('#auth-content')).toBeFocused()
  const loginResults = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(loginResults.violations).toEqual([])

  await page.setViewportSize({ width: 390, height: 844 })
  await page.goto('/admin')
  const adminResults = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(adminResults.violations).toEqual([])
})

test('auth states and every admin route pass automated WCAG 2.2 AA scans', async ({ page }) => {
  test.setTimeout(90_000)
  const onboardingSession = await createSession('MEMBER', 'ONBOARDING')
  const pendingSession = await createSession('MEMBER', 'PENDING_APPROVAL')
  const seededMember = await seedMember('E2E Accessible Member')
  const memberSession = await createSession('MEMBER', 'ACTIVE', seededMember.memberId)
  const admin = await createSession('ADMIN')

  try {
    for (const route of ['/login', '/register', '/verify-email', '/auth/magic', '/auth/reset-password', '/auth/invite']) {
      await page.context().clearCookies()
      await page.goto(route)
      await expect(page.locator('.auth-card h1')).toBeVisible()
      await expectNoAccessibilityViolations(page, route)
    }

    for (const [route, session] of [['/onboarding', onboardingSession], ['/pending', pendingSession], ['/profile', memberSession]] as const) {
      await page.context().clearCookies()
      await installSession(page, session)
      await page.goto(route)
      await expect(page.locator('.auth-card h1')).toBeVisible()
      await expectNoAccessibilityViolations(page, route)
    }

    await page.context().clearCookies()
    await installSession(page, admin)
    for (const route of ['', '/inventory', '/members', '/requests', '/returns', '/overdue', '/reports', '/transactions', '/reconciliation', '/settings']) {
      await page.goto(`/admin${route}`)
      await expect(page.locator('#admin-main h1').first()).toBeVisible()
      await expectNoAccessibilityViolations(page, `/admin${route}`)
    }

    await page.goto('/admin/members')
    const enrollTrigger = page.locator('.admin-page-head').getByRole('button', { name: 'Enroll member' })
    await enrollTrigger.click()
    const memberForm = page.getByRole('dialog', { name: 'Enroll member' })
    await expect(memberForm).toBeVisible()
    await expect(memberForm).toBeFocused()
    await expectNoAccessibilityViolations(page, '/admin/members (enroll dialog)')
    await page.keyboard.press('Tab')
    await expect(memberForm.getByRole('button', { name: 'Close' })).toBeFocused()
    await page.keyboard.press('Shift+Tab')
    await expect(memberForm.getByRole('button', { name: 'Enroll member' })).toBeFocused()
    await page.keyboard.press('Escape')
    await expect(memberForm).toHaveCount(0)
    await expect(enrollTrigger).toBeFocused()

    const historyTrigger = page.getByRole('button', { name: 'History' }).first()
    await historyTrigger.click()
    const memberDrawer = page.getByRole('dialog', { name: /Member details for/ })
    await expect(memberDrawer).toBeVisible()
    await expect(memberDrawer).toBeFocused()
    await expectNoAccessibilityViolations(page, '/admin/members (details drawer)')
    await page.keyboard.press('Tab')
    await expect(memberDrawer.getByRole('button', { name: 'Close member details' })).toBeFocused()
    await page.keyboard.press('Escape')
    await expect(memberDrawer).toHaveCount(0)
    await expect(historyTrigger).toBeFocused()

    await page.getByRole('button', { name: 'Dark mode' }).click()
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark')
    await page.addInitScript(() => {
      localStorage.setItem('nb-theme', 'dark')
      document.documentElement.dataset.theme = 'dark'
    })
    for (const route of ['/login', '/register', '/verify-email', '/auth/magic', '/auth/reset-password', '/auth/invite']) {
      await page.context().clearCookies()
      await page.goto(route)
      await expect(page.locator('.auth-card h1')).toBeVisible()
      await expectNoAccessibilityViolations(page, `${route} dark theme`)
    }
    for (const [route, session] of [['/onboarding', onboardingSession], ['/pending', pendingSession], ['/profile', memberSession]] as const) {
      await page.context().clearCookies()
      await installSession(page, session)
      await page.goto(route)
      await expect(page.locator('.auth-card h1')).toBeVisible()
      await expectNoAccessibilityViolations(page, `${route} dark theme`)
    }
    await page.context().clearCookies()
    await installSession(page, admin)
    for (const route of ['', '/inventory', '/members', '/requests', '/returns', '/overdue', '/reports', '/transactions', '/reconciliation', '/settings']) {
      await page.goto(`/admin${route}`)
      await expect(page.locator('#admin-main h1').first()).toBeVisible()
      await expectNoAccessibilityViolations(page, `/admin${route} dark theme`)
    }
  } finally {
    await cleanupAccount(onboardingSession)
    await cleanupAccount(pendingSession)
    await cleanupAccount(memberSession)
    await cleanupAccount(admin)
    await cleanupFixture({ memberId: seededMember.memberId })
  }
})

test('primary navigation interactions stay below the 200 ms lab target', async ({ page }) => {
  await page.addInitScript(() => {
    const measurable = PerformanceObserver.supportedEntryTypes.includes('event')
    if (!measurable) return
    const durations: number[] = []
    Object.assign(window, { __eventDurations: durations })
    new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) {
        if (entry.name === 'click') durations.push(entry.duration)
      }
    }).observe({ type: 'event', buffered: true, durationThreshold: 16 })
  })

  await page.goto('/')
  await page.getByRole('link', { name: 'How it works' }).click()
  await page.getByRole('link', { name: 'Sign in', exact: true }).first().click()
  await expect(page).toHaveURL(/\/login$/)
  await page.waitForTimeout(50)
  const durations = await page.evaluate(() => (window as Window & { __eventDurations?: number[] }).__eventDurations ?? [])
  expect(durations.length).toBeGreaterThanOrEqual(2)
  expect(Math.max(...durations)).toBeLessThan(200)
})

async function expectNoAccessibilityViolations(page: import('@playwright/test').Page, route: string) {
  if (route.endsWith('dark theme')) await page.waitForTimeout(250)
  const results = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(results.violations, `Accessibility violations at ${route}`).toEqual([])
}
