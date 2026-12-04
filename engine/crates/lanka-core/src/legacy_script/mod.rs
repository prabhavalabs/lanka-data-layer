//! Legacy-font Sinhala and Tamil text to Unicode (13 §1.5, "Sinhala and Tamil
//! text").
//!
//! The extracted text of most Sinhala and Tamil gazette PDFs is not Unicode:
//! the PDFs embed the legacy fonts of the Sri Lankan government press, and the
//! text layer holds their glyph codes, which read as ASCII/Latin-1 noise.
//! Evidence from the archive (see the module docs of [`fm`] and [`bamini`]):
//!
//! * **FM Abhaya** (the FM family keyboard) for Sinhala: the bulk of the
//!   Sinhala files, and the Sinhala heading of every Tamil gazette.
//! * **Bamini** for Tamil: the bulk of the Tamil files.
//! * Unicode, from 2024 on, with extraction damage (doubled vowel signs,
//!   replacement characters, Tamil vowel signs in visual order), repaired by
//!   [`uni`].
//! * English, anywhere (acronyms, names, references).
//!
//! A file can hold several of them (a Sinhala FM heading, then a Unicode body;
//! a Tamil file with a Sinhala FM heading on the same line as the Bamini
//! one), so the text is read line by line and word by word: [`langid`]
//! decides which class each word is in, and the matching converter rewrites
//! it. English, digits and anything already Unicode stay as they are. A glyph
//! code the map does not know is kept as it is and counted in
//! [`Report::unknown`].
//!
//! The functions are pure and idempotent on Unicode text.

use std::collections::BTreeMap;

mod bamini;
mod fm;
mod langid;
mod langid_tables;
mod uni;

use langid::Class;

/// Glyph codes the converters did not know, with their counts.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Unknown(pub BTreeMap<char, u64>);

impl Unknown {
    pub(crate) fn add(&mut self, c: char) {
        *self.0.entry(c).or_default() += 1;
    }

    /// Total number of unknown glyphs.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.0.values().sum()
    }

    fn merge(&mut self, other: &Unknown) {
        for (c, n) in &other.0 {
            *self.0.entry(*c).or_default() += n;
        }
    }
}

/// What was found in a text and what was done to it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Words converted from FM Abhaya.
    pub fm_words: u64,
    /// Words converted from Bamini.
    pub bamini_words: u64,
    /// Words left as English (or any other Latin text).
    pub english_words: u64,
    /// Words that were already Sinhala or Tamil Unicode.
    pub unicode_words: u64,
    /// Unicode words that needed a repair.
    pub repaired_words: u64,
    pub unknown: Unknown,
}

impl Report {
    /// The encodings found, for a report: `fm-abhaya`, `bamini`,
    /// `fm-abhaya+bamini`, `unicode` or `none`.
    #[must_use]
    pub fn label(&self) -> &'static str {
        // a few stray words (a name in English caught as FM) do not make an encoding
        let share = |n: u64| {
            let total = self.fm_words + self.bamini_words + self.unicode_words;
            total > 0 && n * 20 >= total
        };
        match (share(self.fm_words), share(self.bamini_words)) {
            (true, true) => "fm-abhaya+bamini",
            (true, false) => "fm-abhaya",
            (false, true) => "bamini",
            (false, false) if self.unicode_words > 0 => "unicode",
            (false, false) => "none",
        }
    }

    /// True when any word was converted from a legacy font.
    #[must_use]
    pub fn converted(&self) -> bool {
        self.fm_words + self.bamini_words > 0
    }

    fn merge(&mut self, o: &Report) {
        self.fm_words += o.fm_words;
        self.bamini_words += o.bamini_words;
        self.english_words += o.english_words;
        self.unicode_words += o.unicode_words;
        self.repaired_words += o.repaired_words;
        self.unknown.merge(&o.unknown);
    }
}

/// The converted text with its report.
#[derive(Debug, Clone)]
pub struct Converted {
    pub text: String,
    pub report: Report,
}

/// True for the languages with legacy fonts (`si`, `ta`).
#[must_use]
pub fn applies_to(lang: &str) -> bool {
    matches!(lang, "si" | "ta")
}

fn is_script(c: char) -> bool {
    matches!(c, '\u{0D80}'..='\u{0DFF}' | '\u{0B80}'..='\u{0BFF}')
}

/// The glyph codes of the symbol fonts (Symbol, Wingdings) that Word puts in
/// the private use area: `U+F03B` is the `;` of the Symbol font, a real
/// punctuation mark and not the FM letter. `U+F0B7` is the Symbol bullet.
pub(crate) fn symbol_font_char(c: char) -> Option<char> {
    match c {
        '\u{F020}'..='\u{F03F}' => char::from_u32(c as u32 - 0xF000),
        '\u{F0B7}' => Some('\u{2022}'),
        _ => None,
    }
}

fn symbol_fonts_to_text(s: &str) -> String {
    s.chars()
        .map(|c| symbol_font_char(c).unwrap_or(c))
        .collect()
}

enum Tok {
    /// Already Sinhala or Tamil.
    Unicode,
    /// An address, a roman numeral: Latin whatever the font of the line.
    Keep,
    /// Digits and punctuation only.
    Neutral,
    /// Letters of some Latin-1 text.
    Word,
}

/// `www.documents.gov.lk`, `info@x.lk`, `https://…`.
fn is_address(tok: &str) -> bool {
    let t = tok.to_ascii_lowercase();
    t.contains("www.")
        || t.contains("http")
        || t.contains(".gov.lk")
        || (t.contains('@') && t.contains('.'))
}

/// `I`, `(II)`, `IV.`, `X`: a roman numeral is not a legacy-font word.
fn is_roman(tok: &str) -> bool {
    let core = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let upper = core.chars().all(|c| matches!(c, 'I' | 'V' | 'X'));
    let lower = core.chars().all(|c| matches!(c, 'i' | 'v' | 'x'));
    (1..=4).contains(&core.len())
        && (upper || lower)
        && !core.contains("VV")
        && !core.contains("vv")
}

fn kind(tok: &str) -> Tok {
    if tok.chars().any(is_script) {
        Tok::Unicode
    } else if is_address(tok) {
        Tok::Keep
    } else if is_roman(tok) {
        Tok::Neutral
    } else if tok.chars().any(|c| c.is_alphabetic() || (c as u32) >= 0x80) {
        Tok::Word
    } else {
        Tok::Neutral
    }
}

/// Converts the text of a file in `lang` (`si` or `ta`; any other language is
/// returned as it is).
#[must_use]
pub fn convert(text: &str, lang: &str) -> Converted {
    let mut report = Report::default();
    if !applies_to(lang) {
        return Converted {
            text: text.to_owned(),
            report,
        };
    }
    let (allowed, home): (&[Class], Class) = if lang == "ta" {
        (&[Class::English, Class::Fm, Class::Bamini], Class::Bamini)
    } else {
        (&[Class::English, Class::Fm], Class::Fm)
    };
    let mut out = String::with_capacity(text.len() * 2);
    for line in text.split_inclusive('\n') {
        convert_line(line, allowed, home, &mut out, &mut report);
    }
    Converted { text: out, report }
}

fn convert_line(line: &str, allowed: &[Class], home: Class, out: &mut String, report: &mut Report) {
    // split into words and the whitespace between them
    let mut pieces: Vec<(&str, bool)> = Vec::new();
    let mut start = 0;
    let mut in_ws = None;
    for (i, c) in line.char_indices() {
        let ws = c.is_whitespace();
        match in_ws {
            Some(prev) if prev == ws => {}
            Some(prev) => {
                pieces.push((&line[start..i], prev));
                start = i;
                in_ws = Some(ws);
            }
            None => in_ws = Some(ws),
        }
    }
    if let Some(ws) = in_ws {
        pieces.push((&line[start..], ws));
    }
    let kinds: Vec<Option<Tok>> = pieces
        .iter()
        .map(|(p, ws)| (!ws).then(|| kind(p)))
        .collect();
    // the words the classifier looks at
    let words: Vec<Option<&str>> = pieces
        .iter()
        .zip(&kinds)
        .filter_map(|((p, _), k)| match k {
            Some(Tok::Word) => Some(Some(*p)),
            Some(Tok::Neutral) => Some(None),
            _ => None,
        })
        .collect();
    let mut classes = if words.iter().any(Option::is_some) {
        langid::classify(&words, allowed, home)
    } else {
        Vec::new()
    };
    glue_split_signs(&words, &mut classes);
    let mut next = 0;
    for ((p, _), k) in pieces.iter().zip(&kinds) {
        match k {
            None | Some(Tok::Keep) => out.push_str(p),
            Some(Tok::Unicode) => {
                report.unicode_words += 1;
                let fixed = uni::repair_word(p);
                if fixed != *p {
                    report.repaired_words += 1;
                }
                out.push_str(&fixed);
            }
            Some(Tok::Neutral) => {
                let class = classes.get(next).copied().unwrap_or(home);
                next += 1;
                match class {
                    Class::Fm => out.push_str(&fm::convert_neutral(p)),
                    // the Bamini comma
                    Class::Bamini => out.push_str(&p.replace('>', ",")),
                    Class::English => out.push_str(&symbol_fonts_to_text(p)),
                }
            }
            Some(Tok::Word) => {
                let class = classes.get(next).copied().unwrap_or(home);
                next += 1;
                match class {
                    Class::English => {
                        report.english_words += 1;
                        out.push_str(&symbol_fonts_to_text(p));
                    }
                    Class::Fm => {
                        report.fm_words += 1;
                        out.push_str(&fm::convert_word(p, &mut report.unknown));
                    }
                    Class::Bamini => {
                        report.bamini_words += 1;
                        let t = bamini::convert_word(p, &mut report.unknown);
                        // the extraction sometimes puts a space between a consonant and its sign
                        if p.starts_with(['h', 'p', 'P', ';']) {
                            let kept = out.trim_end_matches([' ', '\t']).len();
                            let gap = &out[kept..];
                            if !gap.is_empty()
                                && out[..kept]
                                    .chars()
                                    .next_back()
                                    .is_some_and(|c| ('\u{0B95}'..='\u{0BB9}').contains(&c))
                            {
                                out.truncate(kept);
                            }
                        }
                        out.push_str(&t);
                    }
                }
            }
        }
    }
}

/// The extraction sometimes cuts a Bamini word after a bare consonant: the
/// sign (`h`, `p`, `P`) or the rest of the word starts the next token. A word
/// of that shape right after a Bamini word that ends in a bare consonant
/// belongs to it, whatever its letters look like on their own.
fn glue_split_signs(words: &[Option<&str>], classes: &mut [Class]) {
    for k in 1..classes.len() {
        let (Some(prev), Some(w)) = (words[k - 1], words[k]) else {
            continue;
        };
        if classes[k] != Class::Bamini
            && classes[k - 1] == Class::Bamini
            && w.starts_with(['h', 'p', 'P'])
            && (w.chars().count() <= 2 || w.contains(';'))
            && prev.ends_with(|c: char| "fqrQlzjedgkauystowF".contains(c))
        {
            classes[k] = Class::Bamini;
        }
    }
}

/// Sums reports (for a scan over many files).
pub fn merge_reports(into: &mut Report, from: &Report) {
    into.merge(from);
}

#[cfg(test)]
mod tests;
