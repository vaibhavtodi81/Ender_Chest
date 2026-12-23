import { expect, test } from '@playwright/test'
import {
  cleanupAccount,
  cleanupFixture,
  createSession,
  seedEmailVerificationAccount,
  installSession,
  linkAccountToMember,
  seedInvitation,
  seedKioskCatalog,
  seedMember,
  seedOverdueCheckout,
  userStatus,
} from './support/fixtures'

test('signup shows verification status, then onboarding can be reviewed and approved', async ({ page, browser }) => {
  const account = await seedEmailVerificationAccount()
  const admin = await createSession('ADMIN')
  let approvedMemberId: string | null = null

  try {
    await page.goto('/register')
    await page.getByLabel('Email address').fill(account.email)
    await page.getByLabel('Password').fill('E2e-Password-2026!')
    await page.getByRole('button', { name: /Create account/ }).click()
    await expect(page.getByRole('status')).toContainText('Check your inbox for a verification link')

    await page.goto(`/verify-email?token=${account.token}`)
    await expect(page).toHaveURL(/\/onboarding$/)
    await page.getByLabel('Full name').fill('E2E Applicant')
    await page.getByLabel('Student ID').fill(`E2E-${crypto.randomUUID().slice(0, 8)}`)
    await page.getByRole('button', { name: /Send for review/ }).click()
    await expect(page.getByRole('heading', { name: 'Request submitted.' })).toBeVisible()

    const cdp = await page.context().newCDPSession(page)
    await cdp.send('WebAuthn.enable')
    await cdp.send('WebAuthn.addVirtualAuthenticator', {
      options: {
        protocol: 'ctap2',
        transport: 'internal',
        hasResidentKey: true,
        hasUserVerification: true,
        isUserVerified: true,
        automaticPresenceSimulation: true,
      },
    })
    await page.getByRole('button', { name: /Add a passkey/ }).click()
    await expect(page).toHaveURL(/\/pending$/)
    await page.context().clearCookies()
    await page.goto('/login')
    await page.getByLabel('Email address').fill(account.email)
    await page.getByRole('button', { name: 'Sign in with a passkey' }).click()
    await expect(page).toHaveURL(/\/pending$/)
    await cdp.detach()

    const adminPage = await browser.newPage()
    await installSession(adminPage, admin)
    await adminPage.goto('/admin/members')
    const signupRow = adminPage.getByRole('row').filter({ hasText: account.email })
    await expect(signupRow).toBeVisible()
    await signupRow.getByLabel(`Rejection reason for ${account.email}`).fill('Please correct the student ID format.')
    await signupRow.getByRole('button', { name: 'Reject' }).click()
    await expect(adminPage.getByRole('status')).toContainText(`Rejected the signup from ${account.email}`)
    await expect.poll(async () => (await userStatus(account.id))?.account_status).toBe('REJECTED')

    await page.goto('/pending')
    await expect(page.getByRole('heading', { name: 'Please update your details.' })).toBeVisible()
    await expect(page.getByText('Please correct the student ID format.')).toBeVisible()
    await page.getByRole('link', { name: 'Edit and resubmit' }).click()
    await page.getByLabel('Student ID').fill(`E2E-${crypto.randomUUID().slice(0, 8)}`)
    await page.getByRole('button', { name: /Send for review/ }).click()
    await expect(page.getByRole('heading', { name: 'Request submitted.' })).toBeVisible()
    await page.getByRole('button', { name: 'Continue without a passkey' }).click()

    await adminPage.goto('/admin/members')
    const resubmittedRow = adminPage.getByRole('row').filter({ hasText: account.email })
    await expect(resubmittedRow).toBeVisible()
    await resubmittedRow.getByRole('button', { name: 'Approve as new' }).click()
    await expect(adminPage.getByRole('status')).toContainText('Approved')
    await expect.poll(async () => (await userStatus(account.id))?.account_status).toBe('ACTIVE')
    approvedMemberId = (await userStatus(account.id))?.member_id ?? null
    await adminPage.close()
  } finally {
    await cleanupAccount(account)
    if (approvedMemberId) {
      await cleanupFixture({ memberId: approvedMemberId, admin })
    } else {
      await cleanupFixture({ admin })
    }
  }
})

test('invited ADMIN and USER accounts activate once, while expired and replayed links fail', async ({ page }) => {
  const adminInvite = await seedInvitation('ADMIN')
  const userInvite = await seedInvitation('USER')
  const linkedMember = await seedMember('E2E Invited User')
  await linkAccountToMember(userInvite.id, linkedMember.memberId)
  const expiredInvite = await seedInvitation('USER', -1)
  try {
    await page.goto(`/auth/invite?token=${adminInvite.token}`)
    await page.getByLabel('Password', { exact: true }).fill('E2e-Admin-Password-2026!')
    await page.getByLabel('Confirm password').fill('E2e-Admin-Password-2026!')
    await page.getByRole('button', { name: 'Activate account' }).click()
    await expect(page).toHaveURL(/\/admin\/?$/)
    await expect.poll(async () => (await userStatus(adminInvite.id))?.account_status).toBe('ACTIVE')

    await page.context().clearCookies()
    await page.goto('/login')
    await page.getByLabel('Email address').fill(adminInvite.email)
    await page.getByLabel('Password').fill('E2e-Admin-Password-2026!')
    await page.getByRole('button', { name: 'Sign in', exact: true }).click()
    await expect(page).toHaveURL(/\/admin\/?$/)

    await page.goto(`/auth/invite?token=${adminInvite.token}`)
    await page.getByLabel('Password', { exact: true }).fill('E2e-Admin-Password-2026!')
    await page.getByLabel('Confirm password').fill('E2e-Admin-Password-2026!')
    await page.getByRole('button', { name: 'Activate account' }).click()
    await expect(page.getByRole('alert')).toContainText('invalid, expired, cancelled, or already used')

    await page.context().clearCookies()
    await page.goto(`/auth/invite?token=${userInvite.token}`)
    await page.getByLabel('Password', { exact: true }).fill('E2e-User-Password-2026!')
    await page.getByLabel('Confirm password').fill('E2e-User-Password-2026!')
    await page.getByRole('button', { name: 'Activate account' }).click()
    await expect(page).toHaveURL(/\/my\/?$/)
    await expect(page.getByRole('heading', { name: 'Your lab activity' })).toBeVisible()
    await expect.poll(async () => (await userStatus(userInvite.id))?.account_status).toBe('ACTIVE')

    await page.context().clearCookies()
    await page.goto('/login')
    await page.getByLabel('Email address').fill(userInvite.email)
    await page.getByLabel('Password').fill('E2e-User-Password-2026!')
    await page.getByRole('button', { name: 'Sign in', exact: true }).click()
    await expect(page).toHaveURL(/\/my\/?$/)
    await expect(page.getByRole('heading', { name: 'Your lab activity' })).toBeVisible()

    await page.context().clearCookies()
    await page.goto(`/auth/invite?token=${expiredInvite.token}`)
    await page.getByLabel('Password', { exact: true }).fill('E2e-Expired-Password-2026!')
    await page.getByLabel('Confirm password').fill('E2e-Expired-Password-2026!')
    await page.getByRole('button', { name: 'Activate account' }).click()
    await expect(page.getByRole('alert')).toContainText('invalid, expired, cancelled, or already used')
    await expect.poll(async () => (await userStatus(expiredInvite.id))?.account_status).toBe('INVITED')
  } finally {
    await cleanupAccount(adminInvite)
    await cleanupAccount(userInvite)
    await cleanupAccount(expiredInvite)
    await cleanupFixture({ memberId: linkedMember.memberId })
  }
})

test('Google OAuth failures return to the sign-in page with a readable message', async ({ page }) => {
  await page.goto('/api/auth/google/callback?error=access_denied')
  await expect(page).toHaveURL(/\/login\?oauthError=OAUTH_DENIED$/)
  await expect(page.getByRole('alert')).toContainText('Google sign-in was cancelled')
})

test('member can request locked items and admin can confirm handover from any signed-in browser', async ({ page }) => {
  const seededMember = await seedMember('E2E Member')
  const memberId = seededMember.memberId
  const member = await createSession('MEMBER', 'ACTIVE', memberId)
  const admin = await createSession('ADMIN')
  const catalog = await seedKioskCatalog()

  try {
    await installSession(page, member)
    const catalogLoaded = page.waitForResponse((response) => new URL(response.url()).pathname === '/api/components' && response.status() === 200)
    await page.goto('/browse')
    await catalogLoaded
    const lockedCard = page.locator('.component-card').filter({ hasText: catalog.lockedComponentName })
    await expect(lockedCard).toBeVisible()
    await lockedCard.getByRole('button', { name: 'Request' }).click()
    await page.getByRole('link', { name: /Review basket/ }).click()
    await page.getByRole('button', { name: 'Submit available groups' }).click()
    await expect(page.getByRole('heading', { name: 'Your items are submitted' })).toBeVisible()
    await seedOverdueCheckout(memberId, catalog.openComponentId)

    await page.goto('/issues')
    await page.getByLabel('Component').selectOption(catalog.lockedComponentId)
    await page.getByLabel('What happened?').fill('The alignment marks are difficult to read.')
    await page.getByRole('button', { name: 'Submit report' }).click()
    await expect(page.getByRole('status')).toContainText(`Issue report for ${catalog.lockedComponentName} was submitted`)

    await page.goto('/my')
    await expect(page.getByRole('heading', { name: 'Your lab activity' })).toBeVisible()
    await expect(page.getByText(catalog.lockedComponentName, { exact: true })).toBeVisible()
    await expect(page.getByText('The alignment marks are difficult to read.')).toBeVisible()

    await installSession(page, admin)
    await page.goto('/admin/requests')
    const requestCard = page.locator('.return-line-card').filter({ hasText: catalog.lockedComponentName })
    await expect(requestCard).toBeVisible()
    await requestCard.getByLabel('Override an overdue-loan block').check()
    await requestCard.getByLabel('Override reason').fill('Member needs the sensor for a supervised repair session.')
    await requestCard.getByRole('button', { name: 'Confirm handover' }).click()
    await expect(page.getByRole('status')).toContainText('was handed over under checkout')
  } finally {
    await cleanupAccount(member)
    await cleanupFixture({ memberId, admin, categoryId: catalog.categoryId, componentIds: [catalog.openComponentId, catalog.consumableComponentId, catalog.lockedComponentId] })
  }
})
