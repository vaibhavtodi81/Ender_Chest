import { useCallback, useEffect, useState } from 'react'
import { ApiError, apiFetch } from '../../api'
import { useBasket } from '../../context/BasketContext'

type ReturnEntry = {
  id: string
  reference: string
  checkoutReference: string
  memberName: string
  studentId: string
  componentName: string
  workingQuantity: number
  damagedQuantity: number
  acceptedWorkingQuantity: number | null
  acceptedDamagedQuantity: number | null
  status: 'PENDING' | 'ACCEPTED' | 'REJECTED'
  note: string | null
  rejectionReason: string | null
  createdAt: string
}
type Condition = { working: number; damaged: number; note: string }

export default function AdminReturns() {
  const { idempotencyKey, resetKey } = useBasket()
  const [returns, setReturns] = useState<ReturnEntry[]>([])
  const [conditions, setConditions] = useState<Record<string, Condition>>({})
  const [reasons, setReasons] = useState<Record<string, string>>({})
  const [busy, setBusy] = useState<string | null>(null)
  const [message, setMessage] = useState('')
  const [error, setError] = useState('')

  const load = useCallback(async () => {
    try {
      const result = await apiFetch<{ returns: ReturnEntry[] }>('/admin/returns')
      setReturns(result.returns)
      setError('')
    } catch {
      setError('Return records could not be loaded. Check your admin session and try again.')
    }
  }, [])

  useEffect(() => { void load() }, [load])

  function conditionFor(entry: ReturnEntry): Condition {
    return conditions[entry.id] ?? { working: entry.workingQuantity, damaged: entry.damagedQuantity, note: '' }
  }

  function updateCondition(entry: ReturnEntry, patch: Partial<Condition>) {
    resetKey('locked')
    setConditions((current) => ({ ...current, [entry.id]: { ...conditionFor(entry), ...patch } }))
  }

  async function accept(entry: ReturnEntry) {
    if (entry.status !== 'PENDING' || busy) return
    const condition = conditionFor(entry)
    if (condition.working + condition.damaged < 1) {
      setError('Accept at least one working or damaged item.')
      return
    }
    setBusy(entry.id)
    setError('')
    try {
      await apiFetch(`/admin/returns/${entry.id}/accept`, {
        method: 'POST',
        body: JSON.stringify({
          workingQuantity: condition.working,
          damagedQuantity: condition.damaged,
          ...(condition.note.trim() ? { note: condition.note.trim() } : {}),
          idempotencyKey: idempotencyKey('locked'),
        }),
      })
      resetKey('locked')
      setMessage(`Accepted return ${entry.reference}.`)
      await load()
    } catch (reason) {
      setError(reason instanceof ApiError ? `${reason.code}: ${reason.message}` : 'The acceptance result is uncertain. Retry without changing the condition counts, or edit them to start a new attempt.')
    } finally {
      setBusy(null)
    }
  }

  async function reject(entry: ReturnEntry) {
    const reason = reasons[entry.id]?.trim() ?? ''
    if (!reason || entry.status !== 'PENDING' || busy) return
    setBusy(entry.id)
    setError('')
    try {
      await apiFetch(`/admin/returns/${entry.id}/reject`, { method: 'POST', body: JSON.stringify({ reason }) })
      setMessage(`Rejected return ${entry.reference}.`)
      await load()
    } catch (cause) {
      setError(cause instanceof ApiError ? `${cause.code}: ${cause.message}` : 'The return could not be rejected.')
    } finally {
      setBusy(null)
    }
  }

  return (
    <>
      <header className="admin-page-head"><div><div className="admin-eyebrow">PHYSICAL CUSTODY</div><h1>Return decisions</h1><p>Inspect submitted returns and record the confirmed condition.</p></div></header>
      {message && <div className="admin-message" role="status">{message}</div>}
      {error && <div className="admin-message error" role="alert">{error}</div>}
      <section className="admin-card">
        {returns.length === 0 ? <p className="admin-muted">No return entries have been submitted.</p> : <div className="admin-table-wrap"><table className="admin-table"><thead><tr><th>Member and item</th><th>Submitted</th><th>Status</th><th>Decision</th></tr></thead><tbody>{returns.map((entry) => {
          const condition = conditionFor(entry)
          const rejectionReason = reasons[entry.id] ?? ''
          return <tr key={entry.id}><td><strong>{entry.componentName}</strong><span className="admin-cell-subtitle">{entry.memberName} · {entry.studentId}</span><span className="admin-cell-subtitle">{entry.checkoutReference} · {entry.reference}</span>{entry.note && <span className="admin-cell-subtitle">Member note: {entry.note}</span>}</td><td>{entry.workingQuantity} working · {entry.damagedQuantity} damaged</td><td><span className={entry.status === 'PENDING' ? 'admin-pill warning' : 'admin-pill'}>{entry.status}</span>{entry.status === 'ACCEPTED' && <span className="admin-cell-subtitle">Accepted {entry.acceptedWorkingQuantity ?? 0} working · {entry.acceptedDamagedQuantity ?? 0} damaged</span>}{entry.rejectionReason && <span className="admin-cell-subtitle">{entry.rejectionReason}</span>}</td><td>{entry.status === 'PENDING' ? <div className="return-admin-actions"><div className="return-admin-condition"><label>Working<input aria-label={`Accepted working quantity for ${entry.reference}`} disabled={busy !== null} max={entry.workingQuantity} min="0" onChange={(event) => updateCondition(entry, { working: Number(event.target.value) })} type="number" value={condition.working} /></label><label>Damaged<input aria-label={`Accepted damaged quantity for ${entry.reference}`} disabled={busy !== null} max={entry.damagedQuantity} min="0" onChange={(event) => updateCondition(entry, { damaged: Number(event.target.value) })} type="number" value={condition.damaged} /></label></div><label>Condition note<input disabled={busy !== null} maxLength={500} onChange={(event) => updateCondition(entry, { note: event.target.value })} placeholder="Optional" value={condition.note} /></label><div className="admin-row-actions"><button className="admin-button compact-admin-button primary" disabled={busy !== null || condition.working + condition.damaged < 1 || condition.working > entry.workingQuantity || condition.damaged > entry.damagedQuantity} onClick={() => void accept(entry)} type="button">{busy === entry.id ? 'Saving…' : 'Accept'}</button><input aria-label={`Rejection reason for ${entry.reference}`} disabled={busy !== null} maxLength={500} onChange={(event) => setReasons({ ...reasons, [entry.id]: event.target.value })} placeholder="Reason to reject" value={rejectionReason} /><button className="admin-button compact-admin-button danger" disabled={busy !== null || !rejectionReason.trim()} onClick={() => void reject(entry)} type="button">Reject</button></div></div> : <span className="admin-muted">Decision recorded</span>}</td></tr>
        })}</tbody></table></div>}
      </section>
    </>
  )
}
