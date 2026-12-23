import { useState, type FormEvent } from 'react'
import { Link, useNavigate, useSearchParams } from 'react-router-dom'
import { apiFetch } from '../../api'
import '../../theme.css'

type RedeemedInvite = { user: { role: string; accountStatus: string; memberId: string | null } }

export default function InviteAccept() {
  const [params] = useSearchParams()
  const navigate = useNavigate()
  const token = params.get('token') ?? ''
  const [password, setPassword] = useState('')
  const [confirmation, setConfirmation] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!token) {
      setError('This invitation link is missing its token. Ask an administrator to send a new one.')
      return
    }
    if (password !== confirmation) {
      setError('The passwords do not match.')
      return
    }
    setBusy(true)
    setError('')
    try {
      const response = await apiFetch<RedeemedInvite>('/auth/invite/redeem', {
        method: 'POST',
        body: JSON.stringify({ token, newPassword: password }),
      })
      navigate(response.user.role === 'ADMIN' ? '/admin' : response.user.memberId ? '/my' : '/profile', { replace: true })
    } catch {
      setError('This invitation is invalid, expired, cancelled, or already used. Ask an administrator to resend it.')
    } finally {
      setBusy(false)
    }
  }

  return (
    <main className="auth-page">
      <a className="skip-link" href="#auth-content">Skip to main content</a>
      <Link className="auth-brand" to="/"><img alt="NewtonBotics" className="brand-logo-img" src="/newtonbotics-logo.png" /></Link>
      <section className="auth-card" id="auth-content" tabIndex={-1}>
        <div className="eyebrow">ACCOUNT INVITATION</div>
        <h1>Set your password.</h1>
        <p className="auth-intro">Choose a password to activate your NewtonBotics account. Invitation links can be used once.</p>
        {!token && <p className="form-error" role="alert">This invitation link is missing its token. Ask an administrator to send a new one.</p>}
        <form className="auth-form" onSubmit={submit}>
          <label>Password<input autoComplete="new-password" minLength={8} required type="password" value={password} onChange={(event) => setPassword(event.target.value)} /></label>
          <label>Confirm password<input autoComplete="new-password" minLength={8} required type="password" value={confirmation} onChange={(event) => setConfirmation(event.target.value)} /></label>
          <button className="primary-button" disabled={busy || !token} type="submit">{busy ? 'Activating…' : 'Activate account'}</button>
        </form>
        {error && <p className="form-error" role="alert">{error}</p>}
      </section>
    </main>
  )
}
