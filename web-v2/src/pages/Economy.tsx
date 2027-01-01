import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Activities } from '@/features/economy/Activities'
import { CatchUp } from '@/features/economy/CatchUp'
import { Growth } from '@/features/economy/Growth'
import { YearTarget } from '@/features/economy/YearTarget'

const JUMPS = ['now', 'growth', 'activities', 'year', 'catchup'] as const

/** /economy: how fast the economy grows, which activities carry it, and how far it is from other countries. */
export default function Economy() {
  const { t } = useTranslation('economy')
  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-16 sm:px-8 sm:pt-32">
      <header className="max-w-[72ch]">
        <p className="t-label">{t('page.eyebrow')}</p>
        <h1 className="t-h1 mt-2">{t('page.title')}</h1>
        <p className="t-lead mt-3">{t('page.lead')}</p>
        <nav aria-label={t('page.jumpLabel')} className="mt-5 flex flex-wrap gap-2">
          {JUMPS.map((id) => (
            <Button asChild key={id} variant="inline">
              <a href={`#${id}`} className="pressable inline-flex h-8 items-center rounded-full border border-line2 bg-bg2/60 px-3 text-[12.5px] text-ink2 hover:text-ink">
                {t(`page.jump.${id}`)}
              </a>
            </Button>
          ))}
        </nav>
      </header>
      <Growth />
      <Activities />
      <YearTarget />
      <CatchUp />
      <section aria-labelledby="about-h" className="mt-14 max-w-[72ch] sm:mt-16">
        <h2 id="about-h" className="t-h2 !text-[clamp(1.35rem,1.1rem+1vw,1.85rem)]">
          {t('about.title')}
        </h2>
        <ul className="mt-3 flex list-disc flex-col gap-2 pl-5 text-[14px] leading-relaxed text-ink2">
          {(['season', 'provisional', 'small', 'projection'] as const).map((k) => (
            <li key={k}>{t(`about.${k}`)}</li>
          ))}
        </ul>
      </section>
    </div>
  )
}
