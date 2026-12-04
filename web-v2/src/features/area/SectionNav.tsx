import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { cn } from '@/lib/utils'

export const SECTIONS = [
  { id: 'people', label: 'people' },
  { id: 'access', label: 'access' },
  { id: 'land', label: 'land' },
  { id: 'climate', label: 'climate' },
  { id: 'elections', label: 'elections' },
  { id: 'government', label: 'government' },
  { id: 'sub-units', label: 'subunits' },
] as const

/** Sticky side rail with scroll-spy (desktop only). `omit`: sections this area does not have. */
export function SectionNav({ omit = [] }: { omit?: readonly string[] }) {
  const { t } = useTranslation('area')
  const [active, setActive] = useState<string>(SECTIONS[0].id)
  const sections = SECTIONS.filter((s) => !omit.includes(s.id))
  useEffect(() => {
    const els = SECTIONS.map((s) => document.getElementById(s.id)).filter((e): e is HTMLElement => !!e)
    const io = new IntersectionObserver(
      (entries) => {
        for (const e of entries) if (e.isIntersecting) setActive(e.target.id)
      },
      { rootMargin: '-25% 0px -65% 0px' },
    )
    els.forEach((e) => io.observe(e))
    return () => io.disconnect()
  }, [])
  return (
    <nav aria-label={t('nav.onThisPage')} className="sticky top-24 hidden self-start lg:block">
      <div className="t-label mb-3 pl-3.5">{t('nav.onThisPage')}</div>
      <ol className="border-l border-line">
        {sections.map((s, i) => {
          const on = active === s.id
          return (
            <li key={s.id}>
              <a
                href={`#${s.id}`}
                aria-current={on ? 'location' : undefined}
                className={cn(
                  'relative -ml-px flex items-center gap-2.5 border-l py-[7px] pl-3.5 text-[13px] transition-colors duration-150',
                  on ? 'border-brand font-medium text-ink' : 'border-transparent text-ink2 hover:border-line2 hover:text-ink',
                )}
              >
                <span className={cn('t-num font-mono text-[10.5px]', on ? 'text-brand-ink' : 'text-ink3')}>{String(i + 1).padStart(2, '0')}</span>
                {t(`nav.${s.label}`)}
              </a>
            </li>
          )
        })}
      </ol>
    </nav>
  )
}
