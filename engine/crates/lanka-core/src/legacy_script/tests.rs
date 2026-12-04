//! Snippets of the real extracted gazette text (a few lines each) and what
//! they must become, plus property checks. In the expected strings `@` stands
//! for the zero-width joiner of the Sinhala conjuncts (ශ්@රී = ශ්‍රී).

use super::{Report, convert};

fn si(src: &str) -> String {
    convert(src, "si").text
}

fn ta(src: &str) -> String {
    convert(src, "ta").text
}

fn z(expected: &str) -> String {
    expected.replace('@', "\u{200d}")
}

// ── FM Abhaya ─────────────────────────────────────────────────────────────

#[test]
fn fm_gazette_heading() {
    assert_eq!(
        si("Y%S ,xld m%cd;dka;%sl iudcjd§ ckrcfha .eiÜ m;%h"),
        z("ශ්@රී ලංකා ප්@රජාතාන්ත්@රික සමාජවාදී ජනරජයේ ගැසට් පත්@රය")
    );
}

#[test]
fn fm_rakaransaya_written_with_a_bracket_in_some_files() {
    // in those files the percent sign is a percent sign
    assert_eq!(si("YS] ,xld m]cd;dka;]sl"), z("ශ්@රී ලංකා ප්@රජාතාන්ත්@රික"));
    assert_eq!(si("wxl 15% fldgi"), "අංක 15% කොටස");
}

#[test]
fn fm_numbers_dates_and_pre_composed_glyphs() {
    assert_eq!(
        si("wxl 2306$14 - 2022 fkdjeïn¾ ui 14 jeks i÷od - 2022'11'14"),
        "අංක 2306/14 - 2022 නොවැම්බර් මස 14 වැනි සඳුදා - 2022.11.14"
    );
    assert_eq!(
        si("1962 wxl 19 ork wdodhï ixrlaIK mk;"),
        "1962 අංක 19 දරන ආදායම් සංරක්ෂණ පනත"
    );
}

#[test]
fn fm_kombuva_and_split_vowels_are_reordered() {
    // ෙ before the consonant becomes ො, ෝ, ේ, ෞ, ෛ after it
    assert_eq!(si("rcfha"), "රජයේ");
    assert_eq!(si("f¾.= ksfõokhhs"), "රේගු නිවේදනයයි");
    assert_eq!(si("ixfYdaOk"), "සංශෝධන");
    assert_eq!(si("fldgi"), "කොටස");
    assert_eq!(si("fkdjeïn¾"), "නොවැම්බර්");
}

#[test]
fn fm_yansaya_rakaransaya_and_touching_letters() {
    assert_eq!(si("m%ldr"), z("ප්@රකාර"));
    assert_eq!(si("m%cd;dka;%sl"), z("ප්@රජාතාන්ත්@රික"));
    assert_eq!(si("fm%a"), z("ප්@රේ"));
    assert_eq!(si("wêldrh"), z("අධිකාරය"));
    assert_eq!(si("ia:dhslrK"), z("ස්ථායිකරණ"));
}

#[test]
fn fm_ru_and_ruu_are_drawn_with_the_ae_glyphs() {
    assert_eq!(si("wkqrEm"), "අනුරූප");
}

#[test]
fn fm_colon_after_the_page_heading_word_is_a_colon() {
    assert_eq!(si("I jeks fldgi: (I) jeks"), "I වැනි කොටස: (I) වැනි");
}

#[test]
fn fm_lost_al_lakuna_of_the_heading_is_restored() {
    assert_eq!(si("w;s úfYI"), "අති විශේෂ");
    assert_eq!(si("úfYaI"), "විශේෂ");
}

#[test]
fn english_addresses_and_numerals_stay() {
    let out = si("www.documents.gov.lk jeks");
    assert!(out.starts_with("www.documents.gov.lk "), "{out}");
    assert_eq!(si("IV jeks fldgi"), "IV වැනි කොටස");
    let r = convert("Ministry of Finance, Colombo 01", "si");
    assert_eq!(r.text, "Ministry of Finance, Colombo 01");
    assert_eq!(r.report.english_words, 4);
}

#[test]
fn glyph_codes_that_are_not_in_the_map_are_kept_and_counted() {
    let r = convert("wxl \u{0131}\u{0131} 15", "si");
    assert!(r.text.contains('\u{0131}'));
    assert_eq!(r.report.unknown.0.get(&'\u{0131}'), Some(&2));
}

// ── Bamini ────────────────────────────────────────────────────────────────

#[test]
fn bamini_gazette_heading() {
    assert_eq!(
        ta("tu;j;jkhdg; gj;jpupif mjp tpNr\\khdJ"),
        "வர்த்தமானப் பத்திரிகை அதி விசேஷமானது"
    );
    assert_eq!(
        ta("Mk; Mz;L Vg;gpwy; khjk; 19 Me; jpfjp"),
        "ஆம் ஆண்டு ஏப்பிறல் மாதம் 19 ஆந் திகதி"
    );
}

#[test]
fn bamini_days_and_pre_base_vowel_signs() {
    assert_eq!(ta("nts;spf;fpoik jpq;fl;fpoik"), "வெள்ளிக்கிழமை திங்கட்கிழமை");
    assert_eq!(ta("nfhOk;G"), "கொழும்பு");
    assert_eq!(ta("Nrhryprf; FbauR"), "சோசலிசக் குடியரசு");
    assert_eq!(ta(",yq;ifr;"), "இலங்கைச்");
}

#[test]
fn bamini_uu_glyphs_and_the_comma() {
    assert_eq!(ta("A{iy a{d;"), "யூலை யூன்");
    assert_eq!(ta("E}y;fs; J}f;fk;"), "நூல்கள் தூக்கம்");
    assert_eq!(ta("vd;> ,yq;if"), "என், இலங்கை");
}

#[test]
fn bamini_ra_typed_as_h_before_a_sign() {
    // gphpT = பிரிவு, Efh;Nthh; = நுகர்வோர், jpnrk;gh; = செப்டம்பர்: `h` before p / ; is ர, not ா
    assert_eq!(ta("gphpT"), "பிரிவு");
    assert_eq!(ta("Efh;Nthh;"), "நுகர்வோர்");
    assert_eq!(ta("jpnrk;gh;"), "திசெம்பர்");
    // while `h` after a consonant stays ா
    assert_eq!(ta("rdehaf"), "சனநாயக");
    // `H` is ர் at the end of a word
    assert_eq!(ta("nrayhsH mYtyH"), "செயலாளர் அலுவலர்");
}

#[test]
fn symbol_font_punctuation_is_plain_punctuation() {
    assert_eq!(si("wxl 12\u{f02e} \u{f0b7} fldgi"), "අංක 12. • කොටස");
}

#[test]
fn bamini_sign_split_from_its_consonant_by_the_extraction_is_joined() {
    assert_eq!(ta("mjpfhu h"), "அதிகாரா");
}

#[test]
fn mixed_line_of_a_tamil_gazette_is_split_by_word() {
    let out = ta(
        "Y%S ,xld m%cd;dka;%sl iudcjd§ ckrcfha .eiÜ m;%h w;s úfYI ,yq;ifr; rdehaf Nrhryprf; FbauR",
    );
    assert!(
        out.starts_with(&z("ශ්@රී ලංකා ප්@රජාතාන්ත්@රික සමාජවාදී ජනරජයේ ගැසට් පත්@රය අති විශේෂ ")),
        "{out}"
    );
    assert!(out.ends_with("இலங்கைச் சனநாயக சோசலிசக் குடியரசு"), "{out}");
}

#[test]
fn tamil_roman_list_markers_and_numbers_stay() {
    assert_eq!(ta("(i) 2007> 12.5"), "(i) 2007, 12.5");
}

// ── Unicode ───────────────────────────────────────────────────────────────

#[test]
fn unicode_text_is_left_alone() {
    for (lang, s) in [
        ("si", "මාතර දිස්ත්‍රික්කයේ ඉඩම් අත්පත් කර ගැනීම 2024.05.01"),
        ("ta", "இலங்கைச் சனநாயக சோசலிசக் குடியரசு 2026 ஆம் ஆண்டு"),
        ("si", "ශ්‍රී ලංකා ප්‍රජාතාන්ත්‍රික සමාජවාදී ජනරජයේ"),
    ] {
        let r = convert(s, lang);
        assert_eq!(r.text, s);
        assert!(!r.report.converted());
        assert_eq!(r.report.label(), "unicode");
    }
}

#[test]
fn unicode_with_extraction_damage_is_repaired() {
    assert_eq!(
        si("පළාාත් පාාලන ආයතන ඡන්ද විමසීම් අංංක"),
        "පළාත් පාලන ආයතන ඡන්ද විමසීම් අංක"
    );
    assert_eq!(ta("உள்ளூர் அதிிகாார சபைகள்"), "உள்ளூர் அதிகார சபைகள்");
    assert_eq!(ta("இலங்ைகச் ேசாசலிச"), "இலங்கைச் சோசலிச");
}

#[test]
fn other_languages_pass_through() {
    let s = "Y%S ,xld m%cd;dka;%sl";
    assert_eq!(convert(s, "en").text, s);
    assert_eq!(convert(s, "").text, s);
}

#[test]
fn line_structure_and_whitespace_are_kept() {
    let src = "wxl 2306$14\r\n\r\n  fldgi\tm%ldr \n\x0cw;s";
    let out = si(src);
    assert_eq!(out.lines().count(), src.lines().count());
    assert!(out.contains("\r\n\r\n  "));
    assert!(out.contains('\x0c'));
}

// ── properties ────────────────────────────────────────────────────────────

/// xorshift: a deterministic stream, so a failure is reproducible.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[(self.next() % xs.len() as u64) as usize]
    }
}

fn random_text(rng: &mut Rng, pool: &[char], len: usize) -> String {
    (0..len).map(|_| *rng.pick(pool)).collect()
}

fn pool_mixed() -> Vec<char> {
    let mut p: Vec<char> = (0x20u8..0x7f).map(char::from).collect();
    p.extend("\n\n\t\r\x0c  ïú¾ß§õñÜÿ‚†…—“”\u{fffd}\u{200d}\u{200c}\u{0}\u{ad}".chars());
    p.extend(('\u{0D80}'..='\u{0DFF}').step_by(3));
    p.extend(('\u{0B80}'..='\u{0BFF}').step_by(3));
    p.extend("ේා\u{0BC6}\u{0BC7}\u{0BC8}\u{0BBE}\u{0BCD}".chars());
    p
}

#[test]
fn random_text_never_panics_and_keeps_its_lines() {
    let pool = pool_mixed();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for i in 0..4000 {
        let len = (rng.next() % 400) as usize;
        let t = random_text(&mut rng, &pool, len);
        for lang in ["si", "ta"] {
            let r = convert(&t, lang);
            // the word count of the report is bounded by the words of the input
            let words = t.split_whitespace().count() as u64;
            assert!(
                r.report.fm_words
                    + r.report.bamini_words
                    + r.report.english_words
                    + r.report.unicode_words
                    <= words,
                "case {i}"
            );
            assert_eq!(
                r.text.matches('\n').count(),
                t.matches('\n').count(),
                "case {i} {lang}"
            );
        }
    }
}

#[test]
fn unicode_only_text_is_a_fixed_point_after_one_pass() {
    // arbitrary Sinhala/Tamil characters: not valid text, but conversion must settle in one pass
    let mut pool: Vec<char> = ('\u{0D80}'..='\u{0DFF}').collect();
    pool.extend('\u{0B80}'..='\u{0BFF}');
    pool.extend(['\u{200d}', '\u{fffd}', ' ', ' ', '\n', '1']);
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    for i in 0..3000 {
        let len = (rng.next() % 200) as usize;
        let t = random_text(&mut rng, &pool, len);
        for lang in ["si", "ta"] {
            let once = convert(&t, lang).text;
            let twice = convert(&once, lang).text;
            assert_eq!(once, twice, "case {i} {lang}: {t:?}");
        }
    }
}

#[test]
fn converted_real_text_is_stable_under_a_second_pass() {
    for (lang, s) in [
        (
            "si",
            "wxl 2306$14 - 2022 fkdjeïn¾ ui 14 jeks i÷od - 2022'11'14\nf¾.= ksfõokhhs",
        ),
        ("ta", "tu;j;jkhdg; gj;jpupif mjp tpNr\\khdJ\nnts;spf;fpoik"),
    ] {
        let once = convert(s, lang).text;
        assert_eq!(convert(&once, lang).text, once);
    }
}

#[test]
fn reports_add_up() {
    let r: Report = convert("wxl 15 jeks fldgi www.x.lk", "si").report;
    assert_eq!(r.fm_words, 3);
    assert_eq!(r.label(), "fm-abhaya");
    assert!(r.converted());
}
