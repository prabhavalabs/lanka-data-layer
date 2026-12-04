import type { Snippet as SnippetData } from '@/api/gazettes'

/** The API's segments as text and `<mark>`, never as HTML: whatever the segments contain is shown as plain text. */
export function Snippet({ snippet, className }: { snippet: SnippetData; className?: string }) {
  return (
    <p lang={snippet.lang} className={className}>
      {'“'}
      {snippet.segments.map((s, i) =>
        s.hit ? (
          <mark key={i} className="rounded-[3px] bg-brand-soft px-0.5 font-medium text-ink [box-decoration-break:clone]">
            {s.t}
          </mark>
        ) : (
          <span key={i}>{s.t}</span>
        ),
      )}
      {'”'}
    </p>
  )
}
