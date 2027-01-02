# Translation glossary (English, Sinhala, Tamil)

One term per concept, used everywhere. Where Sri Lankan gazettes have an official term, that term wins over a "nicer" or more literal one.
Both translations are **machine-translated and unreviewed**: terms marked **(?)** are the ones a native reviewer should check first.
Add a row here before using a new civic term in a locale file; do not coin a second word for a concept that already has one.

Conventions

- Brand: ලංකා දත්ත ස්තරය / லங்கா தரவு அடுக்கு (Lanka Data Layer). Product names and technical identifiers stay Latin: API, MCP, CLI, REST, GeoJSON, CSV, PMTiles, SHA-256, p-code ids (LK11), `lanka`.
- Digits are Western (0-9) in all three languages, as in the gazettes and the census; numbers go through `src/lib/format.ts`, never by hand.
- Sinhala: formal written register (ලිඛිත), no colloquial endings. Tamil: standard written Tamil; Sri Lankan usage where it differs from India (வர்த்தமானி, அமைச்சு, இராஜாங்க அமைச்சர், பிரதேச செயலகம், சனாதிபதி).
- Keep sentences short; do not translate word for word; keep `{{placeholders}}` and `<0>…</0>` tags exactly as in English.
- Proper names (people, places, ministries printed in English only) are data, not UI: they are shown by `<L>` / `pickLocalized` (see README), never by `t()`.

## Government and the gazette

Source of truth: the designer's glossary, `/Volumes/externalSSD/lanka-data/plans/design-spec-2.md` section 3.8. Its terms were read in real gazette headers
(2411/10, 2412/08) where marked there, so they win over any "nicer" word. Spelling follows the gazette (ජනාධිපති, **சனாதிபதி** - not ஜனாதிபதி).

| English | Sinhala | Tamil | Note |
| --- | --- | --- | --- |
| Gazette | ගැසට් පත්‍රය | வர்த்தமானி (full: வர்த்தமானப் பத்திரிகை) | |
| Extraordinary Gazette | අති විශෙෂ ගැසට් පත්‍රය | அதிவிசேட வர்த்தமானி | the Sinhala spelling is the gazette's own |
| Published by Authority | රජයේ බලයපිට ප්‍රසිද්ධ කරන ලදී | அரசாங்கத்தின் அதிகாரத்துடன் பிரசுரிக்கப்பட்டது | |
| Government Printer | රජයේ මුද්‍රණාලයාධිපති | அரசாங்க அச்சகர் | **(?)** |
| Notification / Schedule | නිවේදනය / උපලේඛනය | அறிவித்தல் / அட்டவணை | |
| Ministry | අමාත්‍යාංශය | அமைச்சு | |
| Minister | අමාත්‍ය (a person: අමාත්‍යවරයා) | அமைச்சர் | |
| Cabinet minister / State minister / Deputy minister | කැබිනට් අමාත්‍ය / රාජ්‍ය අමාත්‍ය / නියෝජ්‍ය අමාත්‍ය | அமைச்சரவை அமைச்சர் / இராஜாங்க அமைச்சர் / பிரதி அமைச்சர் | |
| Acting (minister) | වැඩ බලන | பதில் | |
| Cabinet of Ministers | අමාත්‍ය මණ්ඩලය | அமைச்சரவை | |
| Speaker | කථානායක | சபாநாயகர் | **(?)** |
| President | ජනාධිපති | சனாதிபதி | gazette spelling |
| Prime Minister | අග්‍රාමාත්‍ය (everyday: අගමැති) | பிரதம அமைச்சர் (everyday: பிரதமர்) | use the formal form in headings, everyday form in running text |
| Head of State | රාජ්‍ය නායක | அரச தலைவர் | |
| Secretary (of a ministry) | අමාත්‍යාංශ ලේකම් | அமைச்சின் செயலாளர் | |
| Parliament / Member of Parliament | පාර්ලිමේන්තුව / පාර්ලිමේන්තු මන්ත්‍රී | பாராளுமன்றம் / பாராளுமன்ற உறுப்பினர் | |
| Election | මැතිවරණය | தேர்தல் | |
| Department | දෙපාර්තමේන්තුව | திணைக்களம் | |
| Institution | ආයතනය | நிறுவனம் | |
| Statutory institution / board | ව්‍යවස්ථාපිත ආයතනය / මණ්ඩලය | நியதிச்சட்ட நிறுவனம் / சபை | |
| Public corporation | රාජ්‍ය සංස්ථාව | அரச கூட்டுத்தாபனம் | |
| Portfolio (the office of a minister) | අමාත්‍ය ධුරය | அமைச்சுப் பதவி | |
| Subjects and functions | විෂයයන් හා කාර්යයන් | விடயங்களும் பணிகளும் | the gazette's own heading |
| Laws to be implemented | ක්‍රියාත්මක කළ යුතු නීති සහ අණපනත් | நடைமுறைப்படுத்த வேண்டிய சட்டங்கள் | |
| Act / Ordinance / Regulation | පනත / ආඥාපනත / නියෝගය | சட்டம் / கட்டளைச் சட்டம் / ஒழுங்குவிதி | |
| Amendment | සංශෝධනය | திருத்தம் | |
| Appointment / Resignation / Removal from office | පත් කිරීම / ඉල්ලා අස්වීම / ධුරයෙන් ඉවත් කිරීම | நியமனம் / பதவி விலகல் / பதவி நீக்கம் | |
| Full list (a complete schedule) | සම්පූර්ණ ලැයිස්තුව | முழுப் பட்டியல் | |
| Baseline (the full gazette an amendment changes) | මූලික ගැසට් පත්‍රය | அடிப்படை வர்த்தமானி | **(?)** |
| Effective from | බලපැවැත්වෙන දිනය | நடைமுறைக்கு வரும் திகதி | |
| Evidence (our proof stamp) | සාක්ෂිය | சான்று | |
| Needs review | පරීක්ෂා කළ යුතුය | சரிபார்க்கப்பட வேண்டும் | |
| Contested | මතභේදයට ලක් වූ | சர்ச்சைக்குரிய | must sound neutral |
| Tenure (term in office) | නිල කාලය | பதவிக் காலம் | |
| Era | යුගය | காலகட்டம் | |
| Structure (of government) | ව්‍යුහය | கட்டமைப்பு | |
| Organisation chart | සංවිධාන සටහන | நிறுவன அமைப்புப் படம் | **(?)** |
| Lineage (of a ministry through renames and mergers) | පරම්පරාව | வழித்தொடர் | **(?)** |
| Renamed / Merged / Split | නම වෙනස් කළා / ඒකාබද්ධ කළා / බෙදා වෙන් කළා | பெயர் மாற்றப்பட்டது / இணைக்கப்பட்டது / பிரிக்கப்பட்டது | |
| Takedown request | ඉවත් කිරීමේ ඉල්ලීම | நீக்கக் கோரிக்கை | |
| Governor (of a province) | ආණ්ඩුකාර (a person: ආණ්ඩුකාරවරයා) | ஆளுநர் | Article 154B |
| Chief Secretary (of a province) | ප්‍රධාන ලේකම් | பிரதம செயலாளர் | **(?)** |
| District Secretary / Divisional Secretary | දිස්ත්‍රික් ලේකම් / ප්‍රාදේශීය ලේකම් | மாவட்டச் செயலாளர் / பிரதேச செயலாளர் | the person; the office is the Secretariat row below |
| District Secretariat / Divisional Secretariat | දිස්ත්‍රික් ලේකම් කාර්යාලය / ප්‍රාදේශීය ලේකම් කාර්යාලය | மாவட்டச் செயலகம் / பிரதேச செயலகம் | |
| Presidential Secretariat | ජනාධිපති ලේකම් කාර්යාලය | சனாதிபதி செயலகம் | |
| Office holder | ධුරධාරියා | பதவியாளர் | **(?)** |
| Title only (a gazette found by title, number, date and place) | මාතෘකාව පමණි | தலைப்பு மட்டும் | |
| Issuing body (of a gazette) | නිකුත් කළ ආයතනය | வெளியிட்ட நிறுவனம் | **(?)** |

Key interface labels (designer-fixed): Explore ගවේෂණය / ஆராய்க; Areas ප්‍රදේශ / பிரதேசங்கள்; Data දත්ත / தரவு; Government රජය / அரசாங்கம்;
Gazettes ගැසට් / வர்த்தமானி; Developers සංවර්ධකයින් / உருவாக்குநர்கள்; Status තත්ත්වය / நிலை; Search සොයන්න / தேடுக; Language භාෂාව / மொழி;
Try again නැවත උත්සාහ කරන්න / மீண்டும் முயல்க; Copied පිටපත් විය / நகலெடுக்கப்பட்டது; Open the PDF PDF විවෘත කරන්න / PDF ஐத் திறக்க.

## Geography and statistics

| English | Sinhala | Tamil | Note |
| --- | --- | --- | --- |
| Country | රට | நாடு | |
| Province | පළාත | மாகாணம் | |
| District | දිස්ත්‍රික්කය | மாவட்டம் | |
| Divisional Secretariat (DS) division | ප්‍රාදේශීය ලේකම් කොට්ඨාසය (ප්‍රා.ලේ.) | பிரதேச செயலகப் பிரிவு | |
| Grama Niladhari (GN) division | ග්‍රාම නිලධාරී වසම (ග්‍රා.නි.) | கிராம அலுவலர் பிரிவு | |
| Local authority | පළාත් පාලන ආයතනය | உள்ளூராட்சி மன்றம் | |
| Municipal council / Urban council / Pradeshiya Sabha | මහ නගර සභාව / නගර සභාව / ප්‍රාදේශීය සභාව | மாநகர சபை / நகர சபை / பிரதேச சபை | |
| Area (a place, any level) | ප්‍රදේශය | பிரதேசம் | |
| Area (size, km²) | වර්ගඵලය | பரப்பளவு | |
| Boundary | මායිම | எல்லை | |
| p-code (place code) | p-කේතය | p-குறியீடு | |
| Population | ජනගහනය | மக்கள்தொகை | |
| Households | ගෘහ ඒකක | வீட்டுக் குடும்பங்கள் | **(?)** |
| Census | සංගණනය | குடிசனக் கணிப்பீடு | |
| Density | ඝනත්වය | அடர்த்தி | |
| Rank | ශ්‍රේණිය | தரவரிசை | |

## Data platform

| English | Sinhala | Tamil | Note |
| --- | --- | --- | --- |
| Dataset | දත්ත කට්ටලය | தரவுத்தொகுப்பு | |
| Data | දත්ත | தரவு | |
| Indicator | දර්ශකය | குறிகாட்டி | |
| Catalogue | නාමාවලිය | பட்டியல் | |
| Source | මූලාශ්‍රය | மூலம் | |
| Licence | බලපත්‍රය | உரிமம் | |
| Provenance | සම්භවය | மூலவரலாறு | **(?)** where a number came from |
| Map / Layer / Legend | සිතියම / ස්තරය / පැහැදිලි කිරීම (ලකුණු) | வரைபடம் / அடுக்கு / வரைபட விளக்கம் | |
| Explore | ගවේෂණය | ஆராய்க | |
| Download | බාගත කිරීම | பதிவிறக்கம் | |
| Archive | සංරක්ෂිතය | காப்பகம் | |
| Developers | සංවර්ධකයින් | உருவாக்குநர்கள் | |
| Credits | ස්තුතිය | நன்றி | |
| Terms of use | භාවිත කොන්දේසි | பயன்பாட்டு விதிமுறைகள் | |
| Privacy | පෞද්ගලිකත්වය | தனியுரிமை | |
| Personal data | පුද්ගලික දත්ත | தனிப்பட்ட தரவு | |
| Personal Data Protection Act, No. 9 of 2022 | 2022 අංක 9 දරන පුද්ගලික දත්ත ආරක්ෂණ පනත | 2022 ஆம் ஆண்டின் 9 ஆம் இலக்க தனிப்பட்ட தரவுப் பாதுகாப்புச் சட்டம் | |
| Machine-translated | යන්ත්‍ර පරිවර්තනය | இயந்திர மொழிபெயர்ப்பு | |
| Correlation / Regression / Significance | සහසම්බන්ධතාව / ප්‍රතිගමනය / වැදගත්කම (සාර්ථකත්වය) | ஒட்டுறவு / பிற்செலவு / முக்கியத்துவம் | **(?)** Statistical terms in the analysis panel keep the Latin symbols (r, ρ, p, n); the words follow Sri Lankan statistics usage |

## Privacy notice and Terms (legal text)

Used by the privacy notice (`privacy` namespace, full translation) and the Terms summaries (`terms`). Both files are headed
`// TRANSLATION REVIEW PENDING (native speaker): legal text`: the owner's review list for legal text. The English text prevails on both pages.
All **(?)**: a native reviewer with legal Sinhala or Tamil should check them first; where the official Sinhala or Tamil text of the PDPA uses another term, that term wins.

| English | Sinhala | Tamil | Note |
| --- | --- | --- | --- |
| Privacy notice | පෞද්ගලිකත්ව නිවේදනය | தனியுரிமை அறிவித்தல் | **(?)** |
| Controller (PDPA) | පාලකයා | கட்டுப்பாட்டாளர் | **(?)** |
| Processor (PDPA) | සකසන්නා | செயலாக்குநர் | **(?)** |
| Data protection officer | දත්ත ආරක්ෂණ නිලධාරී | தரவுப் பாதுகாப்பு அலுவலர் | **(?)** |
| Data Protection Authority | දත්ත ආරක්ෂණ අධිකාරිය | தரவுப் பாதுகாப்பு அதிகாரசபை | **(?)** |
| Legitimate interests | නීත්‍යානුකූල අභිලාෂයන් | நியாயமான நலன்கள் | **(?)** Schedule I (f) |
| Legal basis | නෛතික පදනම | சட்ட அடிப்படை | **(?)** |
| Access / Rectification / Erasure / Objection | ප්‍රවේශය / නිවැරදි කිරීම / මකා දැමීම / විරෝධය | அணுகல் / திருத்தம் / அழித்தல் / ஆட்சேபனை | **(?)** the four rights |
| Special categories of personal data | විශේෂ ප්‍රවර්ගවල පුද්ගලික දත්ත | சிறப்பு வகைத் தனிப்பட்ட தரவு | **(?)** Schedule II |
| Designation lists (and freezing orders) | නම් කිරීම් සහ තහනම් ලැයිස්තු (මුදල් අත්හිටුවීමේ නියෝග) | பெயர்குறிப்பு, தடைப் பட்டியல்கள் (சொத்து முடக்கக் கட்டளைகள்) | **(?)** as the gazette kind |
| Court of Appeal | අභියාචනාධිකරණය | மேன்முறையீட்டு நீதிமன்றம் | |

## Public finances

Used by the Public finances page (`finances` namespace). All **(?)**: machine-translated, a native reviewer should check them first.

| English | Sinhala | Tamil | Note |
| --- | --- | --- | --- |
| Public finances | රාජ්‍ය මූල්‍ය | பொது நிதி | **(?)** |
| Revenue / Grants | ආදායම / ප්‍රදාන | வருவாய் / மானியங்கள் | **(?)** |
| Spending (expenditure) | වියදම | செலவு | |
| Budget balance / Deficit / Surplus | අයවැය ශේෂය / හිඟය / අතිරික්තය | வரவுசெலவு மீதி / பற்றாக்குறை / மிகை | **(?)** |
| Central government debt | මධ්‍යම රජයේ ණය | மத்திய அரசின் கடன் | |
| GDP | දළ දේශීය නිෂ්පාදිතය | மொத்த உள்நாட்டு உற்பத்தி | |
| Budget Estimates | අයවැය ඇස්තමේන්තු | வரவுசெலவு மதிப்பீடுகள் | **(?)** |
| Estimate / Revised estimate / Actual | ඇස්තමේන්තුව / සංශෝධිත ඇස්තමේන්තුව / සැබෑ වියදම | மதிப்பீடு / திருத்தப்பட்ட மதிப்பீடு / உண்மையான செலவு | |
| Recurrent / Capital (expenditure) | පුනරාවර්තන / ප්‍රාග්ධන | மீண்டெழும் / மூலதனம் | **(?)** |
| Debt repayment (amortization) | ණය ආපසු ගෙවීම | கடன் மீளச்செலுத்தல் | **(?)** |
| Expenditure head | වියදම් ශීර්ෂය | செலவுத் தலைப்பு | **(?)** the number the Budget Estimates give to a ministry or spending unit |
| Special spending unit | විශේෂ වියදම් ඒකකය | சிறப்புச் செலவு அலகு | **(?)** |
| Provisional / Draft | තාවකාලික / කෙටුම්පත | தற்காலிகமானது / வரைவு | |

## Economy

Used by the Economy page (`economy` namespace), with the names of the 49 activities of the quarterly GDP. All **(?)**: machine-translated, a native reviewer should check them first.

| English | Sinhala | Tamil | Note |
| --- | --- | --- | --- |
| Economy | ආර්ථිකය | பொருளாதாரம் | |
| Growth | වර්ධනය | வளர்ச்சி | |
| Quarter (three months) | කාර්තුව | காலாண்டு | |
| Activity (of the economy) | ක්ෂේත්‍රය | துறை | **(?)** |
| Agriculture / Industry / Services | කෘෂිකර්මය / කර්මාන්ත / සේවා | விவசாயம் / கைத்தொழில் / சேவைகள் | |
| Income per person | ඒක පුද්ගල ආදායම | தனிநபர் வருமானம் | |

## Homes and pay

Used by the Homes page (`homes` namespace). All **(?)**: machine-translated, a native reviewer should check them first.

| English | Sinhala | Tamil | Note |
| --- | --- | --- | --- |
| Monthly pay (median) | මාසික වැටුප | மாதச் சம்பளம் | |
| Basic needs / official poverty line | මූලික අවශ්‍යතා / නිල දරිද්‍රතා රේඛාව | அடிப்படைத் தேவைகள் / உத்தியோகபூர்வ வறுமைக் கோடு | |
| Deposit (down payment) | මූලික මුදල | முற்பணம் | **(?)** not a bank deposit (තැන්පතු / வைப்பு) |
| Asking price | ඉල්ලන මිල | கேட்கும் விலை | **(?)** |
| Interest rate | පොලී අනුපාතය | வட்டி வீதம் | |

## Vehicle tax

Used by the vehicle tax page (`vehicletax` namespace). All **(?)**: machine-translated, a native reviewer should check them first.

| English | Sinhala | Tamil | Note |
| --- | --- | --- | --- |
| Customs import duty | ආනයන තීරුබද්ද | சுங்க இறக்குமதி வரி | |
| Excise duty | නිෂ්පාදන බද්ද | உற்பத்தி வரி | as in the Excise (Special Provisions) Act |
| Surcharge | අධිභාරය | மேலதிகக் கட்டணம் | **(?)** |
| Luxury tax | සුඛෝපභෝගී බද්ද | ஆடம்பர வரி | |
| Social security contribution levy | සමාජ ආරක්ෂණ දායකත්ව බද්ද | சமூகப் பாதுகாப்பு உதவுதொகை அறவீடு | |
| Vehicle entitlement levy | වාහන හිමිකම් බද්ද | வாகன உரித்து அறவீடு | **(?)** |

## Answers from the data

Used by the Answers page at /ask (`ask` namespace). All **(?)**: machine-translated, a native reviewer should check them first.

| English | Sinhala | Tamil | Note |
| --- | --- | --- | --- |
| Inflation | උද්ධමනය | பணவீக்கம் | |
| Correlation | සහසම්බන්ධතාව | இணைபுக் குணகம் | |
| Forecast | පුරෝකථනය | எதிர்வுகூறல் | |
| Field (of the economy) | ක්ෂේත්‍රය | துறை | |
| AI assistant | AI සහායකය | AI உதவியாளர் | **(?)** |
| For / against | පක්ෂව / විපක්ෂව | சாதகம் / பாதகம் | **(?)** |

## Style notes found while translating

- Imperatives on buttons: Sinhala uses the polite "-න්න" form (සොයන්න, බාගන්න); Tamil uses the plain imperative ("தேடு", "பதிவிறக்கு") for buttons and the polite "-ங்கள்" for sentences addressed to the reader.
- "Sheet", "pill", "chip" and similar UI metaphors are not translated literally; use the action they stand for.
- Units (km², mm, LKR) and the symbols r, ρ, p, n stay as they are.

## Public finances: budget sectors

| English | Sinhala | Tamil | Note |
| --- | --- | --- | --- |
| Sector (of the budget) | අංශය | துறை | |
| Social protection | සමාජ ආරක්ෂණය | சமூகப் பாதுகாப்பு | COFOG division 10 **(?)** |
| Public order and justice | මහජන සාමය සහ අධිකරණය | பொது ஒழுங்கும் நீதியும் | COFOG division 03 **(?)** |
| General public services | පොදු රාජ්‍ය සේවා | பொது அரச சேவைகள் | as in the Central Bank function table |
| Debt repayment (principal) | ණය ආපසු ගෙවීම | கடன் மீளச்செலுத்தல் | |
| Citizens' Budget | පුරවැසි අයවැය | குடிமக்கள் வரவுசெலவுத் திட்டம் | **(?)** |

