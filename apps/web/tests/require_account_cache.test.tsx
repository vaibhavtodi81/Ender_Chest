import { render, screen, waitFor } from '@testing-library/react'
import { MemoryRouter, Route, Routes } from 'react-router-dom'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { RequireAccount } from '../src/components/RequireAccount'
import { clearCachedAccount, setCachedAccount } from '../src/auth/accountCache'

function jsonResponse(status: number, body: unknown) {
  return Promise.resolve(new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } }))
}

describe('RequireAccount cache and skeleton', () => {
  beforeEach(() => {
    clearCachedAccount()
    window.localStorage.clear()
  })

  afterEach(() => {
    vi.unstubAllGlobals()
    clearCachedAccount()
  })

  it('uses fresh cached account without refetching or showing loading skeleton', () => {
    setCachedAccount({ role: 'MEMBER', accountStatus: 'ACTIVE', memberId: 'm1' })
    const fetchMock = vi.fn()
    vi.stubGlobal('fetch', fetchMock)

    render(
      <MemoryRouter initialEntries={['/my']}>
        <Routes>
          <Route path="/my" element={<RequireAccount access="member"><div>Member workspace</div></RequireAccount>} />
        </Routes>
      </MemoryRouter>,
    )

    expect(screen.getByText('Member workspace')).toBeInTheDocument()
    expect(screen.queryByRole('status')).not.toBeInTheDocument()
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('shows skeleton while fetching /auth/me on cold load and caches result', async () => {
    let resolveFetch!: (value: Response) => void
    const fetchMock = vi.fn(() => new Promise<Response>((resolve) => {
      resolveFetch = resolve
    }))
    vi.stubGlobal('fetch', fetchMock)

    render(
      <MemoryRouter initialEntries={['/my']}>
        <Routes>
          <Route path="/my" element={<RequireAccount access="member"><div>Member workspace</div></RequireAccount>} />
        </Routes>
      </MemoryRouter>,
    )

    expect(screen.getByRole('status')).toHaveAttribute('aria-busy', 'true')
    resolveFetch(await jsonResponse(200, { user: { role: 'MEMBER', accountStatus: 'ACTIVE', memberId: 'm1' } }))

    await waitFor(() => expect(screen.getByText('Member workspace')).toBeInTheDocument())
    expect(window.localStorage.getItem('ec:account-cache')).toContain('"memberId":"m1"')
  })
})
