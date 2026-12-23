import { useCallback, useEffect, useState } from 'react'
import { Link } from 'react-router-dom'
import { apiFetch } from '../../api'
import { useBasket, type BasketComponent } from '../../context/BasketContext'
import { useDebouncedValue } from '../../hooks/useDebouncedValue'

type CatalogComponent = BasketComponent & {
  description: string
  location: string
  categoryId: string
  lowStockThreshold: number
  borrowed: number
  owned: number
  hasImage: boolean
}
type Category = { id: string; name: string }
type Catalog = { components: CatalogComponent[]; categories: Category[] }

function ComponentPlaceholder({ name }: { name: string }) {
  return <div aria-hidden="true" className="component-placeholder"><svg viewBox="0 0 120 82" role="presentation"><path d="M20 64h80M30 52l14-15 14 11 13-23 19 27" /><circle cx="86" cy="24" r="5" /><path d="M25 18h19M18 27h9" /></svg><span>{name.slice(0, 1).toUpperCase()}</span></div>
}

export default function Browse() {
  const [catalog, setCatalog] = useState<Catalog>({ components: [], categories: [] })
  const [query, setQuery] = useState('')
  const appliedQuery = useDebouncedValue(query, 300)
  const [category, setCategory] = useState('')
  const [storage, setStorage] = useState('')
  const [mode, setMode] = useState('')
  const [view, setView] = useState<'grid' | 'list'>('grid')
  const [quantities, setQuantities] = useState<Record<string, number>>({})
  const [message, setMessage] = useState('')
  const [error, setError] = useState('')
  const [loading, setLoading] = useState(true)
  const { add, lines } = useBasket()

  const load = useCallback(async () => {
    const params = new URLSearchParams()
    if (appliedQuery.trim()) params.set('q', appliedQuery.trim())
    if (category) params.set('category', category)
    if (storage) params.set('storage', storage)
    if (mode) params.set('mode', mode)
    const cacheKey = `ec:catalog:${params.toString()}`
    let hasCached = false
    try {
      const cached = window.sessionStorage.getItem(cacheKey)
      if (cached) {
        const parsed = JSON.parse(cached) as { data: Catalog; at: number }
        if (parsed?.data && Date.now() - parsed.at < 30_000) {
          setCatalog(parsed.data)
          setLoading(false)
          hasCached = true
        }
      }
    } catch {
      // Ignore storage errors.
    }
    if (!hasCached) setLoading(true)
    try {
      const result = await apiFetch<Catalog>(`/components${params.size ? `?${params.toString()}` : ''}`)
      setCatalog(result)
      setError('')
      try {
        window.sessionStorage.setItem(cacheKey, JSON.stringify({ data: result, at: Date.now() }))
      } catch {
        // Ignore storage errors.
      }
    } catch {
      if (!hasCached) {
        setError('The inventory catalog could not be loaded. Sign in with an active member account and try again.')
      }
    } finally {
      setLoading(false)
    }
  }, [appliedQuery, category, mode, storage])

  useEffect(() => { void load() }, [load])

  function addToBasket(component: CatalogComponent) {
    const quantity = quantities[component.id] ?? (component.consumptionThreshold ?? 1)
    if (component.trackingMode === 'CONSUMABLE' && quantity < (component.consumptionThreshold ?? 1)) return
    add(component, quantity)
    setMessage(`${quantity} ${component.unit} of ${component.name} added to your basket.`)
  }

  return (
    <main className="member-page">
      <header className="member-page-head"><div><div className="admin-eyebrow">LAB COMPONENTS</div><h1>Browse inventory</h1><p>Find a part, check its availability, and choose the right next step.</p></div><Link className="admin-button primary basket-link" to="/review"><span className="basket-link-label">Review basket</span><span aria-label={`${lines.length} items`} className="basket-count">{lines.length}</span></Link></header>
      {message && <p className="admin-message" role="status">{message}</p>}
      {error && <p className="admin-message error" role="alert">{error}</p>}
      <section aria-label="Catalog filters" className="member-filter-bar">
        <label className="catalog-search-label"><span>Search inventory</span><input aria-label="Search inventory" onChange={(event) => setQuery(event.target.value)} placeholder="Part, description, or location" value={query} /></label>
        <label>Category<select aria-label="Filter category" onChange={(event) => setCategory(event.target.value)} value={category}><option value="">All categories</option>{catalog.categories.map((item) => <option key={item.id} value={item.id}>{item.name}</option>)}</select></label>
        <label>Storage<select aria-label="Filter storage" onChange={(event) => setStorage(event.target.value)} value={storage}><option value="">All storage</option><option value="OPEN">Open shelf</option><option value="LOCKED">Locked cabinet</option></select></label>
        <label>Type<select aria-label="Filter component type" onChange={(event) => setMode(event.target.value)} value={mode}><option value="">All types</option><option value="RETURNABLE">Returnable</option><option value="CONSUMABLE">Consumable</option></select></label>
      </section>
      {!loading && !error && <div className="catalog-results-bar"><p aria-live="polite">{catalog.components.length} {catalog.components.length === 1 ? 'component' : 'components'} found</p><div aria-label="Catalog display mode" className="catalog-view-toggle" role="group"><button aria-pressed={view === 'grid'} onClick={() => setView('grid')} type="button"><span className="view-grid-icon" aria-hidden="true">▦</span><span>Grid</span></button><button aria-pressed={view === 'list'} onClick={() => setView('list')} type="button"><span className="view-list-icon" aria-hidden="true">☷</span><span>List</span></button></div></div>}
      {loading ? <p className="member-empty-state">Loading components…</p> : catalog.components.length === 0 ? <p className="member-empty-state">No components match these filters.</p> : <section aria-label="Inventory components" className={view === 'list' ? 'component-grid is-list' : 'component-grid'}>
        {catalog.components.map((component) => {
          const quantity = quantities[component.id] ?? (component.consumptionThreshold ?? 1)
          const inBasket = lines.find((line) => line.id === component.id)
          const threshold = component.consumptionThreshold ?? 1
          const actionDisabled = component.trackingMode === 'CONSUMABLE'
            ? quantity < threshold || quantity > component.available
            : component.storageType === 'OPEN' && (component.available < 1 || quantity > component.available)
          return <article className="component-card" key={component.id}>
            <div className="component-image-wrap">{component.hasImage && <img alt={`${component.name} component`} decoding="async" height="360" loading="lazy" onError={(event) => { event.currentTarget.hidden = true }} src={`/api/components/${component.id}/image`} width="640" />}<ComponentPlaceholder name={component.name} /></div>
            <div className="component-card-body"><div className="component-card-topline"><span className="component-category">{component.categoryName}</span><span className={component.storageType === 'LOCKED' ? 'admin-pill warning' : 'admin-pill'}>{component.storageType === 'LOCKED' ? 'LOCKED' : 'OPEN SHELF'}</span></div><h2>{component.name}</h2><p className="component-description">{component.description || 'No component description provided.'}</p><p className="component-availability"><strong>{component.available}</strong> available · {component.unit}</p><p className="component-location">{component.location || 'Location not set'}</p>{component.trackingMode === 'CONSUMABLE' && <span className="component-threshold">Consumable · minimum take {threshold} {component.unit}</span>}
              <div className="component-add-row"><label>Quantity<input aria-label={`Quantity for ${component.name}`} min="1" onChange={(event) => setQuantities({ ...quantities, [component.id]: Number(event.target.value) })} type="number" value={quantity} /></label><button className="admin-button primary" disabled={actionDisabled} onClick={() => addToBasket(component)} type="button">{inBasket ? 'Update basket' : component.storageType === 'LOCKED' ? 'Request' : 'Add'}</button></div>
              {component.available < 1 && (component.storageType === 'OPEN' || component.trackingMode === 'CONSUMABLE') && <span className="component-validation-note">Out of stock — ask an admin to add stock.</span>}
              {component.trackingMode === 'CONSUMABLE' && component.available >= 1 && quantity < threshold && <span className="component-validation-note">Quantity must meet the minimum take.</span>}
            </div>
          </article>
        })}
      </section>}
    </main>
  )
}
