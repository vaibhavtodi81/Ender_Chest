import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MemoryRouter } from 'react-router-dom'
import { afterEach, describe, expect, it, vi } from 'vitest'
import Login from '../src/pages/auth/Login'

function renderLogin() {
  return render(
    <MemoryRouter>
      <Login />
    </MemoryRouter>,
  )
}

afterEach(() => vi.unstubAllGlobals())

describe('login page email prompts', () => {
  it('keeps magic link and passkey buttons enabled and prompts for email when clicked empty', async () => {
    const fetchMock = vi.fn()
    vi.stubGlobal('fetch', fetchMock)

    renderLogin()
    const magicButton = screen.getByRole('button', { name: 'Email me a sign-in link' })
    const passkeyButton = screen.getByRole('button', { name: 'Sign in with a passkey' })
    const emailInput = screen.getByLabelText('Email address')

    expect(magicButton).not.toBeDisabled()
    expect(passkeyButton).not.toBeDisabled()

    await userEvent.click(passkeyButton)
    expect(screen.getByRole('alert')).toHaveTextContent('Enter your email address first.')
    expect(emailInput).toHaveFocus()
    expect(fetchMock).not.toHaveBeenCalled()

    await userEvent.click(magicButton)
    expect(screen.getByRole('alert')).toHaveTextContent('Enter your email address first.')
    expect(emailInput).toHaveFocus()
    expect(fetchMock).not.toHaveBeenCalled()
  })
})
