import { createHash, randomBytes, randomUUID } from 'node:crypto'
import { createClient } from 'redis'
import { Pool } from 'pg'
import type { Page } from '@playwright/test'

export const baseURL = process.env.E2E_BASE_URL ?? 'http://localhost:3110'

const pool = new Pool({
  connectionString: process.env.E2E_DATABASE_URL ?? 'postgres://newton:newton@127.0.0.1:5432/newtonbotics',
})
const redis = createClient({ url: process.env.E2E_REDIS_URL ?? 'redis://127.0.0.1:6379' })
let redisReady: Promise<void> | null = null

async function ensureRedis() {
  if (!redisReady) {
    redisReady = redis.connect().then(() => undefined)
  }
  await redisReady
}

export type SessionFixture = { id: string; email: string; token: string }
export type InventoryFixture = {
  admin: SessionFixture
  memberId: string
  categoryId: string
  componentId: string
  checkoutId: string
  checkoutItemId: string
  kioskDeviceId?: string
}
export type KioskCatalogFixture = {
  categoryId: string
  openComponentId: string
  openComponentName: string
  consumableComponentId: string
  consumableComponentName: string
  lockedComponentId: string
  lockedComponentName: string
}

export async function createSession(role: 'ADMIN' | 'MEMBER' = 'ADMIN', accountStatus = 'ACTIVE', memberId: string | null = null): Promise<SessionFixture> {
  await ensureRedis()
  const id = randomUUID()
  const email = `e2e-${role.toLowerCase()}-${id}@nst.rishihood.edu.in`
  const token = randomBytes(32).toString('hex')
  await pool.query(
    "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) VALUES ($1, $2, true, 'E2E Member', $3, $4, $5)",
    [id, email, role, accountStatus, memberId],
  )
  const tokenHash = createHash('sha256').update(token).digest('hex')
  await redis.set(`sess:${tokenHash}`, id, { EX: 3600 })
  await redis.sAdd(`user_sess:${id}`, tokenHash)
  await redis.expire(`user_sess:${id}`, 3600)
  return { id, email, token }
}

export async function installSession(page: Page, session: SessionFixture) {
  await page.context().addCookies([{
    name: 'nb_session',
    value: session.token,
    url: baseURL,
    httpOnly: true,
    sameSite: 'Lax',
  }])
}

export async function seedMember(name = 'E2E Member') {
  const memberId = randomUUID()
  const studentId = `E2E-${randomUUID().slice(0, 8).toUpperCase()}`
  const email = `e2e-member-${memberId}@nst.rishihood.edu.in`
  await pool.query(
    "INSERT INTO members (id, name, student_id, email) VALUES ($1, $2, $3, $4)",
    [memberId, name, studentId, email],
  )
  return { memberId, studentId, email }
}

export async function seedInvitation(role: 'ADMIN' | 'USER', expiresInMinutes = 15) {
  const id = randomUUID()
  const email = `e2e-invited-${role.toLowerCase()}-${id}@nst.rishihood.edu.in`
  const token = randomBytes(32).toString('hex')
  const tokenHash = createHash('sha256').update(token).digest('hex')
  await pool.query(
    "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) VALUES ($1, $2, false, $3, $4, 'INVITED')",
    [id, email, `E2E ${role}`, role],
  )
  await pool.query(
    "INSERT INTO auth_tokens (id, purpose, email, user_id, token_hash, expires_at) VALUES ($1, 'INVITE', $2, $3, $4, now() + ($5 * interval '1 minute'))",
    [randomUUID(), email, id, tokenHash, expiresInMinutes],
  )
  return { id, email, token }
}

export async function linkAccountToMember(userId: string, memberId: string) {
  await pool.query('UPDATE user_accounts SET member_id = $2 WHERE id = $1', [userId, memberId])
}

export async function seedEmailVerificationAccount() {
  const id = randomUUID()
  const email = `e2e-verify-${id}@nst.rishihood.edu.in`
  const token = randomBytes(32).toString('hex')
  const tokenHash = createHash('sha256').update(token).digest('hex')
  await pool.query(
    "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) VALUES ($1, $2, false, 'E2E Applicant', 'MEMBER', 'UNVERIFIED')",
    [id, email],
  )
  await pool.query(
    "INSERT INTO auth_tokens (id, purpose, email, user_id, token_hash, expires_at) VALUES ($1, 'EMAIL_VERIFY', $2, $3, $4, now() + interval '15 minutes')",
    [randomUUID(), email, id, tokenHash],
  )
  return { id, email, token }
}

export async function seedOverdueLoan(admin: SessionFixture): Promise<InventoryFixture> {
  const member = await seedMember('E2E Overdue Member')
  const categoryId = randomUUID()
  const componentId = randomUUID()
  const checkoutId = randomUUID()
  const checkoutItemId = randomUUID()
  const suffix = randomUUID()
  await pool.query('INSERT INTO categories (id, name) VALUES ($1, $2)', [categoryId, `E2E Tools ${suffix}`])
  await pool.query(
    "INSERT INTO components (id, category_id, name, unit, tracking_mode, storage_type) VALUES ($1, $2, $3, 'pieces', 'RETURNABLE', 'LOCKED')",
    [componentId, categoryId, `E2E Multimeter ${suffix}`],
  )
  await pool.query(
    'INSERT INTO inventory_balances (component_id, available, borrowed, damaged, other_unavailable, owned) VALUES ($1, 0, 1, 0, 0, 1)',
    [componentId],
  )
  await pool.query(
    "INSERT INTO checkouts (id, reference, member_id, due_at) VALUES ($1, $2, $3, now() - interval '2 days')",
    [checkoutId, `E2E-${suffix}`, member.memberId],
  )
  await pool.query(
    'INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, 1)',
    [checkoutItemId, checkoutId, componentId],
  )
  await pool.query(
    "INSERT INTO stock_movements (id, component_id, movement_type, available_delta, borrowed_delta, owned_delta, source_type, source_id, actor_type, actor_id, reason) VALUES ($1, $2, 'RECEIVE', 1, 0, 1, 'E2E', $3, 'TEST', 'e2e', 'seed owned unit'), ($4, $2, 'CHECKOUT', -1, 1, 0, 'CHECKOUT', $5, 'MEMBER', $6, 'seed outstanding unit')",
    [randomUUID(), componentId, checkoutId, randomUUID(), checkoutId, member.memberId],
  )
  return {
    admin,
    memberId: member.memberId,
    categoryId,
    componentId,
    checkoutId,
    checkoutItemId,
  }
}

export async function seedKioskCatalog(): Promise<KioskCatalogFixture> {
  await ensureRedis()
  const categoryId = randomUUID()
  const openComponentId = randomUUID()
  const consumableComponentId = randomUUID()
  const lockedComponentId = randomUUID()
  const suffix = randomUUID().slice(0, 8)
  const openComponentName = `E2E Servo ${suffix}`
  const consumableComponentName = `E2E Resistors ${suffix}`
  const lockedComponentName = `E2E Lidar ${suffix}`
  await pool.query('INSERT INTO categories (id, name) VALUES ($1, $2)', [categoryId, `E2E Kiosk Parts ${suffix}`])
  await pool.query(
    "INSERT INTO components (id, category_id, name, unit, tracking_mode, storage_type, consumption_threshold) VALUES ($1, $2, $3, 'pieces', 'RETURNABLE', 'OPEN', NULL), ($4, $2, $5, 'pieces', 'CONSUMABLE', 'OPEN', 1), ($6, $2, $7, 'pieces', 'RETURNABLE', 'LOCKED', NULL)",
    [openComponentId, categoryId, openComponentName, consumableComponentId, consumableComponentName, lockedComponentId, lockedComponentName],
  )
  await pool.query(
    'INSERT INTO inventory_balances (component_id, available, borrowed, damaged, other_unavailable, owned) VALUES ($1, 5, 0, 0, 0, 5), ($2, 5, 0, 0, 0, 5), ($3, 5, 0, 0, 0, 5)',
    [openComponentId, consumableComponentId, lockedComponentId],
  )
  await pool.query(
    "INSERT INTO stock_movements (id, component_id, movement_type, available_delta, owned_delta, actor_type, actor_id, reason) VALUES ($1, $2, 'RECEIVE', 5, 5, 'TEST', 'e2e', 'seed kiosk open stock'), ($3, $4, 'RECEIVE', 5, 5, 'TEST', 'e2e', 'seed kiosk consumable stock'), ($5, $6, 'RECEIVE', 5, 5, 'TEST', 'e2e', 'seed locked stock')",
    [randomUUID(), openComponentId, randomUUID(), consumableComponentId, randomUUID(), lockedComponentId],
  )
  await redis.del('cache:catalog')
  return { categoryId, openComponentId, openComponentName, consumableComponentId, consumableComponentName, lockedComponentId, lockedComponentName }
}

export async function seedOverdueCheckout(memberId: string, componentId: string) {
  const checkoutId = randomUUID()
  const checkoutItemId = randomUUID()
  const reference = `E2E-OVERDUE-${randomUUID().slice(0, 8)}`
  await pool.query(
    "INSERT INTO checkouts (id, reference, member_id, due_at) VALUES ($1, $2, $3, now() - interval '2 days')",
    [checkoutId, reference, memberId],
  )
  await pool.query(
    'INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, 1)',
    [checkoutItemId, checkoutId, componentId],
  )
  await pool.query(
    'UPDATE inventory_balances SET available = available - 1, borrowed = borrowed + 1 WHERE component_id = $1 AND available > 0',
    [componentId],
  )
  await pool.query(
    "INSERT INTO stock_movements (id, component_id, movement_type, available_delta, borrowed_delta, source_type, source_id, actor_type, actor_id, reason) VALUES ($1, $2, 'CHECKOUT', -1, 1, 'CHECKOUT', $3, 'MEMBER', $4, 'seed overdue browser flow')",
    [randomUUID(), componentId, checkoutId, memberId],
  )
  await redis.del('cache:catalog')
  await redis.del('cache:admin:overview')
  return { checkoutId, checkoutItemId }
}

export async function componentImageCount(componentId: string) {
  const result = await pool.query('SELECT count(*)::int AS count FROM component_images WHERE component_id = $1', [componentId])
  return (result.rows[0] as { count: number }).count
}

export async function componentBalance(componentId: string) {
  const result = await pool.query(
    'SELECT available, borrowed, damaged, other_unavailable, owned FROM inventory_balances WHERE component_id = $1',
    [componentId],
  )
  return result.rows[0] as { available: number; borrowed: number; damaged: number; other_unavailable: number; owned: number } | undefined
}

export async function cleanupFixture(options: {
  admin?: SessionFixture
  memberId?: string
  categoryId?: string
  componentId?: string
  checkoutId?: string
  checkoutItemId?: string
  componentIds?: string[]
}) {
  await ensureRedis()
  const { admin, memberId, categoryId, componentId, checkoutId, checkoutItemId } = options
  const componentIds = [...new Set([componentId, ...(options.componentIds ?? [])].filter((id): id is string => Boolean(id)))]
  const client = await pool.connect()
  try {
    await client.query('BEGIN')
    // stock_movements and audit_logs are append-only; fixture teardown opts in for this transaction only.
    await client.query("SET LOCAL nb.journal_maintenance = 'on'")
    if (checkoutItemId) {
      await client.query('DELETE FROM return_entries WHERE checkout_item_id = $1', [checkoutItemId])
      await client.query('DELETE FROM issue_reports WHERE checkout_item_id = $1', [checkoutItemId])
    }
    if (memberId) {
      await client.query('DELETE FROM issue_reports WHERE member_id = $1', [memberId])
      await client.query(
        'DELETE FROM return_entries WHERE checkout_item_id IN (SELECT ci.id FROM checkout_items ci JOIN checkouts co ON co.id = ci.checkout_id WHERE co.member_id = $1)',
        [memberId],
      )
      await client.query('DELETE FROM requests WHERE member_id = $1', [memberId])
      await client.query('DELETE FROM consumption_entries WHERE member_id = $1', [memberId])
      await client.query('DELETE FROM checkout_items WHERE checkout_id IN (SELECT id FROM checkouts WHERE member_id = $1)', [memberId])
      await client.query('DELETE FROM checkouts WHERE member_id = $1', [memberId])
    }
    if (checkoutId) {
      await client.query('DELETE FROM checkout_items WHERE checkout_id = $1', [checkoutId])
      await client.query('DELETE FROM checkouts WHERE id = $1', [checkoutId])
    }
    if (componentIds.length) {
      await client.query('DELETE FROM stock_movements WHERE component_id = ANY($1::uuid[])', [componentIds])
      await client.query('DELETE FROM inventory_balances WHERE component_id = ANY($1::uuid[])', [componentIds])
      await client.query('DELETE FROM component_images WHERE component_id = ANY($1::uuid[])', [componentIds])
      await client.query('DELETE FROM components WHERE id = ANY($1::uuid[])', [componentIds])
    }
    if (categoryId) await client.query('DELETE FROM categories WHERE id = $1', [categoryId])
    if (memberId) {
      await client.query('DELETE FROM user_accounts WHERE member_id = $1', [memberId])
      await client.query('DELETE FROM members WHERE id = $1', [memberId])
    }
    if (admin) {
      await client.query('DELETE FROM audit_logs WHERE actor_id = $1', [admin.id])
      await client.query('DELETE FROM idempotency_keys WHERE scope LIKE $1', [`ADMIN:${admin.id}:%`])
      await client.query('DELETE FROM user_accounts WHERE id = $1', [admin.id])
      const tokenHash = createHash('sha256').update(admin.token).digest('hex')
      await redis.del(`sess:${tokenHash}`)
      await redis.del(`user_sess:${admin.id}`)
    }
    await client.query('COMMIT')
    if (componentIds.length) {
      await redis.del('cache:catalog')
      await redis.del('cache:admin:overview')
    }
  } catch (error) {
    await client.query('ROLLBACK')
    throw error
  } finally {
    client.release()
  }
}

export async function cleanupAccount(session: SessionFixture) {
  await ensureRedis()
  await pool.query('DELETE FROM user_accounts WHERE id = $1', [session.id])
  const tokenHash = createHash('sha256').update(session.token).digest('hex')
  const hashes = await redis.sMembers(`user_sess:${session.id}`)
  const sessionKeys = hashes.map((hash) => `sess:${hash}`)
  sessionKeys.push(`sess:${tokenHash}`)
  await redis.del(sessionKeys)
  await redis.del(`user_sess:${session.id}`)
}

export async function closeFixtures() {
  if (redis.isOpen) await redis.quit()
  await pool.end()
}

export async function createUserAccount(email: string, status: string, name = '') {
  const id = randomUUID()
  await pool.query(
    "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) VALUES ($1, $2, true, $3, 'MEMBER', $4)",
    [id, email, name, status],
  )
  return id
}

export async function userStatus(userId: string) {
  const result = await pool.query('SELECT account_status, member_id FROM user_accounts WHERE id = $1', [userId])
  return result.rows[0] as { account_status: string; member_id: string | null } | undefined
}

export async function deleteAccountByEmail(email: string) {
  await pool.query('DELETE FROM user_accounts WHERE email = $1', [email])
}

/**
 * Registration emails carry a raw token that only the mailbox sees. This issues a second link
 * for the same account with a known raw token and the password hash bound to the real one, so a
 * test can follow the link a registered user would click.
 */
export async function issueBoundVerificationLink(email: string) {
  const bound = await pool.query<{ user_id: string; password_hash: string }>(
    "SELECT user_id, password_hash FROM auth_tokens WHERE email = $1 AND purpose = 'EMAIL_VERIFY' AND password_hash IS NOT NULL ORDER BY created_at DESC LIMIT 1",
    [email],
  )
  const row = bound.rows[0]
  if (!row) throw new Error(`No password-bound verification token exists for ${email}`)
  const token = randomBytes(32).toString('hex')
  const tokenHash = createHash('sha256').update(token).digest('hex')
  await pool.query(
    "INSERT INTO auth_tokens (id, purpose, email, user_id, token_hash, expires_at, password_hash) VALUES ($1, 'EMAIL_VERIFY', $2, $3, $4, now() + interval '15 minutes', $5)",
    [randomUUID(), email, row.user_id, tokenHash, row.password_hash],
  )
  return { token, userId: row.user_id }
}

export async function accountSnapshot(email: string) {
  const result = await pool.query<{ account_status: string; email_verified: boolean; has_password: boolean }>(
    'SELECT account_status, email_verified, password_hash IS NOT NULL AS has_password FROM user_accounts WHERE email = $1',
    [email],
  )
  return result.rows[0]
}
