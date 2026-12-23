import { fireEvent, render, screen } from '@testing-library/react'
import { useEffect } from 'react'
import { MemoryRouter } from 'react-router-dom'
import { expect, it, vi } from 'vitest'
import { BasketProvider, useBasket, type BasketComponent } from '../src/context/BasketContext'
import Review from '../src/pages/member/Review'

const component: BasketComponent = {
  id: 'open-part-1',
  name: 'Servo',
  categoryName: 'Motors',
  unit: 'pieces',
  trackingMode: 'RETURNABLE',
  storageType: 'OPEN',
  consumptionThreshold: null,
  available: 3,
}

function SeededReview() {
  const { add } = useBasket()
  useEffect(() => { add(component, 1) }, [add])
  return <Review />
}

it('submits the open group with its opaque key from any signed-in session', async () => {
  sessionStorage.clear()
  const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
    if (String(input) === '/api/checkouts') {
      return new Response(JSON.stringify({
        checkoutId: 'checkout-1',
        reference: 'CHK-AB12CD34EF',
        dueAt: '2027-01-05T12:00:00Z',
        lines: [{ checkoutItemId: 'line-1', componentId: component.id, quantity: 1 }],
      }), { status: 201, headers: { 'content-type': 'application/json' } })
    }
    return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { 'content-type': 'application/json' } })
  })

  render(<BasketProvider><MemoryRouter><SeededReview /></MemoryRouter></BasketProvider>)
  fireEvent.click(await screen.findByRole('button', { name: 'Submit open checkout' }))

  expect(await screen.findByRole('heading', { name: 'Items checked out' })).toBeInTheDocument()
  expect(screen.getByText('CHK-AB12CD34EF')).toBeInTheDocument()
  const checkoutCall = fetchSpy.mock.calls.find(([input]) => String(input) === '/api/checkouts')
  expect(checkoutCall).toBeDefined()
  const requestBody = JSON.parse(String(checkoutCall?.[1]?.body))
  expect(requestBody.lines).toEqual([{ componentId: component.id, quantity: 1 }])
  expect(requestBody.idempotencyKey).toMatch(/^[\da-f-]{36}$/)
  expect(sessionStorage.length).toBe(0)
  fetchSpy.mockRestore()
})
