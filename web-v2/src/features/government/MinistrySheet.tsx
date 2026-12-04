// One ministry in full, in a side sheet (URL `m=<portfolio_key>`). STUB (wave 1, agent C): tabs for institutions, functions and laws.
import type { Structure } from '@/api/civic'
import { shortOf } from '@/api/civic'
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet'

export type MinistrySheetProps = {
  /** `portfolio_key` from the URL; null keeps the sheet closed */
  portfolioKey: string | null
  /** the structure for `at`, once loaded */
  structure?: Structure
  at: string
  onClose(): void
  /** open one institution's history */
  onEntity(key: string): void
  /** previous or next ministry in the gazette's order */
  onNavigate(portfolioKey: string): void
  /** "See what it became": open What changed between two days */
  onCompare(from: string, to: string): void
}

export function MinistrySheet({ portfolioKey, structure, onClose }: MinistrySheetProps) {
  const p = structure?.portfolios.find((x) => x.portfolio_key === portfolioKey)
  return (
    <Sheet open={!!portfolioKey} onOpenChange={(o) => !o && onClose()}>
      <SheetContent side="right" className="w-full sm:max-w-[560px]">
        <div className="p-5">
          <SheetTitle>{p ? p.title : 'Ministry'}</SheetTitle>
          <SheetDescription>{p ? `${shortOf(p)}: coming` : 'Coming'}</SheetDescription>
        </div>
      </SheetContent>
    </Sheet>
  )
}
