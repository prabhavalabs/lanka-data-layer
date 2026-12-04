import type { Namespace } from '../../types'

const catalogue: Namespace<'catalogue'> = {
  hero: {
    eyebrow: 'දත්ත නාමාවලිය',
    title: 'සෑම දත්ත කට්ටලයක්ම, එහි බලපත්‍රය සහ සීමා සමගින්.',
    lead_one: 'නිල p-කේත හෝ සම්මත ජාලකය අනුව සකස් කළ දත්ත කට්ටල {{n}}ක්. සෑම එකක්ම එය පැමිණි මූලාශ්‍රය, ඔබට එය භාවිත කළ හැකි ආකාරය සහ එයින් නොකිව හැකි දේ දක්වයි.',
    lead_other: 'නිල p-කේත හෝ සම්මත ජාලකය අනුව සකස් කළ දත්ත කට්ටල {{n}}ක්. සෑම එකක්ම එය පැමිණි මූලාශ්‍රය, ඔබට එය භාවිත කළ හැකි ආකාරය සහ එයින් නොකිව හැකි දේ දක්වයි.',
    rowsHeld: 'ඇති පේළි',
    indicators: 'දර්ශක',
    freshSources: 'යාවත්කාලීන මූලාශ්‍ර',
    freshOf: '{{total}} න් {{fresh}}',
  },
  facets: {
    theme: 'තේමාව',
    licence: 'බලපත්‍ර තත්ත්වය',
    level: 'භූගෝලීය මට්ටම',
    publisher: 'ප්‍රකාශක වර්ගය',
    format: 'ආකෘතිය',
  },
  levels: {
    Grid: 'ජාලකය',
    Point: 'ලක්ෂ්‍ය',
    Line: 'රේඛා',
    Polygon: 'බහුඅස්‍ර',
  },
  publishers: {
    government: 'රජය',
    multilateral: 'බහුපාර්ශ්වික',
    community: 'ප්‍රජාව',
    research: 'පර්යේෂණ',
    derived: 'අප විසින් ව්‍යුත්පන්න කළ',
  },
  row: { rows: 'පේළි', updated: 'යාවත්කාලීන කළේ' },
  card: { rows_one: 'පේළි {{n}}ක්', rows_other: 'පේළි {{n}}ක්' },
  toolbar: {
    filterPlaceholder: 'නම, ප්‍රකාශක හෝ හැඳුනුම අනුව පෙරන්න',
    filterLabel: 'දත්ත කට්ටල පෙරන්න',
    filters: 'පෙරහන්',
    filtersCount: 'පෙරහන් · {{count}}',
    filtersTitle: 'පෙරහන්',
    filtersDescription: 'දත්ත කට්ටල ලැයිස්තුව සීමා කරන්න',
    layout: 'පිරිසැලසුම',
    list: 'ලැයිස්තුව',
    grid: 'ජාලය',
    sort: 'පෙළගස්වන්න',
    sortUpdated: 'මෑතදී යාවත්කාලීන කළ',
    sortTitle: 'නම',
    sortRows: 'වැඩිම පේළි',
  },
  summary: {
    loading: 'පූරණය වෙමින්…',
    paged: 'දත්ත කට්ටල {{total}} න් {{from}}–{{to}}',
    pagedOfAll: 'දත්ත කට්ටල {{total}} න් {{from}}–{{to}} (සියල්ල {{all}})',
    count: 'දත්ත කට්ටල {{all}} න් {{shown}}',
    sparklines: 'ඉහළ-පහළ රේඛා',
    sparklinesNote: 'ප්‍රවණතා රේඛා නිදර්ශනාත්මකය: දත්ත කට්ටල අනුව API කියවීම් ගණන් තවම සපයන්නේ නැත',
    removeFilter: '{{name}} පෙරහන ඉවත් කරන්න',
    clearAll: 'සියල්ල මකන්න',
  },
  empty: {
    title: 'එම පෙරහන්වලට ගැළපෙන දත්ත කට්ටලයක් නැත.',
    hint: 'එය තවම අප සතුව නොමැති විය හැක. පෙරහනක් ඉවත් කරන්න, නැතහොත් මාර්ග සිතියම බලන්න.',
    clear: 'පෙරහන් මකන්න',
  },
  pager: {
    label: 'පිටු',
    previous: 'පෙර පිටුව',
    next: 'ඊළඟ පිටුව',
    range: '{{total}} න් {{from}}–{{to}}',
  },
}

export default catalogue
