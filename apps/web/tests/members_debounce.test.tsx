import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MemoryRouter } from 'react-router-dom'
import { afterEach, describe, expect, it, vi } from 'vitest'
import Members from '../src/pages/admin/Members'

function jsonResponse(body: unknown) {
  return Promise.resolve(new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } }))
}

afterEach(() => vi.unstubAllGlobals())

describe('Members search debouncing', () => {
  it('debounces search input before calling /admin/members', async () => {
    const fetchMock = vi.fn((url: string) => {
      if (url.includes('/admin/signups')) return jsonResponse({ signups: [] })
      return jsonResponse({ members: [] })
    })
    vi.stubGlobal('fetch', fetchMock)

    render(
      <MemoryRouter>
        <Members />
      </MemoryRouter>,
    )

    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(2))
    fetchMock.mockClear()

    const input = screen.getByLabelText('Search members')
    await userEvent.type(input, 'vaibhav')

    // Immediately after typing, no new request should have fired yet.
    expect(fetchMock).not.toHaveBeenCalled()

    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith('/api/admin/members?search=vaibhav', expect.anything())
    })
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })
})
