//! Bamini (the Sri Lankan Tamil legacy font) to Unicode Tamil.
//!
//! Bamini is a visual-order encoding on the ASCII keyboard: the pre-base vowel
//! signs ெ (`n`), ே (`N`) and ை (`i`) come before the consonant, the split
//! vowels ொ ோ are `n` / `N` + consonant + `h` (ா), the signs ா ி ீ and the
//! pulli ் follow the consonant (`h`, `p`, `P`, `;`), and the consonants with
//! u / uu are glyphs of their own (`F` = கு, `$` = கூ). The Grantha letters
//! ஜ ஷ ஸ ஹ are `[ \ ] \``, ஸ்ரீ is `=`, ஃ is `"` and `>` is the comma. The
//! table follows the public Bamini keyboard map and was checked against the
//! extracted gazette text (Friday = `nts;spf;fpoik` = வெள்ளிக்கிழமை).

use super::Unknown;

/// Base consonant letters (with the inherent a).
fn consonant(c: char) -> Option<&'static str> {
    Some(match c {
        'f' => "க",
        'q' => "ங",
        'r' => "ச",
        'Q' => "ஞ",
        'l' => "ட",
        'z' => "ண",
        'j' => "த",
        'e' => "ந",
        'd' => "ன",
        'g' => "ப",
        'k' => "ம",
        'a' => "ய",
        'u' => "ர",
        'y' => "ல",
        's' => "ள",
        't' => "வ",
        'o' => "ழ",
        'w' => "ற",
        '[' => "ஜ",
        '\\' => "ஷ",
        ']' => "ஸ",
        '`' => "ஹ",
        _ => return None,
    })
}

/// Pre-composed consonant + u / uu / i glyphs.
fn composed(c: char) -> Option<&'static str> {
    Some(match c {
        'F' => "கு",
        '$' => "கூ",
        'R' => "சு",
        '#' => "சூ",
        'L' => "டு",
        '^' => "டூ",
        'Z' => "ணு",
        'J' => "து",
        'E' => "நு",
        'D' => "னு",
        'G' => "பு",
        'K' => "மு",
        '%' => "மூ",
        'A' => "யு",
        'U' => "ரு",
        '&' => "ரூ",
        'Y' => "லு",
        'S' => "ளு",
        'T' => "வு",
        'O' => "ழு",
        '*' => "ழூ",
        'W' => "று",
        'H' => "ர்",
        'b' => "டி",
        'B' => "டீ",
        _ => return None,
    })
}

fn vowel(c: char) -> Option<&'static str> {
    Some(match c {
        'm' => "அ",
        'M' => "ஆ",
        ',' => "இ",
        '<' => "ஈ",
        'c' => "உ",
        'C' => "ஊ",
        'v' => "எ",
        'V' => "ஏ",
        'I' => "ஐ",
        'x' => "ஒ",
        'X' => "ஓ",
        '"' => "ஃ",
        '=' => "ஸ்ரீ",
        '>' => ",",
        _ => return None,
    })
}

/// The uu sign that follows some of the pre-composed u glyphs (`Z}` = ணூ,
/// `A{` = யூ, `G+` = பூ): the font has more than one spelling of it.
fn uu_after(base: char, next: char) -> bool {
    matches!(
        (base, next),
        ('Z' | 'J' | 'E' | 'D' | 'Y' | 'W', '}') | ('G' | 'A' | 'T', '+' | '{')
    )
}

/// Converts one whitespace-free word of Bamini text.
pub(super) fn convert_word(src: &str, unknown: &mut Unknown) -> String {
    let cs: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len() * 3);
    let mut i = 0;
    while i < cs.len() {
        let (t, n) = syllable(&cs[i..], unknown);
        out.push_str(&t);
        i += n.max(1);
    }
    out
}

fn syllable(cs: &[char], unknown: &mut Unknown) -> (String, usize) {
    let c0 = cs[0];
    let mut i = 0;
    // the one word where the au sign is common enough to be worth reading: கௌரவ (Hon.)
    if cs.starts_with(&['n', 'f', 's', 'u']) {
        return ("கௌ".to_owned(), 3);
    }
    let pre = match c0 {
        'n' | 'N' | 'i'
            if cs
                .get(1)
                .is_some_and(|&c| consonant(c).is_some() || composed(c).is_some()) =>
        {
            i += 1;
            Some(c0)
        }
        _ => None,
    };
    let mut c = cs.get(i).copied().unwrap_or(c0);
    let mut text = String::new();
    // in some files ரி, ரீ and ர் are `hp`, `hP` and `h;`: an `h` that no consonant can carry as ா
    let ra = pre.is_none() && c == 'h' && matches!(cs.get(i + 1), Some(';' | 'p' | 'P'));
    if ra {
        c = 'u';
    }
    if c == 'x' && cs.get(i + 1) == Some(&'s') && pre.is_none() {
        return ("ஔ".to_owned(), 2);
    }
    if let Some(t) = consonant(c) {
        text.push_str(t);
        i += 1;
        // sign after the consonant
        let mut sign = None;
        if let Some(&s) = cs.get(i) {
            sign = match s {
                // `h` followed by a sign is the letter ர (see above), not ா
                'h' if matches!(cs.get(i + 1), Some(';' | 'p' | 'P')) => None,
                'h' => Some("ா"),
                'p' => Some("ி"),
                'P' => Some("ீ"),
                ';' => Some("்"),
                '{' if matches!(c, '[' | '\\' | ']' | '`') => Some("ு"),
                '_' if matches!(c, '[' | '\\' | ']' | '`') => Some("ூ"),
                // ய + { = யூ, ப + + = பூ: the uu sign of the plain letters
                '+' | '{' if !matches!(c, '[' | '\\' | ']' | '`') => Some("ூ"),
                _ => None,
            };
            if sign.is_some() {
                i += 1;
            }
        }
        match (pre, sign) {
            (Some('n'), Some("ா")) => text.push('ொ'),
            (Some('N'), Some("ா")) => text.push('ோ'),
            (p, s) => {
                match p {
                    Some('n') => text.push('ெ'),
                    Some('N') => text.push('ே'),
                    Some('i') => text.push('ை'),
                    _ => {}
                }
                if let Some(s) = s {
                    text.push_str(s);
                }
            }
        }
        return (text, i);
    }
    if let Some(t) = composed(c) {
        text.push_str(t);
        i += 1;
        if let Some(&n) = cs.get(i)
            && uu_after(c, n)
        {
            text.pop();
            text.push('ூ');
            i += 1;
        }
        match pre {
            Some('n') => text.push('ெ'),
            Some('N') => text.push('ே'),
            Some('i') => text.push('ை'),
            _ => {}
        }
        return (text, i);
    }
    if let Some(t) = vowel(c) {
        return (t.to_owned(), 1);
    }
    if let Some(p) = super::symbol_font_char(c) {
        return (p.to_string(), 1);
    }
    // a sign whose consonant the extraction left in the word before
    match c {
        'h' => return ("ா".to_owned(), 1),
        'p' => return ("ி".to_owned(), 1),
        'P' => return ("ீ".to_owned(), 1),
        _ => {}
    }
    // a pre-base sign with no consonant to carry it, or a glyph the map does not know
    if c.is_ascii_alphabetic() || (!c.is_ascii() && !('\u{2000}'..='\u{206F}').contains(&c)) {
        unknown.add(c);
    }
    (c.to_string(), 1)
}
