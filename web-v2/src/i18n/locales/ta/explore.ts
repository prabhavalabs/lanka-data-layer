import type { Namespace } from '../../types'

const explore: Namespace<'explore'> = {
  page: {
    noLayerTitle: 'இந்தத் தரவுத்தொகுப்புக்கு இன்னும் வரைபட அடுக்கு இல்லை',
    noLayerBody: 'இதன் அட்டவணைகள் இதன் பக்கத்திலும் API இலும் உள்ளன; இது இன்னும் வரைபடத்தில் வரையப்படவில்லை.',
    withdrawnTitle: 'இந்தத் தரவுத்தொகுப்பு திரும்பப் பெறப்பட்டது',
    failedTitle: 'இந்த வரைபடத்தைத் திறக்க முடியவில்லை',
    badLinkBody: 'இணைப்பு முழுமையற்றது, அல்லது வரைபட வடிவத்தின் புதிய பதிப்பால் உருவாக்கப்பட்டது.',
    notFoundBody: 'இது தொடக்க வரைபடங்களிலும் இந்த உலாவியில் சேமிக்கப்பட்ட வரைபடங்களிலும் இல்லை.',
    openDefault: 'இயல்பு வரைபடத்தைத் திற',
    opening: 'வரைபடம் திறக்கப்படுகிறது',
  },
  drawer: {
    close: 'பிரதேச விவரங்களை மூடு',
    label: 'பிரதேச விவரங்கள்',
    openProfile: 'சுயவிவரத்தைத் திற',
    level: { province: 'மாகாணம்', district: 'மாவட்டம்', area: 'பிரதேசம்' },
    provinceOf: '{{name}} மாகாணம்',
    indicator: 'குறிகாட்டி',
    national: 'தேசிய',
    nationalLower: 'தேசிய',
    pp: 'சதவீதப் புள்ளிகள்',
    vsNational: 'தேசிய மதிப்பு <1>{{value}}</1> உடன் ஒப்பிடுகையில்',
    rankOf: '{{total}} இல் <1>{{rank}}</1> ஆம் இடம்',
    overTime: 'காலப்போக்கில்',
    seriesLabel: '{{area}} இல் {{indicator}}',
    atAGlance: 'ஒரே பார்வையில்',
    provisionalKey: 'p = தற்காலிகம்',
    provisionalTitle: 'தற்காலிக மதிப்பு',
  },
  series: {
    aria: '{{label}}, {{first}} முதல் {{last}} வரை. {{first}} இல் {{firstValue}}, {{last}} இல் {{lastValue}}.',
  },
}

export default explore
