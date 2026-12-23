import { useCallback, useEffect, useState } from 'react'
import { ApiError, apiFetch } from '../../api'
import { useBasket } from '../../context/BasketContext'

type RequestItem = { componentId: string; componentName: string; unit: string; quantity: number }
type RequestRecord = {
  id: string
  reference: string
  memberId: string
  memberName: string
  status: 'PENDING' | 'CONFIRMED' | 'REJECTED' | 'CANCELLED'
  rejectionReason: string | null
  createdAt: string
  linkedCheckoutReference: string | null
  items: RequestItem[]
}
type DecisionDraft = { overrideOverdue: boolean; overrideReason: string; rejectReason: string }

export default function AdminRequests() {
  const { idempotencyKey, resetKey } = useBasket()
  const [requests, setRequests] = useState<RequestRecord[]>([])
  const [drafts, setDrafts] = useState<Record<string, DecisionDraft>>({})
  const [busy, setBusy] = useState<string | null>(null)
  const [message, setMessage] = useState('')
  const [error, setError] = useState('')

  const load = useCallback(async () => {
    try {
      const result = await apiFetch<{ requests: RequestRecord[] }>('/admin/requests')
      setRequests(result.requests)
      setError('')
    } catch {
      setError('Requests could not be loaded. Check your administrator session and try again.')
    }
  }, [])

  useEffect(() => { void load() }, [load])

  function draftFor(entry: RequestRecord): DecisionDraft {
    return drafts[entry.id] ?? { overrideOverdue: false, overrideReason: '', rejectReason: '' }
  }

  function updateDraft(entry: RequestRecord, patch: Partial<DecisionDraft>) {
    if ('overrideOverdue' in patch || 'overrideReason' in patch) resetKey('locked')
    setDrafts((current) => ({ ...current, [entry.id]: { ...draftFor(entry), ...patch } }))
  }

  async function confirm(entry: RequestRecord) {
    const draft = draftFor(entry)
    if (entry.status !== 'PENDING' || busy) return
    if (draft.overrideOverdue && !draft.overrideReason.trim()) {
      setError('Enter a reason before confirming with an overdue override.')
      return
    }
    setBusy(entry.id)
    setError('')
    setMessage('')
    try {
      const result = await apiFetch<{ checkoutReference: string }>(`/admin/requests/${entry.id}/confirm`, {
        method: 'POST',
        body: JSON.stringify({
          idempotencyKey: idempotencyKey('locked'),
          overrideOverdue: draft.overrideOverdue,
          ...(draft.overrideOverdue ? { overrideReason: draft.overrideReason.trim() } : {}),
        }),
      })
      resetKey('locked')
      setMessage(`Request ${entry.reference} was handed over under checkout ${result.checkoutReference}.`)
      await load()
    } catch (reason) {
      setError(reason instanceof ApiError ? `${reason.code}: ${reason.message}` : 'The handover result is uncertain. Retry without changing the options, or edit them to start a new attempt.')
    } finally {
      setBusy(null)
    }
  }

  async function reject(entry: RequestRecord) {
    const reason = draftFor(entry).rejectReason.trim()
    if (!reason || entry.status !== 'PENDING' || busy) return
    setBusy(entry.id)
    setError('')
    setMessage('')
    try {
      await apiFetch(`/admin/requests/${entry.id}/reject`, { method: 'POST', body: JSON.stringify({ reason }) })
      setMessage(`Request ${entry.reference} was rejected.`)
      await load()
    } catch (cause) {
      setError(cause instanceof ApiError ? `${cause.code}: ${cause.message}` : 'The request could not be rejected.')
    } finally {
      setBusy(null)
    }
  }

  return (
    <>
      <header className="admin-page-head"><div><div className="admin-eyebrow">LOCKED ITEM REQUESTS</div><h1>Request decisions</h1><p>Review requested quantities and confirm handovers from any signed-in admin session.</p></div></header>
      {message && <div className="admin-message" role="status">{message}</div>}
      {error && <div className="admin-message error" role="alert">{error}</div>}
      <section className="admin-card">
        {requests.length === 0 ? <p className="admin-muted">No locked item requests have been submitted.</p> : <div className="returns-list">{requests.map((entry) => {
          const draft = draftFor(entry)
          return <article className="return-line-card" key={entry.id}>
            <div className="return-line-heading"><div><span className="admin-eyebrow">{entry.reference} · {entry.memberName}</span><h2>Requested items</h2></div><span className={entry.status === 'PENDING' ? 'admin-pill warning' : 'admin-pill'}>{entry.status}</span></div>
            <p className="admin-muted">Submitted {new Date(entry.createdAt).toLocaleString()}</p>
            <ul className="member-history-list">{entry.items.map((item) => <li key={item.componentId}><strong>{item.componentName}</strong><span className="admin-cell-subtitle">{item.quantity} {item.unit}</span></li>)}</ul>
            {entry.linkedCheckoutReference && <p className="admin-message">Checkout {entry.linkedCheckoutReference}</p>}
            {entry.rejectionReason && <p className="admin-message error">Reason: {entry.rejectionReason}</p>}
            {entry.status === 'PENDING' ? <div className="return-admin-actions">
              <label className="request-override-check"><input checked={draft.overrideOverdue} disabled={busy !== null} onChange={(event) => updateDraft(entry, { overrideOverdue: event.target.checked })} type="checkbox" /> Override an overdue-loan block</label>
              {draft.overrideOverdue && <label>Override reason<input disabled={busy !== null} maxLength={500} onChange={(event) => updateDraft(entry, { overrideReason: event.target.value })} placeholder="Reason required and recorded in the audit log" value={draft.overrideReason} /></label>}
              <div className="admin-row-actions"><button className="admin-button compact-admin-button primary" disabled={busy !== null || (draft.overrideOverdue && !draft.overrideReason.trim())} onClick={() => void confirm(entry)} type="button">{busy === entry.id ? 'Saving…' : 'Confirm handover'}</button><input aria-label={`Rejection reason for ${entry.reference}`} disabled={busy !== null} maxLength={500} onChange={(event) => updateDraft(entry, { rejectReason: event.target.value })} placeholder="Reason to reject" value={draft.rejectReason} /><button className="admin-button compact-admin-button danger" disabled={busy !== null || !draft.rejectReason.trim()} onClick={() => void reject(entry)} type="button">Reject</button></div>
            </div> : <p className="admin-muted">Decision recorded</p>}
          </article>
        })}</div>}
      </section>
    </>
  )
}
