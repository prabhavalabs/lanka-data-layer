//! Repairs of text that is already Unicode but was damaged by the PDF text
//! extraction: dependent signs written twice (`පාාලන`, `திிருத்தச்`), the
//! replacement character in the middle of a word, a stray ZWJ, and Tamil
//! pre-base vowel signs left in visual order (`இலங்ைகச்`, `ேசாசலிச`).
//!
//! Every repair maps an invalid sequence to the valid one, so the function is
//! idempotent and leaves well-formed Unicode untouched.

fn is_sinhala(c: char) -> bool {
    ('\u{0D80}'..='\u{0DFF}').contains(&c)
}

fn is_tamil(c: char) -> bool {
    ('\u{0B80}'..='\u{0BFF}').contains(&c)
}

/// Dependent signs that can never be doubled.
fn is_sign(c: char) -> bool {
    matches!(c,
        '\u{0D82}' | '\u{0D83}' | '\u{0DCA}' | '\u{0DCF}'..='\u{0DD6}' | '\u{0DD8}'..='\u{0DDF}'
        | '\u{0DF2}' | '\u{0DF3}'
        | '\u{0B82}' | '\u{0BBE}'..='\u{0BC2}' | '\u{0BC6}'..='\u{0BC8}' | '\u{0BCA}'..='\u{0BCD}' | '\u{0BD7}')
}

fn is_tamil_consonant(c: char) -> bool {
    matches!(c, '\u{0B95}' | '\u{0B99}' | '\u{0B9A}' | '\u{0B9C}' | '\u{0B9E}' | '\u{0B9F}'
        | '\u{0BA3}' | '\u{0BA4}' | '\u{0BA8}'..='\u{0BAA}' | '\u{0BAE}'..='\u{0BB9}')
}

const PULLI: char = '\u{0BCD}';

/// Repairs one word that holds Sinhala or Tamil letters.
#[must_use]
pub(super) fn repair_word(s: &str) -> String {
    let sinhala = s.chars().any(is_sinhala);
    let mut out: Vec<char> = Vec::with_capacity(s.len());
    for c in s.chars() {
        if c == '\u{FFFD}' {
            continue;
        }
        if is_sign(c) && out.last() == Some(&c) {
            continue;
        }
        if sinhala && matches!(c, '\u{200D}' | '\u{200C}') && out.last() != Some(&'\u{0DCA}') {
            continue;
        }
        out.push(c);
    }
    // moving one sign can expose the next one (`ேைக`): until nothing moves
    for _ in 0..4 {
        if !out.iter().any(|&c| is_tamil(c)) {
            break;
        }
        let moved = tamil_visual_order(out.clone());
        if moved == out {
            break;
        }
        out = moved;
    }
    out.into_iter().collect()
}

/// Moves ெ ே ை behind the consonant they belong to when they stand where no
/// consonant can carry them (word start, after a pulli, a vowel or a sign),
/// and joins ெ/ே + ா into ொ/ோ and ெ + ௗ into ௌ.
fn tamil_visual_order(cs: Vec<char>) -> Vec<char> {
    let mut out: Vec<char> = Vec::with_capacity(cs.len());
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        let pre = matches!(c, '\u{0BC6}' | '\u{0BC7}' | '\u{0BC8}');
        let carried = out.last().is_some_and(|&p| is_tamil_consonant(p));
        if pre && !carried && cs.get(i + 1).is_some_and(|&n| is_tamil_consonant(n)) {
            // the cluster after the sign: consonant (pulli consonant)*
            let mut j = i + 1;
            out.push(cs[j]);
            j += 1;
            while cs.get(j) == Some(&PULLI) && cs.get(j + 1).is_some_and(|&n| is_tamil_consonant(n))
            {
                out.push(PULLI);
                out.push(cs[j + 1]);
                j += 2;
            }
            match (c, cs.get(j)) {
                ('\u{0BC6}', Some('\u{0BBE}')) => {
                    out.push('\u{0BCA}');
                    j += 1;
                }
                ('\u{0BC7}', Some('\u{0BBE}')) => {
                    out.push('\u{0BCB}');
                    j += 1;
                }
                ('\u{0BC6}', Some('\u{0BD7}')) => {
                    out.push('\u{0BCC}');
                    j += 1;
                }
                _ => out.push(c),
            }
            i = j;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::repair_word;

    #[test]
    fn collapses_doubled_signs_and_drops_replacement_characters() {
        assert_eq!(repair_word("පාාලන"), "පාලන");
        assert_eq!(repair_word("අංංක"), "අංක");
        assert_eq!(repair_word("සංංශෝ\u{fffd}ෝ\u{fffd}ධන"), "සංශෝධන");
        assert_eq!(repair_word("திிருத்தச்"), "திருத்தச்");
        assert_eq!(repair_word("மாாநகர"), "மாநகர");
    }

    #[test]
    fn keeps_the_zwj_of_conjuncts_and_drops_stray_ones() {
        assert_eq!(
            repair_word("ප්\u{200d}රජාතාන්ත්\u{200d}රික"),
            "ප්\u{200d}රජාතාන්ත්\u{200d}රික"
        );
        assert_eq!(repair_word("සං\u{200d}\u{200d}\u{fffd}රක්ෂණ"), "සංරක්ෂණ");
    }

    #[test]
    fn puts_tamil_prefix_signs_behind_their_consonant() {
        assert_eq!(repair_word("இலங்ைகச்"), "இலங்கைச்");
        assert_eq!(repair_word("ேசாசலிச"), "சோசலிச");
        assert_eq!(repair_word("ெகாழும்பு"), "கொழும்பு");
        // already valid: untouched
        assert_eq!(repair_word("கொழும்பு"), "கொழும்பு");
        assert_eq!(repair_word("இலங்கைச்"), "இலங்கைச்");
    }
}
