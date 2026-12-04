import { type RefObject, useEffect } from 'react'

/** True when the reader asked for less motion. Read at the moment of use, so a change in settings applies at once. */
export const prefersReducedMotion = () => typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches

/** `behavior` for a programmatic `scrollTo` / `scrollIntoView`: smooth, or instant under reduced motion. */
export const scrollBehavior = (): ScrollBehavior => (prefersReducedMotion() ? 'auto' : 'smooth')

type PanOptions = {
  /** false turns dragging and inertia off (the scroller stays native) */
  enabled?: boolean
  /** pixels of movement before a press becomes a drag; until then a plain click still reaches its target */
  threshold?: number
  /** keep gliding after release (never under reduced motion) */
  inertia?: boolean
  /** time constant of the glide, in ms */
  tau?: number
}

const NO_PAN = 'input, textarea, select, [contenteditable="true"], [data-no-pan]'

/**
 * Mouse and pen drag to pan a horizontally scrolling element, as a native scroller would on touch.
 *
 * - Touch is ignored: the browser's own momentum and rubber-banding do it (`touch-action: pan-x pan-y` on the element).
 * - A drag starts after `threshold` px; nothing is captured before that, so clicks on marks still work.
 * - The click that follows a drag is swallowed (capture phase), so releasing never selects whatever is under the pointer.
 * - Release with speed glides (velocity over the last 100ms, exponential decay), cancelled by any press, wheel or key.
 *   Off under `prefers-reduced-motion`: the drag still works, it stops on release.
 * - While dragging the element gets `data-panning="true"`, for the grabbing cursor (`pan-grab` utility).
 * - The vertical wheel is never touched.
 */
export function usePan(ref: RefObject<HTMLElement | null>, { enabled = true, threshold = 4, inertia = true, tau = 325 }: PanOptions = {}) {
  useEffect(() => {
    const el = ref.current
    if (!el || !enabled) return

    let raf = 0
    let pointerId: number | null = null
    let startX = 0
    let startScroll = 0
    let dragging = false
    let samples: { t: number; x: number }[] = []

    const stopGlide = () => {
      if (raf) cancelAnimationFrame(raf)
      raf = 0
    }

    const glide = (v0: number) => {
      const t0 = performance.now()
      const x0 = el.scrollLeft
      const tick = (now: number) => {
        const dt = now - t0
        const v = v0 * Math.exp(-dt / tau)
        const before = el.scrollLeft
        el.scrollLeft = x0 + v0 * tau * (1 - Math.exp(-dt / tau))
        // stop when slow, or when the edge stopped the scroll
        if (Math.abs(v) < 0.02 || (dt > 32 && el.scrollLeft === before)) {
          raf = 0
          return
        }
        raf = requestAnimationFrame(tick)
      }
      raf = requestAnimationFrame(tick)
    }

    const swallowClick = () => {
      const eat = (e: Event) => {
        e.stopPropagation()
        e.preventDefault()
      }
      el.addEventListener('click', eat, { capture: true, once: true })
      // if no click follows (released over something else), do not eat the next real one
      setTimeout(() => el.removeEventListener('click', eat, { capture: true }), 0)
    }

    const end = (e: PointerEvent) => {
      if (e.pointerId !== pointerId) return
      pointerId = null
      if (el.hasPointerCapture?.(e.pointerId)) el.releasePointerCapture(e.pointerId)
      el.removeAttribute('data-panning')
      if (!dragging) return
      dragging = false
      swallowClick()
      if (e.type === 'pointercancel' || !inertia || prefersReducedMotion()) return
      const now = performance.now()
      const recent = samples.filter((s) => now - s.t <= 100)
      samples = []
      if (recent.length < 2) return
      const first = recent[0]
      const last = recent[recent.length - 1]
      const dt = last.t - first.t
      if (dt <= 0 || now - last.t > 80) return // held still before letting go
      const v = (last.x - first.x) / dt
      if (Math.abs(v) >= 0.02) glide(v)
    }

    const down = (e: PointerEvent) => {
      if (e.pointerType === 'touch' || e.button !== 0 || !e.isPrimary) return
      if (el.scrollWidth <= el.clientWidth + 1) return
      if ((e.target as Element | null)?.closest?.(NO_PAN)) return
      stopGlide()
      pointerId = e.pointerId
      startX = e.clientX
      startScroll = el.scrollLeft
      dragging = false
      samples = [{ t: performance.now(), x: startScroll }]
    }

    const move = (e: PointerEvent) => {
      if (e.pointerId !== pointerId) return
      const dx = e.clientX - startX
      if (!dragging) {
        if (Math.abs(dx) < threshold) return
        dragging = true
        el.setPointerCapture?.(e.pointerId)
        el.setAttribute('data-panning', 'true')
      }
      el.scrollLeft = startScroll - dx
      const now = performance.now()
      samples.push({ t: now, x: el.scrollLeft })
      while (samples.length > 2 && now - samples[0].t > 150) samples.shift()
    }

    const noSelect = (e: Event) => {
      if (dragging) e.preventDefault()
    }
    const noDragImage = (e: Event) => {
      if (pointerId !== null) e.preventDefault()
    }

    el.addEventListener('pointerdown', down)
    el.addEventListener('pointermove', move)
    el.addEventListener('pointerup', end)
    el.addEventListener('pointercancel', end)
    el.addEventListener('selectstart', noSelect)
    el.addEventListener('dragstart', noDragImage)
    el.addEventListener('wheel', stopGlide, { passive: true })
    el.addEventListener('keydown', stopGlide)
    return () => {
      stopGlide()
      el.removeAttribute('data-panning')
      el.removeEventListener('pointerdown', down)
      el.removeEventListener('pointermove', move)
      el.removeEventListener('pointerup', end)
      el.removeEventListener('pointercancel', end)
      el.removeEventListener('selectstart', noSelect)
      el.removeEventListener('dragstart', noDragImage)
      el.removeEventListener('wheel', stopGlide)
      el.removeEventListener('keydown', stopGlide)
    }
  }, [ref, enabled, threshold, inertia, tau])
}
