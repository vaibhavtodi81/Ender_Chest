import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react'
import { ApiError, apiFetch } from '../../api'

type Category = { id: string; name: string; active: boolean }
type Component = {
  id: string
  categoryId: string
  categoryName: string
  name: string
  description: string
  location: string
  unit: string
  trackingMode: 'RETURNABLE' | 'CONSUMABLE'
  storageType: 'OPEN' | 'LOCKED'
  consumptionThreshold: number | null
  lowStockThreshold: number
  active: boolean
  available: number
  borrowed: number
  damaged: number
  otherUnavailable: number
  owned: number
  hasImage: boolean
}
type ComponentForm = {
  categoryId: string
  name: string
  unit: string
  trackingMode: 'RETURNABLE' | 'CONSUMABLE'
  storageType: 'OPEN' | 'LOCKED'
  lowStockThreshold: string
  consumptionThreshold: string
  initialStock: string
}
type StockBucket = 'available' | 'damaged' | 'other_unavailable'
type StockMode = 'RECLASSIFY' | 'COUNT_CORRECTION'

const stockBuckets: Array<{ value: StockBucket; label: string }> = [
  { value: 'available', label: 'Available' },
  { value: 'damaged', label: 'Damaged' },
  { value: 'other_unavailable', label: 'Other unavailable' },
]

const emptyComponent: ComponentForm = {
  categoryId: '', name: '', unit: 'pieces', trackingMode: 'RETURNABLE', storageType: 'OPEN',
  lowStockThreshold: '0', consumptionThreshold: '', initialStock: '0',
}

export default function Inventory() {
  const [categories, setCategories] = useState<Category[]>([])
  const [components, setComponents] = useState<Component[]>([])
  const [categoryName, setCategoryName] = useState('')
  const [form, setForm] = useState<ComponentForm>(emptyComponent)
  const [message, setMessage] = useState('')
  const [error, setError] = useState('')

  const load = useCallback(async () => {
    try {
      const [categoryResult, componentResult] = await Promise.all([
        apiFetch<{ categories: Category[] }>('/admin/categories'),
        apiFetch<{ components: Component[] }>('/admin/components'),
      ])
      setCategories(categoryResult.categories)
      setComponents(componentResult.components)
      if (!form.categoryId && categoryResult.categories[0]) {
        setForm((current) => ({ ...current, categoryId: categoryResult.categories[0].id }))
      }
      setError('')
    } catch {
      setError('Inventory could not be loaded. Check your admin session and try again.')
    }
  }, [form.categoryId])

  useEffect(() => { void load() }, [load])

  async function createCategory(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    setMessage('')
    try {
      await apiFetch('/admin/categories', { method: 'POST', body: JSON.stringify({ name: categoryName }) })
      setCategoryName('')
      setMessage('Category created.')
      await load()
    } catch {
      setError('Category could not be created. Check that its name is unique.')
    }
  }

  async function createComponent(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    setMessage('')
    try {
      await apiFetch('/admin/components', {
        method: 'POST',
        body: JSON.stringify({
          categoryId: form.categoryId,
          name: form.name,
          unit: form.unit,
          trackingMode: form.trackingMode,
          storageType: form.trackingMode === 'CONSUMABLE' ? 'OPEN' : form.storageType,
          lowStockThreshold: Number(form.lowStockThreshold),
          consumptionThreshold: form.trackingMode === 'CONSUMABLE' ? Number(form.consumptionThreshold) : null,
          initialStock: Number(form.initialStock || 0),
        }),
      })
      setForm((current) => ({ ...emptyComponent, categoryId: current.categoryId }))
      setMessage('Component added to inventory.')
      await load()
    } catch {
      setError('Component could not be created. Check the category and tracking settings.')
    }
  }

  async function updateActive(component: Component) {
    try {
      await apiFetch(`/admin/components/${component.id}`, {
        method: 'PATCH', body: JSON.stringify({ active: !component.active }),
      })
      setMessage(component.active ? 'Component deactivated.' : 'Component activated.')
      await load()
    } catch {
      setError('Component status could not be changed. Outstanding activity can block deactivation.')
    }
  }

  return (
    <>
      <header className="admin-page-head">
        <div><div className="admin-eyebrow">STOCK CONTROL</div><h1>Inventory</h1><p>Manage categories, component details, stock, and catalog photos.</p></div>
        <a className="admin-button" href="/api/admin/export/inventory.csv">Download CSV</a>
      </header>
      {message && <div className="admin-message" role="status">{message}</div>}
      {error && <div className="admin-message error" role="alert">{error}</div>}

      <section className="admin-grid two admin-inventory-create">
        <div className="admin-card">
          <h2>Add a category</h2>
          <form className="admin-form admin-inline-form" onSubmit={createCategory}>
            <label>Category name<input required maxLength={80} value={categoryName} onChange={(event) => setCategoryName(event.target.value)} /></label>
            <button className="admin-button primary" type="submit">Create category</button>
          </form>
          {categories.length > 0 && <div className="admin-category-editors"><h3>Existing categories</h3>{categories.map((category) => <CategoryNameEditor category={category} key={category.id} onChanged={load} onError={setError} onMessage={setMessage} />)}</div>}
        </div>
        <div className="admin-card">
          <h2>Add a component</h2>
          <form className="admin-form" onSubmit={createComponent}>
            <label>Category<select required value={form.categoryId} onChange={(event) => setForm({ ...form, categoryId: event.target.value })}><option value="">Select category</option>{categories.filter((item) => item.active).map((item) => <option key={item.id} value={item.id}>{item.name}</option>)}</select></label>
            <div className="admin-form-row">
              <label>Name<input required maxLength={160} value={form.name} onChange={(event) => setForm({ ...form, name: event.target.value })} /></label>
              <label>Unit<input required maxLength={40} value={form.unit} onChange={(event) => setForm({ ...form, unit: event.target.value })} /></label>
            </div>
            <div className="admin-form-row">
              <label>Tracking<select value={form.trackingMode} onChange={(event) => setForm({ ...form, trackingMode: event.target.value as ComponentForm['trackingMode'] })}><option value="RETURNABLE">Returnable</option><option value="CONSUMABLE">Consumable</option></select></label>
              <label>Storage<select disabled={form.trackingMode === 'CONSUMABLE'} value={form.trackingMode === 'CONSUMABLE' ? 'OPEN' : form.storageType} onChange={(event) => setForm({ ...form, storageType: event.target.value as ComponentForm['storageType'] })}><option value="OPEN">Open</option><option value="LOCKED">Locked</option></select></label>
            </div>
            <div className="admin-form-row">
              <label>Available in stock<input min="0" type="number" value={form.initialStock} onChange={(event) => setForm({ ...form, initialStock: event.target.value })} /></label>
              <label>Low stock alert limit<input min="0" type="number" value={form.lowStockThreshold} onChange={(event) => setForm({ ...form, lowStockThreshold: event.target.value })} /></label>
              {form.trackingMode === 'CONSUMABLE' && <label>Use estimate quantity<input min="1" required type="number" value={form.consumptionThreshold} onChange={(event) => setForm({ ...form, consumptionThreshold: event.target.value })} /></label>}
            </div>
            <button className="admin-button primary" disabled={!form.categoryId} type="submit">Add component</button>
          </form>
        </div>
      </section>

      <section className="admin-card admin-inventory-list">
        <div className="admin-section-heading"><div><h2>Components</h2><p className="admin-muted">Current balances and catalog details.</p></div><span className="admin-pill">{components.length} total</span></div>
        {components.length === 0 ? <p className="admin-muted">No components yet. Add a category and your first component above.</p> :
          <div className="admin-table-wrap"><table className="admin-table"><thead><tr><th>Component</th><th>Type</th><th>Available</th><th>Borrowed</th><th>Damaged</th><th>Used</th><th>Owned</th><th>Status</th><th>Actions</th></tr></thead><tbody>
            {components.map((component) => <InventoryRow categories={categories} key={component.id} component={component} onToggle={() => void updateActive(component)} onChanged={load} onError={setError} onMessage={setMessage} />)}
          </tbody></table></div>}
      </section>
    </>
  )
}

function InventoryRow({ categories, component, onToggle, onChanged, onError, onMessage }: {
  categories: Category[]
  component: Component
  onToggle: () => void
  onChanged: () => Promise<void>
  onError: (message: string) => void
  onMessage: (message: string) => void
}) {
  const [quantity, setQuantity] = useState('1')
  const [reason, setReason] = useState('')
  const [receiving, setReceiving] = useState(false)
  // One key per receive payload, kept until the server gives a definitive answer, so a
  // double-click or a retry after a network blip is replayed instead of recorded twice.
  const receiveKey = useRef<{ payload: string; key: string } | null>(null)
  const [stockMode, setStockMode] = useState<StockMode>('RECLASSIFY')
  const [fromBucket, setFromBucket] = useState<StockBucket>('available')
  const [toBucket, setToBucket] = useState<StockBucket>('damaged')
  const [correctionBucket, setCorrectionBucket] = useState<StockBucket>('available')
  const [signedDelta, setSignedDelta] = useState('1')
  const [adjustReason, setAdjustReason] = useState('')
  const [adjusting, setAdjusting] = useState(false)
  const adjustmentKey = useRef<{ payload: string; key: string } | null>(null)
  const [image, setImage] = useState<File | null>(null)
  const [edit, setEdit] = useState({
    categoryId: component.categoryId,
    name: component.name,
    description: component.description,
    location: component.location,
    unit: component.unit,
    trackingMode: component.trackingMode,
    storageType: component.storageType,
    lowStockThreshold: String(component.lowStockThreshold),
    consumptionThreshold: component.consumptionThreshold === null ? '' : String(component.consumptionThreshold),
  })

  useEffect(() => {
    setEdit({
      categoryId: component.categoryId,
      name: component.name,
      description: component.description,
      location: component.location,
      unit: component.unit,
      trackingMode: component.trackingMode,
      storageType: component.storageType,
      lowStockThreshold: String(component.lowStockThreshold),
      consumptionThreshold: component.consumptionThreshold === null ? '' : String(component.consumptionThreshold),
    })
  }, [component])

  async function saveComponent(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    try {
      await apiFetch(`/admin/components/${component.id}`, {
        method: 'PATCH',
        body: JSON.stringify({
          ...edit,
          lowStockThreshold: Number(edit.lowStockThreshold),
          consumptionThreshold: edit.trackingMode === 'CONSUMABLE' ? Number(edit.consumptionThreshold) : null,
          storageType: edit.trackingMode === 'CONSUMABLE' ? 'OPEN' : edit.storageType,
        }),
      })
      onMessage(`Component details updated for ${edit.name}.`)
      await onChanged()
    } catch {
      onError(`Component details could not be saved for ${component.name}. Check its category and tracking settings.`)
    }
  }

  async function receiveStock(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (receiving) return
    const payload = `${quantity}|${reason}`
    if (receiveKey.current?.payload !== payload) receiveKey.current = { payload, key: crypto.randomUUID() }
    const idempotencyKey = receiveKey.current.key
    setReceiving(true)
    try {
      await apiFetch('/admin/stock-adjustments', {
        method: 'POST',
        body: JSON.stringify({ mode: 'RECEIVE', componentId: component.id, quantity: Number(quantity), reason, idempotencyKey }),
      })
      receiveKey.current = null
      setReason('')
      onMessage(`Stock received for ${component.name}.`)
      await onChanged()
    } catch (error) {
      // A 4xx is a definitive rejection; anything else may have reached the server, so keep the key.
      if (error instanceof ApiError && error.status < 500) receiveKey.current = null
      onError(`Stock could not be received for ${component.name}. Add a reason and a positive quantity.`)
    } finally {
      setReceiving(false)
    }
  }

  async function adjustStock(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (adjusting) return
    const adjustment = stockMode === 'RECLASSIFY'
      ? { mode: 'RECLASSIFY' as const, componentId: component.id, fromBucket, toBucket, quantity: Number(signedDelta), reason: adjustReason }
      : { mode: 'COUNT_CORRECTION' as const, componentId: component.id, bucket: correctionBucket, signedDelta: Number(signedDelta), reason: adjustReason }
    const payload = JSON.stringify(adjustment)
    if (adjustmentKey.current?.payload !== payload) {
      adjustmentKey.current = { payload, key: crypto.randomUUID() }
    }
    setAdjusting(true)
    try {
      await apiFetch('/admin/stock-adjustments', {
        method: 'POST',
        body: JSON.stringify({ ...adjustment, idempotencyKey: adjustmentKey.current.key }),
      })
      adjustmentKey.current = null
      setAdjustReason('')
      onMessage(stockMode === 'RECLASSIFY' ? `Stock reclassified for ${component.name}.` : `Stock count corrected for ${component.name}.`)
      await onChanged()
    } catch (error) {
      if (error instanceof ApiError && error.status < 500) adjustmentKey.current = null
      onError(error instanceof ApiError ? error.message : `Stock could not be adjusted for ${component.name}.`)
    } finally {
      setAdjusting(false)
    }
  }

  async function uploadImage(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!image) return
    const data = new FormData()
    data.set('file', image)
    try {
      await apiFetch(`/admin/components/${component.id}/image`, { method: 'POST', body: data })
      onMessage(`Photo updated for ${component.name}.`)
      await onChanged()
    } catch {
      onError(`Photo upload failed for ${component.name}. Use a PNG, JPEG, or WebP file up to 2 MB.`)
    }
  }

  async function deleteImage() {
    try {
      await apiFetch(`/admin/components/${component.id}/image`, { method: 'DELETE' })
      onMessage(`Photo removed for ${component.name}.`)
      await onChanged()
    } catch {
      onError(`Photo could not be removed for ${component.name}.`)
    }
  }

  const estimate = component.consumptionThreshold && component.consumptionThreshold > 0
    ? Math.floor(component.available / component.consumptionThreshold)
    : null

  return <tr>
    <td><strong>{component.name}</strong><span className="admin-cell-subtitle">{component.categoryName} · {component.location || 'No location'} · {component.unit}</span>{estimate !== null && <span className="admin-pill admin-estimate">≈ {estimate} use{estimate === 1 ? '' : 's'} estimated</span>}</td>
    <td>{component.trackingMode}<span className="admin-cell-subtitle">{component.storageType}</span></td>
    <td><strong>{component.available}</strong><span className="admin-cell-subtitle">Alert ≤ {component.lowStockThreshold}</span></td><td>{component.borrowed}</td><td>{component.damaged}</td><td>{component.otherUnavailable}</td><td>{component.owned}</td>
    <td><span className={component.active ? 'admin-pill' : 'admin-pill warning'}>{component.active ? 'Active' : 'Inactive'}</span></td>
    <td><div className="admin-row-actions">
      <button className="admin-button compact-admin-button" type="button" onClick={onToggle}>{component.active ? 'Deactivate' : 'Activate'}</button>
      <details className="admin-edit-details"><summary>Edit details</summary><form className="admin-form admin-edit-form" onSubmit={saveComponent}>
        <label>Category<select value={edit.categoryId} onChange={(event) => setEdit({ ...edit, categoryId: event.target.value })}>{categories.filter((item) => item.active).map((item) => <option key={item.id} value={item.id}>{item.name}</option>)}</select></label>
        <label>Name<input required value={edit.name} onChange={(event) => setEdit({ ...edit, name: event.target.value })} /></label>
        <div className="admin-form-row"><label>Unit<input required value={edit.unit} onChange={(event) => setEdit({ ...edit, unit: event.target.value })} /></label><label>Location<input value={edit.location} onChange={(event) => setEdit({ ...edit, location: event.target.value })} /></label></div>
        <label>Description<textarea value={edit.description} onChange={(event) => setEdit({ ...edit, description: event.target.value })} /></label>
        <div className="admin-form-row"><label>Tracking<select value={edit.trackingMode} onChange={(event) => setEdit({ ...edit, trackingMode: event.target.value as Component['trackingMode'] })}><option value="RETURNABLE">Returnable</option><option value="CONSUMABLE">Consumable</option></select></label><label>Storage<select disabled={edit.trackingMode === 'CONSUMABLE'} value={edit.trackingMode === 'CONSUMABLE' ? 'OPEN' : edit.storageType} onChange={(event) => setEdit({ ...edit, storageType: event.target.value as Component['storageType'] })}><option value="OPEN">Open</option><option value="LOCKED">Locked</option></select></label></div>
        <div className="admin-form-row"><label>Low stock threshold<input min="0" type="number" value={edit.lowStockThreshold} onChange={(event) => setEdit({ ...edit, lowStockThreshold: event.target.value })} /></label>{edit.trackingMode === 'CONSUMABLE' && <label>Use estimate quantity<input min="1" required type="number" value={edit.consumptionThreshold} onChange={(event) => setEdit({ ...edit, consumptionThreshold: event.target.value })} /></label>}</div>
        <button className="admin-button primary" type="submit">Save component</button>
      </form></details>
      <form className="admin-mini-form" onSubmit={receiveStock}><input aria-label={`Quantity received for ${component.name}`} min="1" type="number" value={quantity} onChange={(event) => setQuantity(event.target.value)} /><input aria-label={`Reason for ${component.name}`} placeholder="Reason" required value={reason} onChange={(event) => setReason(event.target.value)} /><button className="admin-button compact-admin-button" disabled={receiving} type="submit">Receive</button></form>
      <details className="admin-edit-details stock-adjust-details"><summary>Reclassify or correct count</summary><form className="admin-form admin-edit-form" onSubmit={adjustStock}>
        <label>Adjustment type<select value={stockMode} onChange={(event) => setStockMode(event.target.value as StockMode)}><option value="RECLASSIFY">Move stock between buckets</option><option value="COUNT_CORRECTION">Correct a physical count</option></select></label>
        {stockMode === 'RECLASSIFY' ? <>
          <div className="admin-form-row"><label>Move from<select value={fromBucket} onChange={(event) => { const next = event.target.value as StockBucket; setFromBucket(next); if (next === toBucket) setToBucket(stockBuckets.find((bucket) => bucket.value !== next)!.value) }}>{stockBuckets.map((bucket) => <option key={bucket.value} value={bucket.value}>{bucket.label}</option>)}</select></label><label>Move to<select value={toBucket} onChange={(event) => setToBucket(event.target.value as StockBucket)}>{stockBuckets.map((bucket) => <option disabled={bucket.value === fromBucket} key={bucket.value} value={bucket.value}>{bucket.label}</option>)}</select></label></div>
          <label>Quantity<input min="1" required type="number" value={signedDelta} onChange={(event) => setSignedDelta(event.target.value)} /></label>
          <p className="admin-muted">Moves stock without changing the owned total. Borrowed stock can’t be reclassified here.</p>
        </> : <>
          <div className="admin-form-row"><label>Bucket<select value={correctionBucket} onChange={(event) => setCorrectionBucket(event.target.value as StockBucket)}>{stockBuckets.map((bucket) => <option key={bucket.value} value={bucket.value}>{bucket.label}</option>)}</select></label><label>Signed change<input required step="1" type="number" value={signedDelta} onChange={(event) => setSignedDelta(event.target.value)} /></label></div>
          <p className="admin-muted">Enter a positive or negative change. Owned stock changes by the same amount; borrowed stock is not editable.</p>
        </>}
        <label>Reason<textarea required maxLength={500} value={adjustReason} onChange={(event) => setAdjustReason(event.target.value)} /></label>
        <button className="admin-button primary" disabled={adjusting} type="submit">{adjusting ? 'Saving…' : stockMode === 'RECLASSIFY' ? 'Reclassify stock' : 'Save count correction'}</button>
      </form></details>
      <form className="admin-mini-form" onSubmit={uploadImage}><label className="admin-file-label">Photo<input accept="image/png,image/jpeg,image/webp" aria-label={`Photo for ${component.name}`} type="file" onChange={(event) => setImage(event.target.files?.[0] ?? null)} /></label><button className="admin-button compact-admin-button" disabled={!image} type="submit">Upload</button>{component.hasImage && <button className="admin-button compact-admin-button danger" onClick={deleteImage} type="button">Remove photo</button>}</form>
    </div></td>
  </tr>
}

function CategoryNameEditor({ category, onChanged, onError, onMessage }: {
  category: Category
  onChanged: () => Promise<void>
  onError: (message: string) => void
  onMessage: (message: string) => void
}) {
  const [name, setName] = useState(category.name)
  useEffect(() => setName(category.name), [category.name])

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    try {
      await apiFetch(`/admin/categories/${category.id}`, { method: 'PATCH', body: JSON.stringify({ name }) })
      onMessage(`Category updated to ${name}.`)
      await onChanged()
    } catch {
      onError(`Category ${category.name} could not be renamed. Check that the name is unique.`)
    }
  }

  return <form className="admin-category-edit" onSubmit={save}><label><span>{category.active ? 'Active category' : 'Inactive category'}</span><input aria-label={`Category name ${category.name}`} maxLength={80} required value={name} onChange={(event) => setName(event.target.value)} /></label><button className="admin-button compact-admin-button" type="submit">Save</button></form>
}
