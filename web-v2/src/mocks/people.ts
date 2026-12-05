// SAMPLE ministers for the Government page, used while the engine's ministers endpoints are not reachable.
//
// A handful of real appointments (Gazettes 2411/10, 2412/23, 2457/36), enough to show every layout. It is not the record:
// the live API holds the full list. `src/api/civic.ts` flags everything from here as `sample` and the page marks it.
import { localProblem } from '@/api/http'
import type { Family, FamilyGap, FamilyPeriod, FamilyTenures, Holder, Offices, OfficeKind, Person, PortfolioHolders, PresidentTerm, StructurePortfolio, Tenure } from '@/api/civic'

const initialsOf = (name: string) => name.split(/\s+/).filter((w) => /^[A-Z]/.test(w)).map((w) => w[0]).join('').slice(0, 2)
const slug = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/(^-|-$)/g, '')

const ev = (doc: string, page: number, quote: string) => ({ doc_id: `gze-${doc.replace('/', '-')}`, number: doc, page, quote })

type Spec = {
  /** matched against the ministry's short title, lower case */
  match: string
  family: string
  label: string
  state: 'person' | 'president' | 'none'
  who?: { key: string; name: string; short: string }
  /** the minister resigned on this day (the ministry is vacant after it) */
  until?: string
}

const SPECS: Spec[] = [
  { match: 'defence', family: 'defence', label: 'Defence', state: 'none' },
  { match: 'finance', family: 'finance-and-planning', label: 'Finance, Planning and Economic Development', state: 'president' },
  { match: 'energy', family: 'power-and-energy', label: 'Energy', state: 'person', who: { key: 'punya-sri-kumara-jayakodi', name: 'Punya Sri Kumara Jayakodi', short: 'P. Jayakodi' } },
  { match: 'education', family: 'education', label: 'Education, Higher Education and Vocational Education', state: 'person', who: { key: 'harini-amarasuriya', name: 'Harini Amarasuriya', short: 'Amarasuriya' } },
  { match: 'health', family: 'health', label: 'Health and Mass Media', state: 'person', who: { key: 'nalinda-jayatissa', name: 'Nalinda Jayatissa', short: 'N. Jayatissa' } },
  { match: 'transport', family: 'transport', label: 'Transport, Highways, Ports and Civil Aviation', state: 'person', who: { key: 'bimal-niroshan-rathnayaka', name: 'Bimal Niroshan Rathnayaka', short: 'B. Rathnayaka' }, until: '2025-10-10' },
  { match: 'digital economy', family: 'digital-economy', label: 'Digital Economy', state: 'president' },
  { match: 'public security', family: 'public-security', label: 'Public Security and Parliamentary Affairs', state: 'person', who: { key: 'ananda-wijepala', name: 'Ananda Wijepala', short: 'A. Wijepala' } },
  { match: 'foreign affairs', family: 'foreign-affairs', label: 'Foreign Affairs, Foreign Employment and Tourism', state: 'person', who: { key: 'vijitha-herath', name: 'Vijitha Herath', short: 'V. Herath' } },
  { match: 'technology', family: 'technology', label: 'Technology', state: 'none' },
]

const PRESIDENT = { key: 'anura-kumara-dissanayake', name: 'Anura Kumara Dissanayake', short: 'Dissanayake' }
const APPOINTED = '2024-11-18'
/** the day the President's list of ministers was gazetted: before it the President held every ministry */
const START = '2024-09-24'

const specOf = (shortTitle: string) => SPECS.find((s) => shortTitle.toLowerCase().includes(s.match))

function holder(who: { key: string; name: string; short: string }, kind: OfficeKind, officeKey: string, title: string, from: string, to: string | null, extra: Partial<Holder> = {}): Holder {
  return {
    person_key: who.key,
    name: who.name,
    short_name: who.short,
    initials: initialsOf(who.name),
    portrait: null,
    office_key: officeKey,
    office_kind: kind,
    title_printed: title,
    from,
    to,
    basis: 'appointed',
    ended_by: to ? 'resigned' : null,
    evidence: ev('2411/10', 1, `${who.name} - ${title}`),
    end_evidence: to ? ev('2457/36', 1, `${who.name} - ${title}`) : null,
    evidence_url: null,
    verified: true,
    status: 'validated',
    contested: false,
    note: null,
    ...extra,
  }
}

/** The ministers, deputies and the rest for one ministry on one day. */
export function holdersFor(p: Pick<StructurePortfolio, 'short_title' | 'title' | 'portfolio_key'>, at: string): PortfolioHolders {
  const short = p.short_title ?? p.title
  const spec = specOf(short)
  const family = spec?.family ?? slug(short)
  const base = { other_holders: [], last_holder: null, deputies: [], state_ministers: [], non_cabinet_ministers: [], secretary: null, family_key: family }
  const asPresident = (): PortfolioHolders => ({ ...base, holder_state: 'held_by_president', holder: holder(PRESIDENT, 'cabinet_minister', `minister:${p.portfolio_key}`, p.title, '2024-11-18', null, { note: "In the President's charge (Article 44)." }) })
  if (at < START) return { ...base, holder_state: 'not_covered', holder: null }
  if (at < APPOINTED) return asPresident()
  if (!spec || spec.state === 'none') return { ...base, holder_state: 'none_found', holder: null }
  if (spec.state === 'president') return asPresident()
  const who = spec.who!
  const office = `minister:${p.portfolio_key}`
  if (spec.until && at >= spec.until) return { ...base, holder_state: 'vacant', holder: null, last_holder: holder(who, 'cabinet_minister', office, p.title, APPOINTED, spec.until) }
  return { ...base, holder_state: 'known', holder: holder(who, 'cabinet_minister', office, p.title, APPOINTED, null) }
}

const DEPUTY = { key: 'janith-ruwan-kodithuwakku', name: 'Janith Ruwan Kodithuwakku', short: 'J. Kodithuwakku' }
const UNMATCHED = { key: 'tikiri-bandalage-sarath', name: 'Tikiri Bandalage Sarath', short: 'T. Sarath' }
const deputy = (who: typeof DEPUTY, title: string, from: string) => holder(who, 'deputy_minister', `deputy-minister:${slug(title)}`, `Deputy Minister of ${title}`, from, null, { evidence: ev('2412/23', 2, `${who.name} - Deputy Minister of ${title}`) })

export const mockPeople = {
  holdersFor,

  offices(at: string, portfolios: StructurePortfolio[], president: PresidentTerm | null): Offices {
    const covered = at >= START
    const withHolder = portfolios.filter((p) => ['known', 'held_by_president'].includes(holdersFor(p, at).holder_state)).length
    return {
      at,
      president: president ? holder({ key: president.person_key, name: president.name, short: president.short_name }, 'head_of_state', 'president', 'President', president.from, null, { basis: president.basis, evidence: president.evidence }) : null,
      prime_minister: null,
      deputy_ministers: at >= '2024-11-21' ? [deputy(DEPUTY, 'Ports and Civil Aviation', '2024-11-21')] : [],
      state_ministers: [],
      secretaries: [],
      unmatched: { deputy_ministers: at >= '2025-10-10' ? [deputy(UNMATCHED, 'Housing, Construction and Water Supply', '2025-10-10')] : [], state_ministers: [] },
      coverage: { from: START, ministries: covered ? portfolios.length : 0, with_holder: covered ? withHolder : 0, needs_review: 0 },
    }
  },

  families(): Family[] {
    return SPECS.map((s) => ({ family_key: s.family, label: s.label, current: true, titles: [s.label], from: '2024-09-27', to: null }))
  },

  familyTenures(key: string): FamilyTenures {
    const spec = SPECS.find((s) => s.family === key)
    if (!spec) throw localProblem('not_found', `No such family: ${key}`)
    const title = `Minister of ${spec.label}`
    const periods: FamilyPeriod[] = [{ from: '2024-09-27', to: null, title_printed: title, portfolio_key: slug(spec.label), doc_id: 'gze-2403-53', page: null }]
    const tenures: Holder[] = []
    const gaps: FamilyGap[] = []
    const office = `minister:${slug(spec.label)}`
    if (spec.state === 'person' && spec.who) {
      tenures.push(holder(spec.who, 'cabinet_minister', office, title, APPOINTED, spec.until ?? null, { portfolio_key: slug(spec.label), family_key: key, office_title: title }))
      if (spec.until) {
        // the same person, back to back, under the renamed ministry (Gazette 2457/36)
        const renamed = 'Minister of Transport, Highways and Urban Development'
        periods[0].to = spec.until
        periods.push({ from: spec.until, to: null, title_printed: renamed, portfolio_key: 'transport-highways-and-urban-development', doc_id: 'gze-2457-36', page: 2 })
        tenures.push(holder(spec.who, 'cabinet_minister', 'minister:transport-highways-and-urban-development', renamed, spec.until, null, { evidence: ev('2457/36', 2, `${spec.who.name} - ${renamed}`), portfolio_key: 'transport-highways-and-urban-development', family_key: key, office_title: renamed }))
      }
    } else if (spec.state === 'president') {
      tenures.push(holder(PRESIDENT, 'cabinet_minister', office, title, APPOINTED, null, { portfolio_key: slug(spec.label), family_key: key, office_title: title }))
    }
    if (key === 'transport') tenures.push(deputy(DEPUTY, 'Ports and Civil Aviation', '2024-11-21'))
    return { family_key: key, label: spec.label, periods, tenures, gaps }
  },

  /** A person who appears in the sample ministers, as `/persons/{key}` returns them; null when the key is not one of them. */
  person(key: string): Person | null {
    const all = SPECS.filter((s) => s.who?.key === key)
    const who = all[0]?.who ?? (key === DEPUTY.key ? DEPUTY : key === PRESIDENT.key ? PRESIDENT : null)
    if (!who) return null
    const tenures: Tenure[] = []
    for (const s of all) {
      const ft = mockPeople.familyTenures(s.family).tenures.filter((t) => t.person_key === key)
      for (const t of ft)
        tenures.push({
          office_key: t.office_key,
          title: t.title_printed ?? t.office_key,
          from: t.from,
          to: t.to,
          basis: t.basis,
          ended_by: t.ended_by,
          party: null,
          election: null,
          contested: false,
          evidence: t.evidence,
          end_evidence: t.end_evidence,
          evidence_url: null,
          see_also: [],
          verified: true,
          note: null,
          office_kind: t.office_kind,
          portfolio_key: t.portfolio_key ?? null,
          family_key: s.family,
          title_printed: t.title_printed,
          short_title: null,
          status: 'validated',
        })
    }
    if (key === DEPUTY.key) {
      const t = deputy(DEPUTY, 'Ports and Civil Aviation', '2024-11-21')
      tenures.push({ office_key: t.office_key, title: t.title_printed ?? '', from: t.from, to: null, basis: 'appointed', ended_by: null, party: null, election: null, contested: false, evidence: t.evidence, end_evidence: null, evidence_url: null, see_also: [], verified: true, note: null, office_kind: 'deputy_minister', portfolio_key: null, family_key: 'transport', title_printed: t.title_printed, short_title: null, status: 'validated' })
    }
    tenures.sort((a, b) => a.from.localeCompare(b.from))
    return {
      person_key: key,
      name: who.name,
      short_name: who.short,
      aliases: [who.name],
      initials: initialsOf(who.name),
      portrait: null,
      elections: [],
      tenures,
      current: [],
      first_gazetted: tenures[0]?.from ?? null,
    }
  },
}
