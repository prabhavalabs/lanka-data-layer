// "About this data" at the foot of the page. STUB (wave 1, agent E): seven accordion items with live counts and photo credits.
import type { Instrument, Structure } from '@/api/civic'
import type { MergedTerm } from './shared'

export type AboutDataProps = {
  instruments: Instrument[]
  structure?: Structure
  terms: MergedTerm[]
}

export function AboutData(_props: AboutDataProps) {
  return (
    <section id="about" className="mt-16 scroll-mt-24 border-t border-line pt-8" aria-labelledby="about-h">
      <h2 id="about-h" className="t-h3">
        About this data
      </h2>
      <div className="mt-3 grid max-w-[78ch] gap-3 text-sm leading-relaxed text-ink2">
        <p>
          Under Article 44 of the Constitution the President sets out, by extraordinary gazette, each minister’s subjects and functions and the departments, statutory institutions and public corporations in their charge. A <strong className="font-semibold text-ink">full list</strong> sets out every ministry; a <strong className="font-semibold text-ink">change</strong> edits a named full list from a stated day.
        </p>
        <p>
          We read the lists from the archived gazette PDFs and apply changes in date order. A change is applied only when the item or ministry it names is there, and when its printed number and wording agree; otherwise the gazette waits for a person to check it, and the page says so. Every institution links to the gazette page it is printed on.
        </p>
      </div>
    </section>
  )
}
