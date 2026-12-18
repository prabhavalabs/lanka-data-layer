// The building blocks the legal pages (Terms, Privacy) share: numbered sections, sub-headings, dash lists and the side navigation.
import { useEffect, type ReactNode } from 'react'
import { useLocation } from 'react-router'
import { Eyebrow } from '@/components/common/bits'
import { Button } from '@/components/ui/button'

/** The pages are loaded lazily, so the shell's scroll-to-hash can run before a section exists: scroll again once it does. */
export function useHashScroll() {
  const { hash } = useLocation()
  useEffect(() => {
    if (hash) document.getElementById(hash.slice(1))?.scrollIntoView()
  }, [hash])
}

export const num = (i: number) => String(i + 1).padStart(2, '0')

export function Part({ id, n, title, children }: { id: string; n: string; title: string; children: ReactNode }) {
  return (
    <section id={id} aria-labelledby={`${id}-h`} className="scroll-mt-28 border-t border-line py-12 first:border-t-0 first:pt-0 sm:py-14">
      <Eyebrow n={n}>{id}</Eyebrow>
      <h2 id={`${id}-h`} className="t-h2 mt-4 mb-6">
        {title}
      </h2>
      <div className="max-w-[72ch] min-w-0 space-y-5 text-[15px] leading-relaxed text-ink2 [&_strong]:font-medium [&_strong]:text-ink">{children}</div>
    </section>
  )
}

export function Sub({ children }: { children: ReactNode }) {
  return <h3 className="pt-2 text-[15px] font-semibold text-ink">{children}</h3>
}

export function Bullets({ items }: { items: ReactNode[] }) {
  return (
    <ul className="space-y-2.5">
      {items.map((item, i) => (
        <li key={i} className="grid grid-cols-[14px_1fr] gap-2.5">
          <span className="mt-[11px] h-px w-3.5 bg-ink3" />
          <span>{item}</span>
        </li>
      ))}
    </ul>
  )
}

/** "On this page": wraps on a phone, a sticky list beside the text on a wide screen. `footer` sits under the list on a wide screen. */
export function LegalNav({ label, items, footer }: { label: string; items: { id: string; title: string }[]; footer?: ReactNode }) {
  return (
    <nav aria-label={label} className="py-6 lg:sticky lg:top-24 lg:self-start lg:py-12">
      <div className="t-label mb-3">{label}</div>
      <ol className="flex flex-wrap gap-2 lg:block lg:space-y-0.5">
        {items.map(({ id, title }, i) => (
          <li key={id}>
            <Button asChild variant="inline">
              <a href={`#${id}`} className="pressable flex items-baseline gap-2 rounded-lg border border-line2 bg-bg2 px-3 py-1.5 text-[13px] font-medium text-ink2 outline-none hover:border-ink3 hover:text-ink focus-visible:ring-[3px] focus-visible:ring-ring/50 lg:border-transparent lg:bg-transparent lg:px-2 lg:py-1.5 lg:hover:bg-bg3/60">
                <span className="t-num font-mono text-[11px] text-ink3">{num(i)}</span>
                {title}
              </a>
            </Button>
          </li>
        ))}
      </ol>
      {footer && <p className="mt-5 hidden text-[12.5px] text-ink3 lg:block">{footer}</p>}
    </nav>
  )
}
