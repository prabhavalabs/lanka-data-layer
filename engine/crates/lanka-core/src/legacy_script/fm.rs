//! FM Abhaya (and the FM family that shares its keyboard) to Unicode Sinhala.
//!
//! The legacy font stores a Sinhala syllable as a run of glyphs in *visual*
//! order: the kombuva (`f`, ෙ) comes before the consonant it belongs to, the
//! vowel signs, al-lakuna (`a`), yansaya (`H`) and rakaransaya (`%`) after it,
//! and a good part of the consonant + vowel-sign combinations are single
//! pre-composed glyphs in the Latin-1 range (`ú` = වි, `ï` = ම්, `È` = දි).
//! This module rebuilds Unicode syllables from that stream: it reads the
//! glyphs of one syllable, then writes consonant, joiners, vowel sign and
//! al-lakuna in the canonical Unicode order, composing the split vowels
//! (ෙ + ා = ො, ෙ + ා + ් = ෝ, ෙ + ් = ේ, ෙ + ෟ = ෞ, ෙෙ = ෛ).

use super::Unknown;

const RAKARA: &str = "\u{0DCA}\u{200D}\u{0DBB}"; // ්‍ර
const YANSAYA: &str = "\u{0DCA}\u{200D}\u{0DBA}"; // ්‍ය
const REPAYA: &str = "\u{0DBB}\u{0DCA}\u{200D}"; // ර්‍
const HAL: char = '\u{0DCA}';

/// What a glyph is.
#[derive(Clone, Copy)]
pub(super) enum G {
    /// Independent vowel letter.
    Vowel(&'static str),
    /// Base consonant.
    Cons(&'static str),
    /// Pre-composed conjunct that still takes joiners and signs (ද්‍ර).
    Cluster(&'static str),
    /// Consonant + al-lakuna in one glyph (ම්).
    Hal(&'static str),
    /// A complete syllable in one glyph (වි).
    Final(&'static str),
    /// Consonant + al-lakuna + ZWJ, waiting for the next consonant (ක්‍).
    Conj(&'static str),
    /// Punctuation and symbols.
    Lit(&'static str),
}

include!("fm_table.rs");

/// Words after which a trailing `:` is a colon and not the letter ථ (the
/// page heading `fldgi:` = `කොටස:` is on every gazette page).
const COLON_AFTER: &[&str] = &["fldgi"];

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Sign {
    #[default]
    None,
    Aa,
    Ae,
    Aae,
    U,
    Uu,
    I,
    Ii,
    Ru,
    Ruu,
    Gaa,
}

impl Sign {
    fn text(self) -> &'static str {
        match self {
            Sign::None => "",
            Sign::Aa => "\u{0DCF}",
            Sign::Ae => "\u{0DD0}",
            Sign::Aae => "\u{0DD1}",
            Sign::U => "\u{0DD4}",
            Sign::Uu => "\u{0DD6}",
            Sign::I => "\u{0DD2}",
            Sign::Ii => "\u{0DD3}",
            Sign::Ru => "\u{0DD8}",
            Sign::Ruu => "\u{0DF2}",
            Sign::Gaa => "\u{0DDF}",
        }
    }
}

fn sign_of(c: char) -> Option<Sign> {
    Some(match c {
        'd' => Sign::Aa,
        'e' => Sign::Ae,
        'E' => Sign::Aae,
        'q' | '=' => Sign::U,
        'Q' | '+' => Sign::Uu,
        's' => Sign::I,
        'S' => Sign::Ii,
        'D' => Sign::Ru,
        '!' => Sign::Gaa,
        _ => return None,
    })
}

/// Words whose ේ reaches the text layer as ෙ (the al-lakuna of the vowel sign is
/// not extracted): the gazette heading template, on every page. Found by
/// counting the converted words of the archive against their ේ spelling.
const LOST_AL_LAKUNA: &[(&str, &str)] = &[
    (
        "\u{0DC0}\u{0DD2}\u{0DC1}\u{0DD9}\u{0DC2}",
        "\u{0DC0}\u{0DD2}\u{0DC1}\u{0DDA}\u{0DC2}",
    ), // විශෙෂ
    ("\u{0DA1}\u{0DD9}\u{0DAF}", "\u{0DA1}\u{0DDA}\u{0DAF}"), // ඡෙද
];

/// Converts one whitespace-free word of FM text.
pub(super) fn convert_word(src: &str, unknown: &mut Unknown) -> String {
    let mut out = convert_word_raw(src, unknown);
    for (from, to) in LOST_AL_LAKUNA {
        if out.contains(from) {
            out = out.replace(from, to);
        }
    }
    out
}

fn convert_word_raw(src: &str, unknown: &mut Unknown) -> String {
    let cs: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len() * 2);
    let mut i = 0;
    while i < cs.len() {
        let rest = &cs[i..];
        // the font's quotation marks: —word˜
        if rest[0] == '\u{2014}' && i == 0 && cs.len() > 1 {
            out.push('\u{201C}');
            i += 1;
            continue;
        }
        if rest[0] == '\u{02DC}' {
            out.push('\u{201D}');
            i += 1;
            continue;
        }
        if rest.len() == 1 && rest[0] == ':' && i > 0 {
            let head: String = cs[..i].iter().collect();
            if COLON_AFTER.iter().any(|w| head.ends_with(w)) {
                out.push(':');
                break;
            }
        }
        let (text, n) = syllable(rest, unknown);
        out.push_str(&text);
        i += n.max(1);
    }
    out
}

/// Converts the punctuation of a token that has no letters (`2015'01'30`).
pub(super) fn convert_neutral(src: &str) -> String {
    src.chars()
        .map(|c| match c {
            '\'' => '.',
            '"' => ',',
            '$' => '/',
            '^' => '(',
            '&' => ')',
            '@' => '?',
            c => c,
        })
        .collect()
}

/// One syllable (or one stray character) from the front of `cs`; returns the
/// Unicode text and the number of glyphs consumed.
fn syllable(cs: &[char], unknown: &mut Unknown) -> (String, usize) {
    let mut i = 0;
    // kombuva before the consonant
    let mut pre = 0u8;
    while pre < 2 && cs.get(i) == Some(&'f') {
        pre += 1;
        i += 1;
    }
    let Some((base, kind, used)) = read_base(&cs[i..]) else {
        if pre > 0 {
            // a kombuva with nothing to carry
            return (if pre == 2 { "\u{0DDB}" } else { "\u{0DD9}" }.to_owned(), i);
        }
        return (stray(cs[0], unknown), 1);
    };
    i += used;
    if kind == Kind::Lit {
        return (base, i);
    }

    let mut joiners = String::new();
    let mut reph = false;
    let mut sign = Sign::None;
    let mut hal = false;
    let mut anusvara = false;
    let mut visarga = false;
    let mut base = base;
    let takes_joiners = matches!(kind, Kind::Cons | Kind::Cluster | Kind::FinalI);
    // a pre-composed `ි` glyph followed by a rakaransaya or yansaya (`ú%`): the
    // joiner goes between the consonant and the vowel sign
    let mut tail = String::new();
    if kind == Kind::FinalI
        && let Some(last) = base.chars().last()
        && matches!(cs.get(i), Some('%' | ']' | 'H'))
    {
        base.pop();
        tail.push(last);
    }
    while let Some(&c) = cs.get(i) {
        match c {
            '%' | ']' if takes_joiners => joiners.push_str(RAKARA),
            'H' if takes_joiners && sign == Sign::None => joiners.push_str(YANSAYA),
            '_' if takes_joiners && !reph => reph = true,
            'a' | 'A' if !hal => hal = true,
            'x' if !anusvara => anusvara = true,
            '#' if !visarga => visarga = true,
            'D' if sign == Sign::Ru => sign = Sign::Ruu,
            // after a consonant, a backtick that starts no prenasalised letter is the u sign
            '`' if sign == Sign::None
                && kind != Kind::Final
                && !matches!(
                    cs.get(i + 1),
                    Some(
                        '.' | 'P' | 'v' | 'o' | 'j' | 'O' | 'G' | 'y' | 'ÿ' | '¥' | 'ê' | 'ú' | 'È'
                    )
                ) =>
            {
                sign = Sign::U;
            }
            c => match sign_of(c) {
                Some(s) if sign == Sign::None && kind != Kind::Final => sign = s,
                _ => break,
            },
        }
        i += 1;
    }

    let mut text = String::new();
    if reph {
        text.push_str(REPAYA);
    }
    text.push_str(&base);
    text.push_str(&joiners);
    text.push_str(&tail);

    // the font draws රු and රූ with the ැ and ෑ glyphs
    if text == "\u{0DBB}" && joiners.is_empty() && pre == 0 {
        sign = match sign {
            Sign::Ae => Sign::U,
            Sign::Aae => Sign::Uu,
            s => s,
        };
    }

    if kind == Kind::Vowel
        && let Some(v) = vowel_letter(&text, pre, sign, hal)
    {
        text = v.to_owned();
        sign = Sign::None;
        hal = false;
        pre = 0;
    }

    // the vowel sign, in canonical order
    match pre {
        2 => {
            text.push('\u{0DDB}');
            text.push_str(sign.text());
        }
        1 => match (sign, hal) {
            (Sign::Aa, true) => text.push('\u{0DDD}'),
            (Sign::Aa, false) => text.push('\u{0DDC}'),
            (Sign::Gaa, _) => text.push('\u{0DDE}'),
            (Sign::None, true) => {
                strip_hal(&mut text);
                text.push('\u{0DDA}');
            }
            (Sign::None, false) if kind == Kind::Hal && joiners.is_empty() => {
                strip_hal(&mut text);
                text.push('\u{0DDA}');
            }
            (s, h) => {
                text.push('\u{0DD9}');
                text.push_str(s.text());
                if h {
                    text.push(HAL);
                }
            }
        },
        _ => {
            text.push_str(sign.text());
            if hal {
                text.push(HAL);
            }
        }
    }
    if anusvara {
        text.push('\u{0D82}');
    }
    if visarga {
        text.push('\u{0D83}');
    }
    (text, i)
}

fn strip_hal(text: &mut String) {
    if text.ends_with(HAL) {
        text.pop();
    }
}

/// The independent vowels that the legacy font writes as a vowel + a sign.
fn vowel_letter(base: &str, pre: u8, sign: Sign, hal: bool) -> Option<&'static str> {
    Some(match (base, pre, sign, hal) {
        ("\u{0D85}", 0, Sign::Aa, false) => "\u{0D86}", // wd ආ
        ("\u{0D85}", 0, Sign::Ae, false) => "\u{0D87}", // we ඇ
        ("\u{0D85}", 0, Sign::Aae, false) => "\u{0D88}", // wE ඈ
        ("\u{0D8B}", 0, Sign::Gaa, false) => "\u{0D8C}", // W! ඌ
        ("\u{0D8D}", 0, Sign::Ru, false) => "\u{0D8E}", // RD ඎ
        ("\u{0D91}", 0, Sign::None, true) => "\u{0D92}", // ta ඒ
        ("\u{0D91}", 1, Sign::None, false) => "\u{0D93}", // ft ඓ
        ("\u{0D94}", 0, Sign::Gaa, false) => "\u{0D96}", // T! ඖ
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Vowel,
    Cons,
    Cluster,
    Hal,
    Final,
    /// A final glyph that ends in the vowel sign ි or ී.
    FinalI,
    /// Punctuation: no syllable.
    Lit,
}

/// The base of a syllable: conjunct prefixes + consonant, or one glyph.
fn read_base(cs: &[char]) -> Option<(String, Kind, usize)> {
    let mut i = 0;
    let mut text = String::new();
    // prenasalised consonants and a few conjuncts are written with a backtick
    if cs.first() == Some(&'`') {
        // the pre-composed ඳ forms: `ÿ = ඳු, `¥ = ඳූ, `È = ඳි, `ê = ද්‍ධි, `ú = ද්‍වි
        match cs.get(1)? {
            'ÿ' => return Some(("\u{0DB3}\u{0DD4}".to_owned(), Kind::Final, 2)),
            '¥' => return Some(("\u{0DB3}\u{0DD6}".to_owned(), Kind::Final, 2)),
            'È' => return Some(("\u{0DB3}\u{0DD2}".to_owned(), Kind::FinalI, 2)),
            'ê' => {
                return Some((
                    "\u{0DAF}\u{0DCA}\u{200D}\u{0DB0}\u{0DD2}".to_owned(),
                    Kind::FinalI,
                    2,
                ));
            }
            'ú' => {
                return Some((
                    "\u{0DAF}\u{0DCA}\u{200D}\u{0DC0}\u{0DD2}".to_owned(),
                    Kind::FinalI,
                    2,
                ));
            }
            _ => {}
        }
        let t = match cs.get(1)? {
            '.' | 'y' => "\u{0D9F}",
            'P' => "\u{0DA6}",
            'v' => "\u{0DAC}",
            'o' => "\u{0DB3}",
            'j' => "\u{0DAF}\u{0DCA}\u{200D}\u{0DC0}",
            'O' => "\u{0DAF}\u{0DCA}\u{200D}\u{0DB0}",
            'G' => "\u{0DA7}\u{0DCA}\u{200D}\u{0DA8}",
            _ => return None,
        };
        return Some((t.to_owned(), Kind::Cons, 2));
    }
    // CO = ඣ
    if cs.first() == Some(&'C') && cs.get(1) == Some(&'O') {
        return Some(("\u{0DA3}".to_owned(), Kind::Cons, 2));
    }
    while let Some(G::Conj(t)) = cs.get(i).and_then(|&c| glyph(c)) {
        text.push_str(t);
        i += 1;
    }
    let c = *cs.get(i)?;
    let g = glyph(c)?;
    i += 1;
    let (t, kind) = match g {
        G::Vowel(t) => (t, Kind::Vowel),
        G::Cons(t) => (t, Kind::Cons),
        G::Cluster(t) => (t, Kind::Cluster),
        G::Hal(t) => (t, Kind::Hal),
        G::Final(t) => (
            t,
            if t.ends_with('\u{0DD2}') || t.ends_with('\u{0DD3}') {
                Kind::FinalI
            } else {
                Kind::Final
            },
        ),
        G::Lit(t) if text.is_empty() => return Some((t.to_owned(), Kind::Lit, i)),
        G::Lit(t) => (t, Kind::Final),
        G::Conj(t) => (t, Kind::Final),
    };
    text.push_str(t);
    Some((text, kind, i))
}

/// A character that starts no syllable: a lone sign, or something unknown.
fn stray(c: char, unknown: &mut Unknown) -> String {
    if let Some(p) = super::symbol_font_char(c) {
        return p.to_string();
    }
    if let Some(s) = sign_of(c) {
        return s.text().to_owned();
    }
    match c {
        'a' | 'A' => HAL.to_string(),
        'x' => "\u{0D82}".to_owned(),
        '#' => "\u{0D83}".to_owned(),
        'H' => YANSAYA.to_owned(),
        '%' | ']' => "%".to_owned(),
        '_' => REPAYA.to_owned(),
        c if c.is_ascii_alphanumeric() || c.is_ascii_whitespace() || c.is_ascii_punctuation() => {
            if c.is_ascii_punctuation() && !matches!(c, '-' | '/' | '.' | ',' | ':' | ';') {
                unknown.add(c);
            }
            c.to_string()
        }
        c => {
            // general punctuation (dashes, quotes, ellipsis) is real punctuation
            if !('\u{2000}'..='\u{206F}').contains(&c) {
                unknown.add(c);
            }
            c.to_string()
        }
    }
}
