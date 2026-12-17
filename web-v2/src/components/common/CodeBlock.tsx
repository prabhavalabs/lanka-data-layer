import { ScrollArea } from '@/components/ui/scroll-area'
import { Button } from '@/components/ui/button'
import { Check, Copy, WrapText } from 'lucide-react'
import { Fragment, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { useCopy } from '@/lib/hooks'
import { cn } from '@/lib/utils'

type Lang = 'bash' | 'json' | 'http' | 'sql' | 'text'

const RULES: Record<Lang, [RegExp, string][]> = {
  json: [
    [/"(?:[^"\\]|\\.)*"(?=\s*:)/y, 'var(--tok-key)'],
    [/"(?:[^"\\]|\\.)*"/y, 'var(--tok-str)'],
    [/-?\d+(?:\.\d+)?(?:e[+-]?\d+)?/iy, 'var(--tok-num)'],
    [/\b(?:true|false|null)\b/y, 'var(--tok-kw)'],
    [/[{}[\],:]/y, 'var(--code-ink3)'],
  ],
  bash: [
    [/#.*/y, 'var(--tok-com)'],
    [/"(?:[^"\\]|\\.)*"|'[^']*'/y, 'var(--tok-str)'],
    [/(?<=^|\s)--?[a-zA-Z][\w-]*/y, 'var(--tok-key)'],
    [/(?<=^|\n|\|\s|^\$\s)(?:lanka|curl|npx|brew|cargo|claude|duckdb|sh|pnpm)\b/y, 'var(--tok-kw)'],
    [/https?:\/\/[^\s"']+/y, 'var(--tok-str)'],
    [/(?<=\s)\d+(?:[.,]\d+)*(?=\s|$)/y, 'var(--tok-num)'],
    [/^[$›]\s/my, 'var(--code-ink3)'],
  ],
  http: [
    [/^(?:GET|POST|PUT|DELETE)\b/my, 'var(--tok-kw)'],
    [/^[\w-]+(?=:)/my, 'var(--tok-key)'],
    [/\/v2\/[^\s?]+/y, 'var(--code-ink)'],
    [/[?&][\w.]+=/y, 'var(--tok-key)'],
    [/\b\d{3}\b/y, 'var(--tok-num)'],
  ],
  sql: [
    [/--.*/y, 'var(--tok-com)'],
    [/'[^']*'/y, 'var(--tok-str)'],
    [/\b(?:select|from|where|group by|order by|limit|join|on|as|and|or|desc|asc|sum|avg|count)\b/iy, 'var(--tok-kw)'],
    [/\b\d+(?:\.\d+)?\b/y, 'var(--tok-num)'],
  ],
  text: [],
}

type Tok = { text: string; color?: string }

function highlight(code: string, lang: Lang): Tok[] {
  const rules = RULES[lang]
  const out: Tok[] = []
  let plain = ''
  let i = 0
  const flush = () => {
    if (plain) out.push({ text: plain })
    plain = ''
  }
  outer: while (i < code.length) {
    for (const [re, color] of rules) {
      re.lastIndex = i
      const m = re.exec(code)
      if (m && m[0].length) {
        flush()
        out.push({ text: m[0], color })
        i += m[0].length
        continue outer
      }
    }
    plain += code[i++]
  }
  flush()
  return out
}

/** Tokens regrouped into lines; a token that spans a line break (a multi-line string) is split, keeping its colour. */
function toLines(toks: Tok[]): Tok[][] {
  const lines: Tok[][] = [[]]
  for (const tok of toks) {
    tok.text.split('\n').forEach((part, j) => {
      if (j > 0) lines.push([])
      if (part) lines[lines.length - 1].push({ text: part, color: tok.color })
    })
  }
  return lines
}

/** A shell prompt at the start of a line: drawn apart so wrapped text never runs back under it, and left out of a selection. */
const PROMPT = /^[$›] /

/**
 * Code, highlighted. `wrap` folds long lines inside the panel: a line breaks between words, and inside a URL or a
 * JSON value when it must, and each continuation hangs two characters in from where its line's text starts (past
 * the indent and any `$` prompt), so it reads as part of that line.
 */
export function Code({ code, lang = 'bash', className, wrap = false }: { code: string; lang?: Lang; className?: string; wrap?: boolean }) {
  const lines = toLines(highlight(code, lang))
  const block = (
    <pre
      className={cn(
        'font-mono text-[12.5px] leading-[1.7] text-code-ink',
        wrap && 'whitespace-pre-wrap [overflow-wrap:anywhere]',
        className,
      )}
    >
      <code className={cn(wrap ? 'block' : 'inline-block min-w-full')}>
        {lines.map((toks, n) => {
          const text = toks.map((t) => t.text).join('')
          const prompt = PROMPT.exec(text)?.[0].length ?? 0
          const lead = prompt + (/^\s*/.exec(text.slice(prompt))?.[0].length ?? 0)
          const hang = lead + 2
          let skip = prompt
          return (
            <span
              key={n}
              className="block min-h-[1.7em]"
              style={wrap ? { paddingLeft: `${hang}ch`, textIndent: `-${hang}ch` } : undefined}
            >
              {prompt > 0 && (
                <span aria-hidden className="select-none" style={{ color: 'var(--code-ink3)' }}>
                  {text.slice(0, prompt)}
                </span>
              )}
              {toks.map((t, k) => {
                // the prompt was drawn above: drop its characters from the tokens that held them
                let piece = t.text
                if (skip > 0) {
                  const cut = Math.min(skip, piece.length)
                  piece = piece.slice(cut)
                  skip -= cut
                }
                if (!piece) return null
                return t.color ? (
                  <span key={k} style={{ color: t.color }}>
                    {piece}
                  </span>
                ) : (
                  <Fragment key={k}>{piece}</Fragment>
                )
              })}
            </span>
          )
        })}
      </code>
    </pre>
  )
  return wrap ? block : <ScrollArea axis="horizontal">{block}</ScrollArea>
}

const iconBtn =
  'pressable grid size-6 place-items-center rounded-md text-code-ink3 transition-colors duration-150 hover:bg-code-line hover:text-code-ink focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-code-ink3'

/** Window chrome dots, macOS order: close, minimise, zoom. Decorative. */
function TrafficLights() {
  return (
    <span aria-hidden className="flex shrink-0 gap-1.5">
      <i className="size-2.5 rounded-full bg-[#ff5f57] ring-1 ring-black/10 ring-inset" />
      <i className="size-2.5 rounded-full bg-[#febc2e] ring-1 ring-black/10 ring-inset" />
      <i className="size-2.5 rounded-full bg-[#28c840] ring-1 ring-black/10 ring-inset" />
    </span>
  )
}

/** Code panel with window chrome. Follows the page theme; long lines wrap by default, or scroll (scrollbar on hover) via the toggle. The copy button always copies the original lines, unwrapped and without prompts. */
export function CodeBlock({
  code,
  lang = 'bash',
  title,
  className,
  copy = true,
  wrap: wrapDefault = true,
}: {
  code: string
  lang?: Lang
  title?: ReactNode
  className?: string
  copy?: boolean
  wrap?: boolean
}) {
  const { t } = useTranslation('dataset')
  const [copied, doCopy] = useCopy()
  const [wrap, setWrap] = useState(wrapDefault)
  return (
    <div className={cn('relative overflow-hidden rounded-xl border border-code-line bg-code-bg', className)}>
      <div className="flex h-9 items-center gap-3 border-b border-code-line pr-1.5 pl-3.5">
        <TrafficLights />
        <span className="min-w-0 flex-1 truncate font-mono text-[11.5px] text-code-ink3">{title}</span>
        <div className="flex shrink-0 items-center gap-0.5">
          <Button variant="inline"
            type="button"
            onClick={() => setWrap((w) => !w)}
            aria-pressed={wrap}
            aria-label={wrap ? t('code.scroll') : t('code.wrap')}
            title={wrap ? t('code.scroll') : t('code.wrap')}
            className={cn(iconBtn, wrap && 'bg-code-line text-code-ink')}
          >
            <WrapText className="size-3.5" />
          </Button>
          {copy && (
            <Button variant="inline"
              type="button"
              onClick={() => doCopy(code.replace(/^[$›]\s/gm, ''))}
              aria-label={copied ? t('actions.copied') : t('code.copyCode')}
              title={copied ? t('actions.copied') : t('actions.copy')}
              className={cn(iconBtn, 'relative')}
            >
              <span className={cn('absolute transition-[opacity,filter,transform] duration-200', copied ? 'scale-90 opacity-0 blur-[2px]' : 'opacity-100')}>
                <Copy className="size-3.5" />
              </span>
              <span className={cn('absolute text-[var(--tok-str)] transition-[opacity,filter,transform] duration-200', copied ? 'opacity-100' : 'scale-90 opacity-0 blur-[2px]')}>
                <Check className="size-3.5" />
              </span>
            </Button>
          )}
        </div>
      </div>
      <Code code={code} lang={lang} wrap={wrap} className="px-4 py-3.5" />
    </div>
  )
}
