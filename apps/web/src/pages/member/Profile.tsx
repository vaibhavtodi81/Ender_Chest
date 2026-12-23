import { useCallback, useEffect, useState, type FormEvent } from 'react'
import { startRegistration } from '@simplewebauthn/browser'
import { Link, useNavigate } from 'react-router-dom'
import { apiFetch, ApiError } from '../../api'
import { unwrapPublicKeyOptions } from '../../auth/webauthn'
import { AuthShell } from '../auth/Login'

type SessionInfo = {
  id: string
  device: string
  userAgent: string
  ip: string
  createdAt: string
  lastSeenAt: string
  current: boolean
}

type ProfileData = {
  user: { name: string; email: string; role: string; accountStatus: string }
  member: { studentId: string; status: string } | null
  passkeys: Array<{ id: string; label: string }>
}

export default function Profile() {
  const navigate = useNavigate()
  const [profile, setProfile] = useState<ProfileData | null>(null)
  const [sessions, setSessions] = useState<SessionInfo[]>([])
  const [notice, setNotice] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [editingId, setEditingId] = useState<string | null>(null)
  const [labelDraft, setLabelDraft] = useState('')
  const [currentPassword, setCurrentPassword] = useState('')
  const [newPassword, setNewPassword] = useState('')

  const loadProfile = useCallback(async () => {
    try {
      const [result, sessionList] = await Promise.all([
        apiFetch<ProfileData>('/auth/me'),
        apiFetch<{ sessions: SessionInfo[] }>('/auth/sessions'),
      ])
      setProfile(result)
      setSessions(sessionList.sessions)
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Could not load your profile.')
    }
  }, [])

  useEffect(() => { void loadProfile() }, [loadProfile])

  async function addPasskey() {
    setError('')
    setNotice('')
    setBusy(true)
    try {
      const start = await apiFetch<{ ceremonyId: string; challenge: object }>('/auth/passkey/register/start', {
        method: 'POST',
        body: JSON.stringify({ label: 'This device' }),
      })
      const credential = await startRegistration({
        optionsJSON: unwrapPublicKeyOptions(start.challenge) as Parameters<typeof startRegistration>[0]['optionsJSON'],
      })
      await apiFetch('/auth/passkey/register/finish', {
        method: 'POST',
        body: JSON.stringify({ ceremonyId: start.ceremonyId, credential, label: 'This device' }),
      })
      setNotice('Passkey added to your account.')
      await loadProfile()
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Passkey registration was cancelled or could not be completed.')
    } finally {
      setBusy(false)
    }
  }

  async function removePasskey(id: string) {
    setError('')
    setNotice('')
    try {
      await apiFetch(`/auth/passkey/${encodeURIComponent(id)}`, { method: 'DELETE' })
      setNotice('Passkey removed.')
      await loadProfile()
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Could not remove this passkey.')
    }
  }

  async function savePasskeyLabel(id: string) {
    setError('')
    setNotice('')
    try {
      await apiFetch(`/auth/passkey/${encodeURIComponent(id)}`, {
        method: 'PATCH',
        body: JSON.stringify({ label: labelDraft }),
      })
      setEditingId(null)
      setNotice('Passkey name updated.')
      await loadProfile()
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Could not rename this passkey.')
    }
  }

  async function revokeSession(session: SessionInfo) {
    setError('')
    setNotice('')
    try {
      const result = await apiFetch<{ ok: boolean; revokedCurrent: boolean }>(`/auth/sessions/${encodeURIComponent(session.id)}`, {
        method: 'DELETE',
      })
      if (result.revokedCurrent) {
        navigate('/login', { replace: true })
        return
      }
      setNotice(`Signed out of ${session.device}.`)
      await loadProfile()
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Could not sign out of that device.')
    }
  }

  async function revokeOtherSessions() {
    setError('')
    setNotice('')
    try {
      await apiFetch('/auth/sessions/revoke-others', { method: 'POST', body: '{}' })
      setNotice('Signed out of all other devices.')
      await loadProfile()
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Could not sign out of other devices.')
    }
  }

  async function changePassword(event: FormEvent) {
    event.preventDefault()
    setError('')
    setNotice('')
    try {
      await apiFetch('/auth/change-password', {
        method: 'POST',
        body: JSON.stringify({ currentPassword: currentPassword || undefined, newPassword }),
      })
      setCurrentPassword('')
      setNewPassword('')
      setNotice('Password changed. Sign in again to continue.')
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : 'Could not change your password.')
    }
  }

  return (
    <AuthShell eyebrow="YOUR ACCOUNT" title="Profile" intro="Manage the credentials you use to access NewtonBotics.">
      {profile ? <>
        <dl className="profile-details">
          <div><dt>Name</dt><dd>{profile.user.name || 'Not set'}</dd></div>
          <div><dt>Email</dt><dd>{profile.user.email}</dd></div>
          <div><dt>Account</dt><dd>{profile.user.accountStatus.replaceAll('_', ' ')}</dd></div>
          {profile.member && <div><dt>Student ID</dt><dd>{profile.member.studentId}</dd></div>}
        </dl>
        <section className="profile-passkeys" aria-labelledby="passkeys-heading">
          <div className="profile-section-heading">
            <div><div className="eyebrow">SIGN-IN SECURITY</div><h2 id="passkeys-heading">Passkeys</h2></div>
            <button className="primary-button compact-button" type="button" onClick={addPasskey} disabled={busy}>
              {busy ? 'Waiting for device…' : 'Add passkey'}
            </button>
          </div>
          {profile.passkeys.length === 0 ? <p className="dim">No passkeys added yet.</p> : <ul className="passkey-list">
            {profile.passkeys.map((passkey) => <li key={passkey.id}>
              {editingId === passkey.id ? <>
                <input className="passkey-label-input" aria-label="Passkey name" value={labelDraft} onChange={(event) => setLabelDraft(event.target.value)} maxLength={80} />
                <button className="text-button" type="button" onClick={() => void savePasskeyLabel(passkey.id)}>Save</button>
                <button className="text-button" type="button" onClick={() => setEditingId(null)}>Cancel</button>
              </> : <>
                <span>{passkey.label}</span>
                <div>
                  <button className="text-button" type="button" onClick={() => { setEditingId(passkey.id); setLabelDraft(passkey.label) }}>Rename</button>
                  <button className="text-button" type="button" onClick={() => void removePasskey(passkey.id)}>Remove</button>
                </div>
              </>}
            </li>)}
          </ul>}
        </section>
        <section className="profile-passkeys" aria-labelledby="sessions-heading">
          <div className="profile-section-heading">
            <div><div className="eyebrow">WHERE YOU ARE SIGNED IN</div><h2 id="sessions-heading">Active sessions</h2></div>
            {sessions.some((s) => !s.current) && (
              <button className="quiet-button compact-button" type="button" onClick={() => void revokeOtherSessions()}>
                Sign out other devices
              </button>
            )}
          </div>
          {sessions.length === 0 ? <p className="dim">No active sessions found.</p> : <ul className="passkey-list">
            {sessions.map((session) => <li key={session.id}>
              <div>
                <span><strong>{session.device}</strong>{session.current ? ' · This device' : ''}</span>
                <div className="dim">
                  {session.ip && session.ip !== 'unknown' ? `${session.ip} · ` : ''}
                  Last active {new Date(session.lastSeenAt).toLocaleString()}
                </div>
              </div>
              <button className="text-button" type="button" onClick={() => void revokeSession(session)}>
                {session.current ? 'Sign out' : 'Log out'}
              </button>
            </li>)}
          </ul>}
        </section>
        <section className="profile-password" aria-labelledby="password-heading">
          <div className="eyebrow">ACCOUNT PASSWORD</div>
          <h2 id="password-heading">Change password</h2>
          <form className="auth-form" onSubmit={changePassword}>
            <label>Current password<input type="password" autoComplete="current-password" value={currentPassword} onChange={(event) => setCurrentPassword(event.target.value)} /></label>
            <label>New password<input type="password" autoComplete="new-password" minLength={8} required value={newPassword} onChange={(event) => setNewPassword(event.target.value)} /></label>
            <button className="quiet-button" type="submit">Change password</button>
          </form>
        </section>
      </> : <p className="dim">Loading your profile…</p>}
      {notice && <p className="form-notice" role="status">{notice}</p>}
      {error && <p className="form-error" role="alert">{error}</p>}
      <p className="auth-footnote"><Link to="/">Back to NewtonBotics</Link></p>
    </AuthShell>
  )
}
