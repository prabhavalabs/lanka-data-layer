import type { Namespace } from '../../types'

const explore: Namespace<'explore'> = {
  page: {
    noLayerTitle: 'මෙම දත්ත කට්ටලයට තවමත් සිතියම් ස්තරයක් නැත',
    noLayerBody: 'එහි වගු එහි පිටුවේත් API හිත් ඇත; එය තවමත් සිතියමෙහි ඇඳී නැත.',
    withdrawnTitle: 'මෙම දත්ත කට්ටලය ඉවත් කර ඇත',
    failedTitle: 'මෙම සිතියම විවෘත කළ නොහැකි විය',
    badLinkBody: 'සබැඳිය අසම්පූර්ණයි, නැතහොත් එය සිතියම් ආකෘතියේ නව අනුවාදයකින් සාදා ඇත.',
    notFoundBody: 'එය ආරම්භක සිතියම් අතරත්, මෙම බ්‍රවුසරයේ සුරැකි සිතියම් අතරත් නැත.',
    openDefault: 'පෙරනිමි සිතියම විවෘත කරන්න',
    opening: 'සිතියම විවෘත කෙරෙමින් පවතී',
  },
  drawer: {
    close: 'ප්‍රදේශ විස්තර වසන්න',
    label: 'ප්‍රදේශ විස්තර',
    openProfile: 'පැතිකඩ විවෘත කරන්න',
    level: { province: 'පළාත', district: 'දිස්ත්‍රික්කය', area: 'ප්‍රදේශය' },
    provinceOf: '{{name}} පළාත',
    indicator: 'දර්ශකය',
    national: 'ජාතික',
    nationalLower: 'ජාතික',
    pp: 'ප්‍රතිශත ලකුණු',
    vsNational: 'ජාතික අගය <1>{{value}}</1> හා සසඳන විට',
    rankOf: '{{total}}න් <1>{{rank}}</1> වැනි',
    overTime: 'කාලයත් සමඟ',
    seriesLabel: '{{area}} හි {{indicator}}',
    atAGlance: 'එක බැල්මකින්',
    provisionalKey: 'p = තාවකාලික',
    provisionalTitle: 'තාවකාලික අගයකි',
  },
  series: {
    aria: '{{label}}, {{first}} සිට {{last}} දක්වා. {{first}} දී {{firstValue}}, {{last}} දී {{lastValue}}.',
  },
}

export default explore
