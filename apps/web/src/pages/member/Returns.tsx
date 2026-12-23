import { useCallback, useEffect, useState } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { ApiError, apiFetch } from '../../api'
import { useBasket, type BasketGroup } from '../../context/BasketContext'

type Borrowing = {
  checkoutItemId: string
  checkoutReference: string
  componentId: string
  componentName: string
  storageType: 'OPEN' | 'LOCKED'
  unit: string
  checkedOutQuantity: number
  pendingReturnQuantity: number
  outstandingQuantity: number
  dueAt: string
  overdue: boolean
}
type ReturnEntry = { id: string; reference: string; componentName: string; status: string; workingQuantity: number; damagedQuantity: number; acceptedWorkingQuantity: number | null; acceptedDamagedQuantity: number | null; note: string | null }
type BorrowingData = { lines: Borrowing[]; hasOverdue: boolean }
type Draft = { working: number; damaged: number; note: string }
type Receipt = { reference: string }

function returnGroup(storageType: Borrowing['storageType']): BasketGroup {
  return storageType === 'LOCKED' ? 'locked' : 'open'
}

export default function Returns() {
  const navigate = useNavigate()
  const { clear, idempotencyKey, resetKey } = useBasket()
  const [borrowings, setBorrowings] = useState<BorrowingData | null>(null)
  const [history, setHistory] = useState<ReturnEntry[]>([])
  const [drafts, setDrafts] = useState<Record<string, Draft>>({})
  const [busy, setBusy] = useState<string | null>(null)
  const [receipt, setReceipt] = useState<Receipt | null>(null)
  const [error, setError] = useState('')

  const load = useCallback(async () => {
    try {
      const [active, previous] = await Promise.all([
        apiFetch<BorrowingData>('/me/borrowings'),
        apiFetch<{ returns: ReturnEntry[] }>('/me/returns'),
      ])
      setBorrowings(active)
      setHistory(previous.returns)
      setError('')
    } catch {
      setError('Return information could not be loaded. Sign in with your active member account and try again.')
    }
  }, [])

  useEffect(() => { void load() }, [load])

  function draftFor(line: Borrowing): Draft {
    return drafts[line.checkoutItemId] ?? { working: 0, damaged: 0, note: '' }
  }

  function updateDraft(line: Borrowing, update: Partial<Draft>) {
    resetKey(returnGroup(line.storageType))
    setDrafts((current) => ({
      ...current,
      [line.checkoutItemId]: { ...draftFor(line), ...update },
    }))
  }

  async function submit(line: Borrowing) {
    if (busy) return
    const draft = draftFor(line)
    if (draft.working + draft.damaged < 1) {
      setError('Enter at least one working or damaged item to return.')
      return
    }
    setBusy(line.checkoutItemId)
    setError('')
    const group = returnGroup(line.storageType)
    try {
      const result = await apiFetch<{ entries: Array<{ reference: string }> }>(
        line.storageType === 'LOCKED' ? '/returns/locked' : '/returns',
        {
          method: 'POST',
          body: JSON.stringify({
            lines: [{
              checkoutItemId: line.checkoutItemId,
              workingQuantity: draft.working,
              damagedQuantity: draft.damaged,
              ...(draft.note.trim() ? { note: draft.note.trim() } : {}),
            }],
            idempotencyKey: idempotencyKey(group),
          }),
        },
      )
      setReceipt({ reference: result.entries[0].reference })
      resetKey(group)
      clear()
    } catch (reason) {
      setError(reason instanceof ApiError ? `${reason.code}: ${reason.message}` : 'The return result is uncertain. Retry without changing the quantities, or edit them to start a new attempt.')
    } finally {
      setBusy(null)
    }
  }

  if (receipt) {
    return <main className="member-page"><section aria-live="polite" className="checkout-receipt-card"><div className="admin-eyebrow">RETURN RECORDED</div><h1>Return submitted</h1><p>Your return reference is ready if the lab supervisor needs it.</p><strong>{receipt.reference}</strong><button className="admin-button primary" onClick={() => navigate('/my', { replace: true })} type="button">Back to member portal</button></section></main>
  }

  return (
    <main className="member-page">
      <header className="member-page-head"><div><div className="admin-eyebrow">RETURN ITEMS</div><h1>Your current loans</h1><p>Record your returned items and their condition.</p></div><Link className="admin-button" to="/my">Back to member portal</Link></header>
      {error && <p className="admin-message error" role="alert">{error}</p>}
      <section className="admin-card member-loans-card"><h2>Active borrowings</h2>
        {!borrowings ? <p className="member-empty-state">Loading your loans…</p> : borrowings.lines.length === 0 ? <p className="member-empty-state">You have no outstanding loans.</p> : <div className="returns-list">{borrowings.lines.map((line) => {
          const draft = draftFor(line)
          const availableToReturn = Math.max(0, line.outstandingQuantity - line.pendingReturnQuantity)
          return <article className="return-line-card" key={line.checkoutItemId}>
            <div className="return-line-heading"><div><span className="admin-eyebrow">{line.checkoutReference} · {line.storageType === 'LOCKED' ? 'LOCKED CABINET' : 'OPEN SHELF'}</span><h3>{line.componentName}</h3></div><span className={line.overdue ? 'admin-pill warning' : 'admin-pill'}>{line.overdue ? 'OVERDUE' : `${line.outstandingQuantity} ${line.unit} out`}</span></div>
            <p className="admin-muted">Due {new Date(line.dueAt).toLocaleDateString()} · {line.pendingReturnQuantity} {line.unit} already pending review</p>
            {availableToReturn > 0 && <div className="return-submit-row"><label>Working<input aria-label={`Working quantity for ${line.componentName}`} disabled={busy !== null} max={availableToReturn} min="0" onChange={(event) => updateDraft(line, { working: Number(event.target.value) })} type="number" value={draft.working} /></label><label>Damaged<input aria-label={`Damaged quantity for ${line.componentName}`} disabled={busy !== null} max={availableToReturn} min="0" onChange={(event) => updateDraft(line, { damaged: Number(event.target.value) })} type="number" value={draft.damaged} /></label><label>Condition note<input disabled={busy !== null} maxLength={500} onChange={(event) => updateDraft(line, { note: event.target.value })} placeholder="Optional" value={draft.note} /></label><button className="admin-button primary" disabled={busy !== null || draft.working + draft.damaged < 1 || draft.working + draft.damaged > availableToReturn} onClick={() => void submit(line)} type="button">{busy === line.checkoutItemId ? 'Submitting…' : line.storageType === 'LOCKED' ? 'Submit locked return' : 'Record return'}</button></div>}
            {line.pendingReturnQuantity > 0 && <p className="review-next-step">{line.pendingReturnQuantity} {line.unit} is waiting for an inventory manager’s decision.</p>}
          </article>
        })}</div>}
      </section>
      <section className="admin-card member-past-history"><h2>Return decisions</h2>{history.length ? <div className="returns-list">{history.map((entry) => <article className="return-line-card" key={entry.id}><div className="return-line-heading"><div><strong>{entry.componentName}</strong><span className="admin-cell-subtitle">{entry.reference}</span></div><span className={entry.status === 'PENDING' ? 'admin-pill warning' : 'admin-pill'}>{entry.status}</span></div><p className="admin-muted">Submitted {entry.workingQuantity} working and {entry.damagedQuantity} damaged. {entry.acceptedWorkingQuantity !== null && entry.acceptedWorkingQuantity !== undefined ? `Accepted ${entry.acceptedWorkingQuantity} working and ${entry.acceptedDamagedQuantity ?? 0} damaged.` : ''}{entry.note ? ` ${entry.note}` : ''}</p></article>)}</div> : <p className="admin-muted">No return entries yet.</p>}</section>
    </main>
  )
}
