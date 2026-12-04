import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { Logo } from '@/components/common/bits'
import { ARCHIVE_URL } from '@/lib/legal'
import { FooterSkyline } from './FooterSkyline'
import { LanguageLinks } from './LanguageSwitcher'

// heading key, then [label key, href]: keys are under `footer.` in the shell namespace
const COLS = [
  { h: 'product', links: [['exploreMap', '/explore'], ['areaProfiles', '/area/LK11'], ['dataCatalogue', '/data'], ['indicators', '/explore']] },
  { h: 'developers', links: [['restApi', '/developers#rest'], ['mcpServer', '/developers#mcp'], ['cli', '/developers#cli'], ['bulkDownloads', '/data']] },
  { h: 'project', links: [['method', '/developers'], ['credits', '/credits'], ['archive', ARCHIVE_URL], ['status', '/data']] },
  { h: 'legal', links: [['terms', '/terms'], ['privacy', '/terms#privacy'], ['licensing', '/terms#licensing'], ['takedown', '/terms#takedown']] },
] as const

export function Footer() {
  const { t } = useTranslation('shell')
  const { t: tc } = useTranslation()
  return (
    <footer className="relative">
      <FooterSkyline />
      <div className="bg-bg2/40">
      <div className="mx-auto max-w-[1240px] px-5 pt-9 pb-10 sm:px-8 sm:pt-12">
        <div className="grid grid-cols-1 gap-10 md:grid-cols-[1.3fr_2fr]">
          <div>
            <Logo />
            <p className="mt-4 max-w-[34ch] text-sm text-ink2">{t('footer.tagline')}</p>
            <p className="mt-5 flex flex-wrap gap-x-4 gap-y-1 text-[15px] text-ink2">
              <span lang="si">ලංකා දත්ත ස්තරය</span>
              <span className="text-line2">/</span>
              <span lang="ta">லங்கா தரவு அடுக்கு</span>
            </p>
          </div>
          <div className="grid grid-cols-2 gap-8 sm:grid-cols-4">
            {COLS.map((c) => (
              <div key={c.h}>
                <div className="t-label mb-3">{t(`footer.${c.h}`)}</div>
                <ul className="space-y-2">
                  {c.links.map(([label, to]) => (
                    <li key={label}>
                      {/^https?:/.test(to) ? (
                        <a href={to} target="_blank" rel="noreferrer noopener" className="link-draw text-sm text-ink2 hover:text-ink">
                          {t(`footer.${label}`)}
                          <span className="sr-only"> {tc('opensInNewTab')}</span>
                        </a>
                      ) : (
                        <Link to={to} className="link-draw text-sm text-ink2 hover:text-ink">
                          {t(`footer.${label}`)}
                        </Link>
                      )}
                    </li>
                  ))}
                </ul>
              </div>
            ))}
          </div>
        </div>
        <div className="mt-12 flex flex-col gap-3 border-t border-line pt-5 font-mono text-[11px] text-ink3 sm:flex-row sm:items-center sm:justify-between">
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
            <span className="inline-flex items-center gap-1.5">
              <span className="size-1.5 rounded-full bg-ok" /> {t('footer.allFresh')}
            </span>
            <span>data_version 20261118.1</span>
            <span>7.8731°N 80.7718°E</span>
          </div>
          <LanguageLinks className="font-sans" />
          <div className="flex flex-wrap gap-x-4 gap-y-1">
            <Link to="/credits" className="hover:text-ink">
              {t('footer.licenceLine')}
            </Link>
          </div>
        </div>
      </div>
      </div>
    </footer>
  )
}
