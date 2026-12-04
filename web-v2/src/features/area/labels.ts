// Labels the area profile builds from ids and codes on the client (the payload carries English or machine ids); one place so every section agrees.
import type { TFunction } from 'i18next'

export type AreaT = TFunction<'area'>

/** A unit string from the payload ("people", "per km²", "min") as the reader's language; km², mm and % stay as they are. */
export function unitLabel(t: AreaT, unit: string): string {
  switch (unit) {
    case 'people':
      return t('unit.people')
    case 'households':
      return t('unit.households')
    case 'per km²':
      return t('unit.perKm2')
    case 'men per 100 women':
      return t('unit.menPer100')
    case 'min':
      return t('unit.min')
    default:
      return unit
  }
}

/** Headline tile label by id; an unknown id keeps the payload's own (English) label. */
export function headlineLabel(t: AreaT, id: string, fallback: string): string {
  switch (id) {
    case 'pop.total':
      return t('headline.population')
    case 'pop.density':
      return t('headline.density')
    case 'area.land':
      return t('headline.landArea')
    case 'sex.ratio':
      return t('headline.sexRatio')
    case 'hh.total':
      return t('headline.households')
    default:
      return fallback
  }
}

/** Standing-grid label by indicator id. */
export function rankLabel(t: AreaT, indicator: string, fallback: string): string {
  switch (indicator) {
    case 'pop.density':
      return t('rank.ind.density')
    case 'age.65plus':
      return t('rank.ind.aged65')
    case 'access.hospital.drive_min':
      return t('rank.ind.hospital')
    case 'built.share':
      return t('rank.ind.built')
    case 'veg.tree_cover':
      return t('rank.ind.tree')
    case 'rain.annual':
      return t('rank.ind.rain')
    case 'haz.flood_area_share':
      return t('rank.ind.flood')
    default:
      return fallback
  }
}

/** Land-cover class label by class id. */
export function landClassLabel(t: AreaT, id: string, fallback: string): string {
  switch (id) {
    case 'tree':
      return t('land.cls.tree')
    case 'crop':
      return t('land.cls.crop')
    case 'built':
      return t('land.cls.built')
    case 'water':
      return t('land.cls.water')
    case 'other':
      return t('land.cls.other')
    default:
      return fallback
  }
}

/** Access-row label by id. */
export function accessRowLabel(t: AreaT, id: string, fallback: string): string {
  switch (id) {
    case 'hospital':
      return t('access.row.hospital')
    case 'school':
      return t('access.row.school')
    case 'station':
      return t('access.row.station')
    case 'market':
      return t('access.row.market')
    default:
      return fallback
  }
}
