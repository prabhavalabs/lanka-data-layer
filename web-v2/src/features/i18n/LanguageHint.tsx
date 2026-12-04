import { X } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { LANGS, setLanguage, useLang, type Lang } from '@/i18n'

type Offer = Exclude<Lang, 'en'>
/**
 * The offer is written in the language it offers, so it ships with the page: the Sinhala and Tamil message files are lazy chunks that an
 * English reader has not downloaded. (Same reason the language names in the switcher are plain data.)
 */
const COPY: Record<Offer, string> = {
  si: 'මෙම වෙබ් අඩවිය සිංහලෙන් කියවන්න',
  ta: 'இந்த இணையத்தளத்தைத் தமிழில் வாசிக்க',
}

const DISMISSED = 'ldl.langHint'
const STORED_LANG = 'ldl.lang'

/** The language this browser prefers, if it is Sinhala or Tamil and nothing has been chosen yet; otherwise null. */
function offered(): Offer | null {
  try {
    if (localStorage.getItem(DISMISSED) || localStorage.getItem(STORED_LANG)) return null
    if (new URLSearchParams(location.search).has('lang')) return null // a link that names a language is its own choice
  } catch {
    return null // blocked storage: do not nag on every page
  }
  for (const tag of navigator.languages?.length ? navigator.languages : [navigator.language]) {
    const base = tag?.toLowerCase().split('-')[0]
    if (base === 'si' || base === 'ta') return base
  }
  return null
}

const remember = () => {
  try {
    localStorage.setItem(DISMISSED, '1')
  } catch {
    /* private mode: the strip may come back next visit */
  }
}

/**
 * First visit, browser prefers Sinhala or Tamil, nothing stored: a one-line strip under the top bar offers the site in that language.
 * It never switches on its own (a shared English link stays English). Dismissing, or choosing, is remembered.
 */
export function LanguageHint() {
  const lang = useLang()
  const { t } = useTranslation('i18n')
  const [offer, setOffer] = useState<Offer | null>(offered)
  if (!offer || lang !== 'en') return null
  const l = LANGS.find((x) => x.code === offer)!

  const close = () => {
    remember()
    setOffer(null)
  }
  return (
    <div className="pointer-events-none fixed inset-x-0 top-[calc(max(10px,env(safe-area-inset-top))+54px)] z-40 px-3 sm:px-5">
      <div role="region" aria-label={l.native} lang={offer} className="glass pointer-events-auto mx-auto flex max-w-[1080px] flex-wrap items-center gap-x-3 gap-y-2 rounded-xl py-2 pr-2 pl-4 text-sm text-ink">
        <span className="min-w-0 flex-1 basis-56">{COPY[offer]}</span>
        <Button
          variant="brand"
          size="sm"
          lang={offer}
          onClick={() => {
            remember()
            void setLanguage(offer)
            setOffer(null)
          }}
        >
          {l.native}
        </Button>
        <Button variant="ghost" size="sm" onClick={close} aria-label={t('hint.dismiss')} title={t('hint.dismiss')} className="size-8 px-0">
          <X className="size-4" aria-hidden />
        </Button>
      </div>
    </div>
  )
}
