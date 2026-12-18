# web-v2

The Lanka Data Layer website: React 19, Vite 7, Tailwind v4, shadcn (new-york, unified `radix-ui`), react-query, react-router 7.

```bash
pnpm --filter @lanka-data-layer/web-v2 run dev     # Vite on :5183 (proxies /v2, /app, /dl, /mcp to the engine)
pnpm --filter @lanka-data-layer/web-v2 run lint    # tsc -b --noEmit
pnpm --filter @lanka-data-layer/web-v2 run build
pnpm --filter @lanka-data-layer/web-v2 run test    # i18n key check (missing / extra / unused / placeholder mismatch)
```

## Translations (English, Sinhala, Tamil)

The site is available in English, Sinhala (`si`) and Tamil (`ta`). The Sinhala and Tamil texts are **machine-translated and
unreviewed**; the footer and the language menu say so and link to the correction form (`CORRECTION_URL` in `src/lib/legal.ts`).

### How it works

- Library: `i18next` + `react-i18next` (exact-pinned). Chosen over a hand-rolled solution for plurals via `Intl.PluralRules`
  (`_one` / `_other` suffixes work for si and ta out of the box), interpolation, `<Trans>` for sentences with links or bold
  parts, namespace loading, and the typed-keys support in TypeScript.
- English lives in `src/i18n/locales/en/<namespace>.ts` and is bundled. `si` and `ta` are lazy chunks (one per language) loaded
  by `src/i18n/index.ts` together with that language's self-hosted font (`@fontsource/noto-sans-sinhala`, `@fontsource/noto-sans-tamil`;
  the CSP only allows `font-src 'self' data:`). English visitors download neither.
- Keys are typed: `t('landing:hero.title')` autocompletes and a wrong key is a compile error. The `si` and `ta` files are typed against
  the English ones (`Namespace<'landing'>`), so a missing or extra key fails `lint` and `build`.
- Language choice: `?lang=si|ta|en` (remembered), else `localStorage['ldl-lang']`, else English. `<html lang>` and `document.title`
  follow. `main.tsx` waits for the chosen language before the first render, so there is no flash of English.
- Typography per script is in the `:lang(si)` / `:lang(ta)` block at the end of `src/index.css` (line-heights, no negative tracking, display sizes).
- Namespaces: `common`, `shell` (nav, footer, command palette), `landing`, `explore`, `workspace`, `inspector`, `shared`, `catalogue`,
  `dataset`, `area`, `government`, `govdetail`, `gazettes`, `people` (ministers, person pages, the Cabinet table), `finances` (the Public finances page), `credits`, `terms`, `developers`. Add a namespace by adding it to
  `src/i18n/locales/*/index.ts` (all three languages).

### Add a string

1. Add the key to the English file of the page's namespace, `src/i18n/locales/en/<ns>.ts`. Keys are grouped by component and
   named by meaning (`hero.title`), never by their English text.
2. Add the same key to `src/i18n/locales/si/<ns>.ts` and `ta/<ns>.ts`. Use the terms in `src/i18n/glossary.md`; add a glossary row
   for any new civic term.
3. Use it:

   ```tsx
   const { t } = useTranslation('landing')          // the namespace; 'common' is the default
   <h1>{t('hero.title')}</h1>
   t('results', { count: n })                       // plurals: keys results_one / results_other
   t('area.updated', { date: fmtDate(iso) })        // numbers and dates are formatted before they go in
   <Trans t={t} i18nKey="terms.intro" components={{ 1: <Link to="/credits" /> }} />   // links inside a sentence
   ```

4. `pnpm test` fails if a key is missing in `si` or `ta`, exists only there, has different `{{placeholders}}`, or is unused in `src/`.
   Keys built dynamically (`` t(`nav.${key}`) ``) count as used by their static prefix; for anything else write
   `// i18n-used: ns:prefix.` in a comment next to the code.
5. Legal text (Terms, `/privacy`): the privacy address is `PRIVACY_EMAIL` in `src/lib/legal.ts`, the only place it may be written.
   `pnpm test` (`scripts/check-legal.mjs`) fails if it is missing or a placeholder (`.invalid`, `example.*`), if any other email address
   appears in `src/`, or if the old "21 working days" deadline comes back. The `si` and `ta` legal files are full translations marked
   `// TRANSLATION REVIEW PENDING (native speaker): legal text`; the pages show `<LegalLanguageNotice>` (English prevails).

### Numbers, dates, plurals

Never format by hand (`toFixed`, `toLocaleString('en')`, `'en-GB'`). `src/lib/format.ts` has `fmtInt`, `fmtNum(n, decimals)`,
`fmtPct`, `fmtCompact`, `fmtDate(d, 'long' | 'medium' | 'short' | 'monthYear' | 'year')`, `fmtDateTime`, `fmtRelative(seconds)` and
`fmtList` - all on `Intl` with `en-LK` / `si-LK` / `ta-LK`. They read the active language when called; a component that calls them
re-renders on a language switch as long as it uses `useTranslation` or `useLang()`.

### Data that is already in Sinhala or Tamil

Gazette titles (`{ en, si, ta }`) and admin-unit names (`name_en`, `name_si`, `name_ta`) come from the API in several languages.
Render them with `<L v={...} />` (or `useLocalizedText()` for a plain string) from `src/i18n/localized.tsx`: it picks the
reader's language when a real translation exists, otherwise English with a small `EN` marker, and sets `lang` on the text. Data that
exists only in English (most ministry names today) goes through the same component as a plain string.

### Add a language

1. Add a row to `LANGS` and a loader to `loaders` in `src/i18n/index.ts` (and the `Lang` type in `src/i18n/types.ts`); the loader imports the
   locale folder and the language's `@fontsource` CSS.
2. Copy `locales/si/` to `locales/<code>/` and translate; `tsc` lists every missing key.
3. Add a `:lang(<code>)` block to `src/index.css` for line-height and tracking, and the font to the `--font-sans` / `--font-mono` stacks.
4. Add the font package to `package.json` (exact version, OFL); the Credits page lists it automatically.
5. Add the language's native name to the switcher (it reads `LANGS`).
