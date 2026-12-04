//! Which of English, FM Abhaya or Bamini a word is typed in.
//!
//! A legacy-font word is plain ASCII/Latin-1 noise to a machine, and the
//! gazette texts mix the three on one line (the Tamil gazette heading is
//! Sinhala FM + Bamini + English). The classifier is a character-bigram model
//! per class, trained on the real extracted texts of the archive (English
//! files; Sinhala files, lines without Unicode; Tamil files, lines without FM
//! glyphs), and a three-state Viterbi pass over the words of a line with a
//! switching penalty, so that a run of words stays in one class. The tables
//! are in `langid_tables.rs` (one byte-sized cost per bigram, 1/6 nat).

use std::sync::OnceLock;

use super::langid_tables::{BAM, EN, FM, SYMS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Class {
    English = 0,
    Fm = 1,
    Bamini = 2,
}

const CLASSES: [Class; 3] = [Class::English, Class::Fm, Class::Bamini];
/// Cost of changing class between two words (1/6 nat).
const SWITCH: u32 = 12;
/// Cost of starting a line in the class the file is not written in.
const START_OFF: u32 = 6;
const IMPOSSIBLE: u32 = u32::MAX / 4;

struct Model {
    /// symbol index of an ASCII char (0 = not in the alphabet)
    ascii: [u8; 128],
    high: usize,
    other: usize,
    n: usize,
    tabs: [Vec<u8>; 3],
}

fn model() -> &'static Model {
    static M: OnceLock<Model> = OnceLock::new();
    M.get_or_init(|| {
        let mut ascii = [0u8; 128];
        let count = SYMS.chars().count();
        for (k, c) in SYMS.chars().enumerate() {
            // 0 = start of word, 1 = end of word
            ascii[c as usize] = u8::try_from(k + 2).unwrap_or(0);
        }
        let n = count + 4;
        let decode = |s: &str| -> Vec<u8> {
            s.bytes()
                .filter(|b| *b >= 0x23)
                .map(|b| b - 0x23)
                .collect::<Vec<u8>>()
        };
        Model {
            ascii,
            high: n - 2,
            other: n - 1,
            n,
            tabs: [decode(EN), decode(FM), decode(BAM)],
        }
    })
}

fn symbol(m: &Model, c: char) -> usize {
    let o = c as u32;
    if c.is_ascii_digit() {
        return usize::from(m.ascii[b'0' as usize]);
    }
    if o < 128 {
        let k = usize::from(m.ascii[o as usize]);
        return if k == 0 { m.other } else { k };
    }
    if (0x80..=0x2ff).contains(&o) || (0x2000..=0x206f).contains(&o) {
        m.high
    } else {
        m.other
    }
}

/// Cost of reading `word` as `class` (lower is better).
fn cost(m: &Model, class: Class, word: &str) -> u32 {
    let tab = &m.tabs[class as usize];
    let mut prev = 0usize;
    let mut total = 0u32;
    for c in word.chars() {
        let s = symbol(m, c);
        total += u32::from(tab.get(prev * m.n + s).copied().unwrap_or(91));
        prev = s;
    }
    total += u32::from(tab.get(prev * m.n + 1).copied().unwrap_or(91));
    total
}

/// The class of every word of a line. `words[i]` is `None` for a word that
/// says nothing (digits, punctuation): it takes the class of its neighbours.
/// `allowed` lists the classes the file can hold; `home` is the one it is
/// written in.
pub(super) fn classify(words: &[Option<&str>], allowed: &[Class], home: Class) -> Vec<Class> {
    let m = model();
    let mut prev = [IMPOSSIBLE; 3];
    for &c in allowed {
        prev[c as usize] = if c == home { 0 } else { START_OFF };
    }
    let mut back: Vec<[Class; 3]> = Vec::with_capacity(words.len());
    for w in words {
        let mut cur = [IMPOSSIBLE; 3];
        let mut bp = [Class::English; 3];
        for &s in &CLASSES {
            if !allowed.contains(&s) {
                continue;
            }
            let em = w.map_or(0, |w| cost(m, s, w));
            // a one or two letter word says little: it follows its neighbours
            let switch = if w.is_some_and(|w| w.chars().count() <= 2) {
                SWITCH * 2
            } else {
                SWITCH
            };
            let mut best = (IMPOSSIBLE * 2, s);
            for &p in &CLASSES {
                if prev[p as usize] >= IMPOSSIBLE {
                    continue;
                }
                let v = prev[p as usize] + if p == s { 0 } else { switch };
                if v < best.0 {
                    best = (v, p);
                }
            }
            cur[s as usize] = best.0.saturating_add(em);
            bp[s as usize] = best.1;
        }
        back.push(bp);
        prev = cur;
    }
    let mut state = *CLASSES
        .iter()
        .filter(|c| allowed.contains(c))
        .min_by_key(|c| prev[**c as usize])
        .unwrap_or(&home);
    let mut path = vec![home; words.len()];
    for (i, bp) in back.iter().enumerate().rev() {
        path[i] = state;
        state = bp[state as usize];
    }
    path
}
