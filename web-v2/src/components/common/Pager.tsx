import { useTranslation } from 'react-i18next'
import { Pagination, type PaginationProps } from '@/components/ui/pagination'
import { fmtInt } from '@/lib/format'

/** The numbered pager with its words in the reader's language. `label` names what is paged ("Pages of results" by default). */
export function Pager({ label, ...props }: Omit<PaginationProps, 'labels'> & { label?: string }) {
  const { t } = useTranslation()
  return (
    <Pagination
      labels={{
        nav: label ?? t('pagination.label'),
        previous: t('previous'),
        next: t('next'),
        page: (n) => t('pagination.page', { n: fmtInt(n) }),
        current: (n) => t('pagination.current', { n: fmtInt(n) }),
        status: (page, pages) => t('pagination.status', { page: fmtInt(page), pages: fmtInt(pages) }),
        number: fmtInt,
      }}
      {...props}
    />
  )
}
