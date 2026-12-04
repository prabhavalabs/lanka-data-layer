// The glossary: one word per idea in English, Sinhala and Tamil. Mirrors src/i18n/glossary.md (the translators' working copy) and the designer's
// glossary (design-spec-2 section 3.8). Translators and the message files use these words and no others; /glossary shows them to everyone.
// The Sinhala and Tamil words are machine-assisted drafts: a native speaker reviews them before release.

/**
 * How sure we are of a word.
 * read     read in a real gazette header or notice
 * official standard official usage, not yet checked against a gazette
 * unsure   a native reviewer must confirm before release
 * ours     our own plain term for something the gazettes have no word for
 */
export type Mark = 'read' | 'official' | 'unsure' | 'ours'
export type AltKind = 'short' | 'everyday' | 'person' | 'also' | 'board'
export type Alt = { kind: AltKind; word: string }
export type Lg = 'en' | 'si' | 'ta'

export type Term = {
  id: string
  en: string
  si: string
  ta: string
  siAlt?: Alt[]
  taAlt?: Alt[]
  siMark: Mark
  taMark: Mark
  /** one plain sentence in each language (machine-assisted draft) */
  means: Record<Lg, string>
}

type Row = [id: string, en: string, si: string, ta: string, siMark: Mark, taMark: Mark, means: [string, string, string], alt?: { si?: Alt[]; ta?: Alt[] }]

const ROWS: Row[] = [
  ['gazette', 'Gazette', 'ගැසට් පත්‍රය', 'வர்த்தமானப் பத்திரிகை', 'read', 'read',
    ["The government's official newspaper, where laws, appointments and notices are published.", 'නීති, පත් කිරීම් සහ නිවේදන ප්‍රකාශයට පත් කරන රජයේ නිල පත්‍රය.', 'சட்டங்கள், நியமனங்கள், அறிவித்தல்கள் வெளியிடப்படும் அரசின் அதிகாரப்பூர்வ பத்திரிகை.'],
    { ta: [{ kind: 'short', word: 'வர்த்தமானி' }] }],
  ['extraordinary-gazette', 'Extraordinary gazette', 'අති විශෙෂ ගැසට් පත්‍රය', 'அதிவிசேட வர்த்தமானி', 'read', 'read',
    ['A gazette issued outside the regular weekly issue, for urgent or special notices.', 'සාමාන්‍ය සතිපතා නිකුතුවෙන් පිටත, හදිසි හෝ විශේෂ නිවේදන සඳහා නිකුත් කරන ගැසට් පත්‍රයකි.', 'வழக்கமான வாராந்த வெளியீட்டுக்கு வெளியே, அவசர அல்லது சிறப்பு அறிவித்தல்களுக்காக வெளியிடப்படும் வர்த்தமானி.']],
  ['published-by-authority', 'Published by Authority', 'රජයේ බලයපිට ප්‍රසිද්ධ කරන ලදී', 'அரசாங்கத்தின் அதிகாரத்துடன் பிரசுரிக்கப்பட்டது', 'read', 'read',
    ['The line on a gazette that shows the government issued it.', 'රජය විසින් නිකුත් කළ බව දක්වන ගැසට් පත්‍රයේ පේළියයි.', 'அரசாங்கம் வெளியிட்டதைக் காட்டும் வர்த்தமானியில் உள்ள வரி.']],
  ['notification', 'Notification', 'නිවේදනය', 'அறிவித்தல்', 'read', 'read',
    ['A formal announcement printed in a gazette.', 'ගැසට් පත්‍රයක මුද්‍රණය කරන විධිමත් නිවේදනයකි.', 'வர்த்தமானியில் அச்சிடப்படும் முறையான அறிவிப்பு.']],
  ['schedule', 'Schedule', 'උපලේඛනය', 'அட்டவணை', 'read', 'read',
    ['A table or list attached to a notice, such as the list of ministries.', 'නිවේදනයකට අමුණන වගුවක් හෝ ලැයිස්තුවකි, උදාහරණයක් ලෙස අමාත්‍යාංශ ලැයිස්තුව.', 'அமைச்சுகளின் பட்டியல் போன்று, அறிவித்தலுடன் இணைக்கப்படும் அட்டவணை அல்லது பட்டியல்.']],
  ['constitution', 'Constitution', 'ආණ්ඩුක්‍රම ව්‍යවස්ථාව', 'அரசியலமைப்பு', 'read', 'read',
    ["The country's highest law.", 'රටේ ඉහළම නීතියයි.', 'நாட்டின் மிக உயர்ந்த சட்டம்.']],
  ['article', 'Article (of the Constitution)', 'ව්‍යවස්ථාව', 'உறுப்புரை', 'official', 'read',
    ['A numbered clause of the Constitution.', 'ආණ්ඩුක්‍රම ව්‍යවස්ථාවේ අංකිත වගන්තියකි.', 'அரசியலமைப்பின் எண்ணிடப்பட்ட பிரிவு.']],
  ['president', 'President', 'ජනාධිපති', 'சனாதிபதி', 'read', 'read',
    ['The head of state and of the government.', 'රාජ්‍ය නායකයා සහ රජයේ ප්‍රධානියා.', 'நாட்டின் தலைவரும் அரசாங்கத்தின் தலைவரும்.']],
  ['presidential-secretariat', 'Presidential Secretariat', 'ජනාධිපති ලේකම් කාර්යාලය', 'சனாதிபதி செயலகம்', 'official', 'official',
    ['The office that supports the President.', 'ජනාධිපතිවරයාට සහාය වන කාර්යාලයයි.', 'சனாதிபதிக்கு உதவும் அலுவலகம்.'],
    { si: [{ kind: 'also', word: 'ජනාධිපති කාර්යාලය' }], ta: [{ kind: 'also', word: 'சனாதிபதி அலுவலகம்' }] }],
  ['secretary-to-the-president', 'Secretary to the President', 'ජනාධිපති ලේකම්', 'சனாதிபதியின் செயலாளர்', 'official', 'official',
    ["The senior public servant who runs the President's office.", 'ජනාධිපති කාර්යාලය මෙහෙයවන ජ්‍යෙෂ්ඨ රාජ්‍ය සේවකයා.', 'சனாதிபதியின் அலுவலகத்தை நடத்தும் மூத்த அரசு ஊழியர்.']],
  ['prime-minister', 'Prime Minister', 'අග්‍රාමාත්‍ය', 'பிரதம அமைச்சர்', 'official', 'official',
    ['The minister who leads the Cabinet.', 'අමාත්‍ය මණ්ඩලයට නායකත්වය දෙන අමාත්‍යවරයා.', 'அமைச்சரவைக்குத் தலைமை தாங்கும் அமைச்சர்.'],
    { si: [{ kind: 'everyday', word: 'අගමැති' }], ta: [{ kind: 'everyday', word: 'பிரதமர்' }] }],
  ['cabinet', 'Cabinet of Ministers', 'අමාත්‍ය මණ්ඩලය', 'அமைச்சரவை', 'read', 'read',
    ['The senior ministers who decide government policy together.', 'රජයේ ප්‍රතිපත්ති එකට තීරණය කරන ජ්‍යෙෂ්ඨ අමාත්‍යවරු.', 'அரசாங்கக் கொள்கையை ஒன்றாக முடிவு செய்யும் மூத்த அமைச்சர்கள்.']],
  ['minister', 'Minister', 'අමාත්‍ය', 'அமைச்சர்', 'read', 'read',
    ['A person who heads one or more ministries.', 'අමාත්‍යාංශ එකක් හෝ කිහිපයක ප්‍රධානියා වන පුද්ගලයා.', 'ஒன்று அல்லது பல அமைச்சுகளுக்குத் தலைமை தாங்குபவர்.'],
    { si: [{ kind: 'person', word: 'අමාත්‍යවරයා' }] }],
  ['cabinet-minister', 'Cabinet minister', 'කැබිනට් අමාත්‍ය', 'அமைச்சரவை அமைச்சர்', 'official', 'official',
    ['A minister who is a member of the Cabinet.', 'අමාත්‍ය මණ්ඩලයේ සාමාජිකයකු වන අමාත්‍යවරයා.', 'அமைச்சரவையின் உறுப்பினரான அமைச்சர்.']],
  ['state-minister', 'State minister', 'රාජ්‍ය අමාත්‍ය', 'இராஜாங்க அமைச்சர்', 'official', 'official',
    ['A minister who supports a Cabinet minister and is not in the Cabinet.', 'කැබිනට් අමාත්‍යවරයකුට සහාය වන, අමාත්‍ය මණ්ඩලයේ නොසිටින අමාත්‍යවරයා.', 'அமைச்சரவை அமைச்சருக்கு உதவும், அமைச்சரவையில் இல்லாத அமைச்சர்.']],
  ['deputy-minister', 'Deputy minister', 'නියෝජ්‍ය අමාත්‍ය', 'பிரதி அமைச்சர்', 'official', 'official',
    ['A minister ranked below a Cabinet or State minister.', 'කැබිනට් හෝ රාජ්‍ය අමාත්‍යවරයකුට පහළින් සිටින අමාත්‍යවරයා.', 'அமைச்சரவை அல்லது இராஜாங்க அமைச்சருக்குக் கீழ் உள்ள அமைச்சர்.']],
  ['acting', 'Acting (minister)', 'වැඩ බලන', 'பதில்', 'official', 'official',
    ['Holding an office for a time while the usual holder is away.', 'සුපුරුදු ධුරධාරියා නොමැති අතරතුර තාවකාලිකව ධුරයක් දැරීම.', 'வழக்கமான பதவியாளர் இல்லாத நேரத்தில் தற்காலிகமாகப் பதவி வகித்தல்.']],
  ['ministry', 'Ministry', 'අමාත්‍යාංශය', 'அமைச்சு', 'read', 'read',
    ['A government body headed by a minister, in charge of a set of subjects.', 'විෂයයන් සමූහයක් භාර, අමාත්‍යවරයකුගේ ප්‍රධානත්වයෙන් යුත් රජයේ ආයතනයකි.', 'ஒரு அமைச்சரின் தலைமையில், சில விடயங்களுக்குப் பொறுப்பான அரசு அமைப்பு.']],
  ['portfolio', 'Portfolio (the office of a minister)', 'අමාත්‍ය ධුරය', 'அமைச்சுப் பதவி', 'read', 'official',
    ['The ministry or ministries a minister is responsible for.', 'අමාත්‍යවරයකු භාර අමාත්‍යාංශය හෝ අමාත්‍යාංශ.', 'ஓர் அமைச்சர் பொறுப்பேற்றிருக்கும் அமைச்சு அல்லது அமைச்சுகள்.']],
  ['ministry-secretary', 'Secretary to the Ministry', 'අමාත්‍යාංශ ලේකම්', 'அமைச்சின் செயலாளர்', 'official', 'official',
    ['The senior public servant who runs a ministry day to day.', 'අමාත්‍යාංශයක් දෛනිකව මෙහෙයවන ජ්‍යෙෂ්ඨ රාජ්‍ය සේවකයා.', 'ஓர் அமைச்சை அன்றாடம் நடத்தும் மூத்த அரசு ஊழியர்.']],
  ['subjects-and-functions', 'Subjects and functions', 'විෂයයන් හා කාර්යයන්', 'விடயங்களும் பணிகளும்', 'read', 'read',
    ["The gazette's list of what a minister is responsible for.", 'අමාත්‍යවරයකු භාර දේ ගැසට් පත්‍රයේ දක්වන ලැයිස්තුවයි.', 'ஓர் அமைச்சர் எதற்குப் பொறுப்பு என்பதை வர்த்தமானி குறிப்பிடும் பட்டியல்.']],
  ['duties-and-functions', 'Duties and functions', 'කාර්ය හා කර්තව්‍ය', 'கடமைகளும் பணிகளும்', 'unsure', 'unsure',
    ['What a department or body is required to do.', 'දෙපාර්තමේන්තුවක් හෝ ආයතනයක් කළ යුතු දේ.', 'ஒரு திணைக்களம் அல்லது அமைப்பு செய்ய வேண்டியவை.']],
  ['institution', 'Institution', 'ආයතනය', 'நிறுவனம்', 'read', 'read',
    ['Any department, board, corporation or body listed under a ministry.', 'අමාත්‍යාංශයක් යටතේ දැක්වෙන ඕනෑම දෙපාර්තමේන්තුවක්, මණ්ඩලයක්, සංස්ථාවක් හෝ ආයතනයක්.', 'ஓர் அமைச்சின் கீழ் குறிப்பிடப்படும் திணைக்களம், சபை, கூட்டுத்தாபனம் அல்லது அமைப்பு.']],
  ['department', 'Department', 'දෙපාර්තමේන්තුව', 'திணைக்களம்', 'read', 'read',
    ['A government office that carries out a particular public service.', 'විශේෂිත රාජ්‍ය සේවාවක් ඉටු කරන රජයේ කාර්යාලයකි.', 'குறிப்பிட்ட பொதுச் சேவையை நிறைவேற்றும் அரசு அலுவலகம்.']],
  ['statutory-institution', 'Statutory institution / board', 'ව්‍යවස්ථාපිත ආයතනය', 'நியதிச்சட்ட நிறுவனம்', 'read', 'read',
    ['A body created by an Act of Parliament.', 'පාර්ලිමේන්තු පනතකින් පිහිටුවන ලද ආයතනයකි.', 'பாராளுமன்றச் சட்டத்தால் உருவாக்கப்பட்ட அமைப்பு.'],
    { si: [{ kind: 'board', word: 'ව්‍යවස්ථාපිත මණ්ඩලය' }], ta: [{ kind: 'board', word: 'நியதிச்சட்ட சபை' }] }],
  ['public-corporation', 'Public corporation', 'රාජ්‍ය සංස්ථාව', 'அரச கூட்டுத்தாபனம்', 'read', 'read',
    ['A state-owned body that runs a service or business.', 'සේවාවක් හෝ ව්‍යාපාරයක් පවත්වාගෙන යන රජයට අයත් ආයතනයකි.', 'ஒரு சேவையை அல்லது வணிகத்தை நடத்தும் அரசுக்குச் சொந்தமான அமைப்பு.']],
  ['company', 'Company (state-owned)', 'සමාගම', 'கம்பனி', 'official', 'unsure',
    ['A business in which the state holds the shares.', 'රජය කොටස් දරන ව්‍යාපාරයකි.', 'அரசு பங்குகளை வைத்திருக்கும் வணிக நிறுவனம்.']],
  ['fund', 'Fund', 'අරමුදල', 'நிதியம்', 'official', 'official',
    ['Money set aside by law for a stated purpose.', 'නියමිත අරමුණක් සඳහා නීතියෙන් වෙන් කළ මුදල්.', 'குறிப்பிட்ட நோக்கத்துக்காகச் சட்டப்படி ஒதுக்கப்பட்ட பணம்.']],
  ['university', 'University', 'විශ්වවිද්‍යාලය', 'பல்கலைக்கழகம்', 'official', 'official',
    ['A public institution of higher education.', 'උසස් අධ්‍යාපනය සපයන රාජ්‍ය ආයතනයකි.', 'உயர்கல்வி வழங்கும் அரசு நிறுவனம்.']],
  ['armed-forces-and-police', 'Armed forces and police', 'ත්‍රිවිධ හමුදාව සහ පොලීසිය', 'முப்படைகளும் பொலிஸும்', 'official', 'official',
    ['The army, navy, air force and the police service.', 'යුද්ධ හමුදාව, නාවික හමුදාව, ගුවන් හමුදාව සහ පොලීසිය.', 'இராணுவம், கடற்படை, விமானப்படை மற்றும் பொலிஸ் சேவை.']],
  ['act', 'Act', 'පනත', 'சட்டம்', 'official', 'official',
    ['A law passed by Parliament.', 'පාර්ලිමේන්තුව සම්මත කළ නීතියකි.', 'பாராளுமன்றம் நிறைவேற்றிய சட்டம்.']],
  ['ordinance', 'Ordinance', 'ආඥාපනත', 'கட்டளைச் சட்டம்', 'official', 'official',
    ['An older kind of law, made before the modern Acts of Parliament.', 'පාර්ලිමේන්තු පනත්වලට පෙර සාදන ලද පැරණි නීති වර්ගයකි.', 'நவீன சட்டங்களுக்கு முன் இயற்றப்பட்ட பழைய வகைச் சட்டம்.']],
  ['laws-to-be-implemented', 'Laws to be implemented', 'ක්‍රියාත්මක කළ යුතු නීති සහ අණපනත්', 'நடைமுறைப்படுத்த வேண்டிய சட்டங்கள்', 'read', 'unsure',
    ['The laws a minister must see carried out.', 'අමාත්‍යවරයකු ක්‍රියාත්මක කරවිය යුතු නීති.', 'ஓர் அமைச்சர் நடைமுறைப்படுத்த வேண்டிய சட்டங்கள்.']],
  ['regulation', 'Regulation', 'නියෝගය', 'ஒழுங்குவிதி', 'official', 'official',
    ['A rule made under an Act, with the force of law.', 'පනතක් යටතේ සාදන, නීති බලය ඇති රීතියකි.', 'ஒரு சட்டத்தின் கீழ் உருவாக்கப்படும், சட்ட வலுவுள்ள விதி.'],
    { si: [{ kind: 'also', word: 'රෙගුලාසිය' }] }],
  ['order', 'Order', 'නියමය', 'கட்டளை', 'unsure', 'unsure',
    ['A formal instruction issued under a law.', 'නීතියක් යටතේ නිකුත් කරන විධිමත් උපදෙසකි.', 'ஒரு சட்டத்தின் கீழ் வெளியிடப்படும் முறையான கட்டளை.']],
  ['amendment', 'Amendment', 'සංශෝධනය', 'திருத்தம்', 'official', 'official',
    ['A change made to an existing law or gazette.', 'පවතින නීතියක් හෝ ගැසට් පත්‍රයක් සඳහා කරන වෙනසකි.', 'இருக்கும் சட்டம் அல்லது வர்த்தமானியில் செய்யப்படும் மாற்றம்.']],
  ['full-list', 'Full list (our plain word for a complete schedule)', 'සම්පූර්ණ ලැයිස්තුව', 'முழுப் பட்டியல்', 'ours', 'ours',
    ['A schedule that replaces the old one completely, not just one change.', 'එක් වෙනසක් පමණක් නොව, පැරණි එක සම්පූර්ණයෙන් ප්‍රතිස්ථාපනය කරන උපලේඛනයකි.', 'ஒரு மாற்றம் மட்டுமல்லாமல், பழையதை முழுமையாக மாற்றும் அட்டவணை.']],
  ['appointment', 'Appointment', 'පත් කිරීම', 'நியமனம்', 'read', 'read',
    ['Naming a person to an office.', 'පුද්ගලයකු ධුරයකට නම් කිරීමයි.', 'ஒருவரைப் பதவிக்குப் பெயரிடுதல்.']],
  ['resignation', 'Resignation', 'ඉල්ලා අස්වීම', 'பதவி விலகல்', 'official', 'official',
    ['A person leaving an office by their own choice.', 'පුද්ගලයකු තමාගේ කැමැත්තෙන් ධුරයෙන් ඉවත් වීමයි.', 'ஒருவர் தம் விருப்பப்படி பதவியிலிருந்து விலகுதல்.']],
  ['removal', 'Removal from office', 'ධුරයෙන් ඉවත් කිරීම', 'பதவி நீக்கம்', 'official', 'official',
    ['A person being taken out of an office by the authority that appointed them.', 'පත් කළ බලධාරියා විසින් පුද්ගලයකු ධුරයෙන් ඉවත් කිරීමයි.', 'நியமித்த அதிகாரத்தால் ஒருவர் பதவியிலிருந்து நீக்கப்படுதல்.']],
  ['parliament', 'Parliament', 'පාර්ලිමේන්තුව', 'பாராளுமன்றம்', 'official', 'official',
    ["The elected body that makes the country's laws.", 'රටේ නීති සාදන තේරී පත් වූ මණ්ඩලයයි.', 'நாட்டின் சட்டங்களை இயற்றும் தேர்ந்தெடுக்கப்பட்ட அமைப்பு.']],
  ['mp', 'Member of Parliament (M.P.)', 'පාර්ලිමේන්තු මන්ත්‍රී', 'பாராளுமன்ற உறுப்பினர்', 'read', 'official',
    ['A person elected to sit in Parliament.', 'පාර්ලිමේන්තුවට තේරී පත් වූ පුද්ගලයා.', 'பாராளுமன்றத்துக்குத் தேர்ந்தெடுக்கப்பட்டவர்.'],
    { si: [{ kind: 'short', word: 'පා.ම.' }], ta: [{ kind: 'short', word: 'பா.உ.' }] }],
  ['election-commission', 'Election Commission', 'මැතිවරණ කොමිෂන් සභාව', 'தேர்தல் ஆணைக்குழு', 'official', 'official',
    ['The independent body that runs elections.', 'මැතිවරණ පවත්වන ස්වාධීන ආයතනයයි.', 'தேர்தல்களை நடத்தும் சுயாதீன அமைப்பு.']],
  ['land-acquisition', 'Land acquisition', 'ඉඩම් අත්කර ගැනීම', 'காணி எடுத்தல்', 'official', 'unsure',
    ['The state taking private land for a public purpose.', 'පොදු කාර්යයක් සඳහා රජය පෞද්ගලික ඉඩම් ලබා ගැනීමයි.', 'பொது நோக்கத்துக்காக அரசு தனியார் காணியை எடுத்துக்கொள்ளுதல்.'],
    { ta: [{ kind: 'also', word: 'காணி சுவீகரிப்பு' }] }],
  ['land-title', 'Land title settlement', 'ඉඩම් හිමිකම් නිරවුල් කිරීම', 'காணி உரித்து நிர்ணயம்', 'official', 'official',
    ['Officially deciding who owns a piece of land.', 'ඉඩම් කැබැල්ලක අයිතිකරු නිල වශයෙන් තීරණය කිරීමයි.', 'ஒரு காணிக்கு உரியவர் யார் என்பதை அதிகாரப்பூர்வமாக முடிவு செய்தல்.']],
  ['admin-divisions', "Province / District / Divisional Secretary's Division", 'පළාත / දිස්ත්‍රික්කය / ප්‍රාදේශීය ලේකම් කොට්ඨාසය', 'மாகாணம் / மாவட்டம் / பிரதேச செயலாளர் பிரிவு', 'official', 'official',
    ['The three levels the country is divided into, from largest to smallest.', 'රට බෙදා ඇති මට්ටම් තුන, විශාලතම සිට කුඩාම දක්වා.', 'நாடு பிரிக்கப்பட்டுள்ள மூன்று மட்டங்கள், பெரியதிலிருந்து சிறியது வரை.']],
  ['local-authority', 'Local authority', 'පළාත් පාලන ආයතනය', 'உள்ளூராட்சி மன்றம்', 'official', 'official',
    ["A council that runs a town's or district's local services.", 'නගරයක හෝ ප්‍රදේශයක දේශීය සේවා පවත්වන සභාවකි.', 'ஒரு நகரம் அல்லது பிரதேசத்தின் உள்ளூர்ச் சேவைகளை நடத்தும் மன்றம்.']],
  ['evidence', 'Evidence (our proof stamp)', 'සාක්ෂිය', 'சான்று', 'ours', 'ours',
    ['The page of a gazette that shows where a fact on this site came from.', 'මෙම අඩවියේ කරුණක් පැමිණි තැන දක්වන ගැසට් පත්‍රයේ පිටුවයි.', 'இத்தளத்தில் உள்ள ஒரு தகவல் எங்கிருந்து வந்தது என்பதைக் காட்டும் வர்த்தமானிப் பக்கம்.']],
  ['needs-review', 'Needs review', 'පරීක්ෂා කළ යුතුය', 'சரிபார்க்கப்பட வேண்டும்', 'ours', 'ours',
    ['We extracted this by machine and a person has not checked it yet.', 'අප මෙය යන්ත්‍රයෙන් උපුටා ගත් අතර පුද්ගලයකු තවම පරීක්ෂා කර නැත.', 'இதை நாங்கள் இயந்திரம் மூலம் எடுத்தோம்; ஒருவர் இன்னும் சரிபார்க்கவில்லை.']],
  ['contested', 'Contested', 'මතභේදයට ලක් වූ', 'சர்ச்சைக்குரிய', 'unsure', 'unsure',
    ['Sources or readings disagree about this, and we say so without judging anyone.', 'මේ ගැන මූලාශ්‍ර හෝ අර්ථකථන එකඟ නොවේ; කිසිවෙකු විනිශ්චය නොකර අපි එය පවසමු.', 'இது குறித்து மூலங்களோ விளக்கங்களோ ஒத்துப்போகவில்லை; யாரையும் மதிப்பிடாமல் அதை நாங்கள் கூறுகிறோம்.']],
]

export const GLOSSARY: readonly Term[] = ROWS.map(([id, en, si, ta, siMark, taMark, [mEn, mSi, mTa], alt]) => ({
  id,
  en,
  si,
  ta,
  siAlt: alt?.si,
  taAlt: alt?.ta,
  siMark,
  taMark,
  means: { en: mEn, si: mSi, ta: mTa },
}))

/** A term is uncertain when either of its words still needs a native reviewer. */
export const isUncertain = (t: Term) => t.siMark === 'unsure' || t.taMark === 'unsure'
