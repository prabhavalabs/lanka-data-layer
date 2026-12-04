import type { Namespace } from '../../types'

const shared: Namespace<'shared'> = {
  missing: {
    title: 'பகிரப்பட்ட இந்த வரைபடத்தைத் திறக்க முடியவில்லை',
    body: 'இணைப்பு தவறாக உள்ளிடப்பட்டிருக்கலாம், அல்லது வரைபடம் நீக்கப்பட்டிருக்கலாம்.',
    openDefault: 'இயல்பு வரைபடத்தைத் திற',
  },
  opening: 'பகிரப்பட்ட வரைபடம் திறக்கப்படுகிறது',
  openingEmbed: 'வரைபடம் திறக்கப்படுகிறது',
  brand: 'லங்கா தரவு அடுக்கு',
}

export default shared
