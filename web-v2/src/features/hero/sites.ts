// The landmarks of the hero: a fixed, hand-picked set (each one has a model in ./landmarks/models), placed by
// their coordinates. They are site content, not data: the figures a card shows about the place come from the API
// (`useLandmarkFacts`), never from this file.
import type { Trilingual } from '@/api/types'

export type Landmark = {
  id: string
  name: Trilingual
  /** what it is, in English; translated by `landing:landmark.kind.<id>` */
  kind: string
  lon: number
  lat: number
  /** the divisional secretariat it stands in, and its district, until the API's own answer arrives */
  pcode: string
  district: string
}

export const LANDMARKS: Landmark[] = [
  { id: 'sigiriya', name: { en: 'Sigiriya', si: 'සීගිරිය', ta: 'சிகிரியா' }, kind: 'Rock fortress · 5th c.', lon: 80.7603, lat: 7.957, pcode: 'LK2207', district: 'Matale' },
  { id: 'sri-pada', name: { en: 'Sri Pada', si: 'ශ්‍රී පාදය', ta: 'சிவனொளிபாதமலை' }, kind: "Adam's Peak · 2,243 m", lon: 80.4994, lat: 6.8096, pcode: 'LK9115', district: 'Ratnapura' },
  { id: 'lotus-tower', name: { en: 'Lotus Tower', si: 'නෙළුම් කුළුණ', ta: 'தாமரைக் கோபுரம்' }, kind: 'Colombo · 351.5 m', lon: 79.8583, lat: 6.9271, pcode: 'LK1103', district: 'Colombo' },
  { id: 'ruwanwelisaya', name: { en: 'Ruwanwelisaya', si: 'රුවන්වැලිසෑය', ta: 'ருவன்வெலிசாய' }, kind: 'Stupa · Anuradhapura', lon: 80.3964, lat: 8.35, pcode: 'LK7127', district: 'Anuradhapura' },
  { id: 'temple-tooth', name: { en: 'Temple of the Tooth', si: 'ශ්‍රී දළදා මාළිගාව', ta: 'தலதா மாளிகை' }, kind: 'Kandy · World Heritage', lon: 80.6413, lat: 7.2936, pcode: 'LK2127', district: 'Kandy' },
  { id: 'galle-fort', name: { en: 'Galle Fort', si: 'ගාලු කොටුව', ta: 'காலி கோட்டை' }, kind: 'Lighthouse · 1939', lon: 80.217, lat: 6.0247, pcode: 'LK3127', district: 'Galle' },
  { id: 'nine-arch', name: { en: 'Nine Arch Bridge', si: 'ආරුක්කු නවයේ පාලම', ta: 'ஒன்பது வளைவுப் பாலம்' }, kind: 'Ella · railway viaduct', lon: 81.0608, lat: 6.8768, pcode: 'LK8124', district: 'Badulla' },
  { id: 'nallur', name: { en: 'Nallur Kandaswamy Kovil', si: 'නල්ලූර් කන්දස්වාමි කෝවිල', ta: 'நல்லூர் கந்தசுவாமி கோவில்' }, kind: 'Jaffna · gopuram', lon: 80.0295, lat: 9.6745, pcode: 'LK4133', district: 'Jaffna' },
  { id: 'trinco', name: { en: 'Trincomalee Harbour', si: 'ත්‍රිකුණාමලය වරාය', ta: 'திருகோணமலை துறைமுகம்' }, kind: 'Deep-water harbour', lon: 81.2152, lat: 8.565, pcode: 'LK5324', district: 'Trincomalee' },
]
