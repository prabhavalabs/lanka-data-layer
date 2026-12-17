// explore strings (English source). Add keys here first; si and ta must mirror them.
const explore = {
  page: {
    noLayerTitle: 'This dataset has no map layer yet',
    noLayerBody: 'Its tables are on its page and in the API; it is not drawn on the map yet.',
    withdrawnTitle: 'This dataset was withdrawn',
    failedTitle: 'This map could not be opened',
    badLinkBody: 'The link is incomplete, or it was made by a newer version of the map format.',
    notFoundBody: 'It is not among the starters or the maps saved in this browser.',
    openDefault: 'Open the default map',
    opening: 'Opening the map',
  },
  drawer: {
    close: 'Close area details',
    label: 'Area details',
    openProfile: 'Open profile',
    level: { province: 'Province', district: 'District', area: 'Area' },
    provinceOf: '{{name}} Province',
    indicator: 'Indicator',
    national: 'National',
    nationalLower: 'national',
    pp: 'pp',
    vsNational: 'vs national <1>{{value}}</1>',
    rankOf: '<1>{{rank}}</1> of {{total}}',
    overTime: 'Over time',
    seriesLabel: '{{indicator}} in {{area}}',
    atAGlance: 'At a glance',
    provisionalKey: 'p = provisional',
    provisionalTitle: 'Provisional figure',
  },
  series: {
    aria: '{{label}}, {{first}} to {{last}}. {{firstValue}} in {{first}}, {{lastValue}} in {{last}}.',
  },
}

export default explore
