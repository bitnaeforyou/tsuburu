//! Text normalisation shared by the searchable stores.
//!
//! OCR gets a final consonant wrong far more often than it gets a whole
//! syllable wrong. Comparing decomposed jamo instead of syllables lets a
//! one-jamo error still match, at the cost of a slightly longer string.
//!
//! Both the dialogue corpus and the metadata snapshot match Korean this way,
//! so it lives here rather than in either of them.
//!
//! Anything that is neither Hangul nor ASCII — kana, kanji, hanzi, Cyrillic —
//! is escaped rather than dropped, so a Japanese or Chinese corpus is just as
//! searchable. See [`codes_into`] for the byte layout and why it can be
//! searched with a plain substring scan.

const BASE: u32 = 0xAC00;
const LAST: u32 = 0xD7A3;
const CHO: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];
const JUNG: [char; 21] = [
    'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ', 'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ', 'ㅞ',
    'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
];
const JONG: [char; 28] = [
    '\0', 'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ',
    'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];

/// Match codes: one byte per jamo, ASCII alphanumerics lowercased, everything
/// else dropped.
///
/// Jamo take the bytes `0x80..=0xC3`, which never occur in ASCII, so a query
/// cannot match across a Korean/Latin boundary by accident. A syllable costs
/// 2–3 bytes instead of the 9 that its jamo take as UTF-8, which is what
/// keeps a full-corpus scan under a second. Text outside Hangul and ASCII
/// (kana, kanji) is not matchable through this stream; the corpus is Korean.
pub fn codes(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    codes_into(text, &mut out);
    out
}

pub fn codes_into(text: &str, out: &mut Vec<u8>) {
    encode(text, out, false)
}

/// Match codes that keep word boundaries around Latin text.
///
/// Dropping every space lets a Korean query match regardless of spacing,
/// which is what Korean needs. Latin words are not so forgiving: with spaces
/// gone, the title `...Bella tomorrow 2` contains `llato`, and a search for
/// the artist `llato` matched it. A separator is emitted where a run of spaces
/// touches ASCII on either side, so Latin words stay apart while Hangul keeps
/// running together.
pub fn codes_bounded(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    encode(text, &mut out, true);
    out
}

pub fn codes_bounded_into(text: &str, out: &mut Vec<u8>) {
    encode(text, out, true)
}

/// Never produced by any character, so it cannot collide with a code.
const BOUNDARY: u8 = 0x01;
/// Introduces a character that is neither Hangul nor ASCII.
const ESCAPE: u8 = 0xC4;
/// Escaped characters spell their scalar in nibbles drawn from here, which
/// sits above every jamo code and outside ASCII.
const NIBBLE_BASE: u8 = 0xC5;

fn encode(text: &str, out: &mut Vec<u8>, boundaries: bool) {
    let start = out.len();
    let mut gap = false;
    for c in text.chars() {
        let code = c as u32;
        if (BASE..=LAST).contains(&code) {
            emit_gap(out, &mut gap, boundaries, false, start);
            let index = code - BASE;
            let cho = index / (21 * 28);
            let jung = (index % (21 * 28)) / 28;
            let jong = index % 28;
            out.push(CODE_BASE + cho as u8);
            out.push(CODE_BASE + 19 + jung as u8);
            if jong != 0 {
                out.push(CODE_BASE + 19 + 21 + (jong as u8 - 1));
            }
        } else if let Some(code) = compat_jamo_code(c) {
            emit_gap(out, &mut gap, boundaries, false, start);
            out.push(code);
        } else if c.is_ascii_alphanumeric() {
            emit_gap(out, &mut gap, boundaries, true, start);
            out.push(c.to_ascii_lowercase() as u8);
        } else if c.is_whitespace() {
            gap = true;
        } else if c.is_alphanumeric() {
            // Kana, kanji, hanzi, Cyrillic and the like.
            emit_gap(out, &mut gap, boundaries, false, start);
            escape_char(out, c);
        }
        // Punctuation carries nothing worth matching and does not separate.
    }
}

/// Spells a character as `ESCAPE` plus four nibbles.
///
/// Every byte in the stream then says what it is: below `0x80` is ASCII,
/// `0x80..=0xC3` is a jamo, `ESCAPE` opens an escape, and `NIBBLE_BASE..`
/// only ever appears inside one. Nothing an encoder produces *starts* with a
/// nibble byte, so a needle can never match part-way through a character and
/// a plain substring scan stays correct.
fn escape_char(out: &mut Vec<u8>, c: char) {
    let scalar = c as u32;
    // Beyond the basic plane there is nothing worth matching on.
    if scalar > 0xFFFF {
        return;
    }
    let folded = c.to_lowercase().next().map(|l| l as u32).unwrap_or(scalar);
    let scalar = if folded <= 0xFFFF { folded } else { scalar };
    out.push(ESCAPE);
    for shift in [12, 8, 4, 0] {
        out.push(NIBBLE_BASE + ((scalar >> shift) & 0xF) as u8);
    }
}

/// A pending gap becomes a boundary only when ASCII is on one side of it.
fn emit_gap(out: &mut Vec<u8>, gap: &mut bool, boundaries: bool, ascii_now: bool, start: usize) {
    if !std::mem::take(gap) || !boundaries || out.len() == start {
        return;
    }
    let previous_was_ascii = out.last().is_some_and(u8::is_ascii_alphanumeric);
    if ascii_now || previous_was_ascii {
        out.push(BOUNDARY);
    }
}

const CODE_BASE: u8 = 0x80;

/// A bare compatibility jamo (typed, or from decomposition elsewhere) maps to
/// the same code its syllable position would: consonants as initials when
/// they can be, otherwise finals; vowels as medials.
fn compat_jamo_code(c: char) -> Option<u8> {
    if let Some(i) = CHO.iter().position(|&j| j == c) {
        return Some(CODE_BASE + i as u8);
    }
    if let Some(i) = JUNG.iter().position(|&j| j == c) {
        return Some(CODE_BASE + 19 + i as u8);
    }
    if let Some(i) = JONG.iter().position(|&j| j == c)
        && i > 0
    {
        return Some(CODE_BASE + 19 + 21 + (i as u8 - 1));
    }
    None
}

/// Lowercase, drop whitespace and punctuation, and split every Hangul
/// syllable into its jamo. Everything else passes through unchanged.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    normalize_into(text, &mut out);
    out
}

/// Same as [`normalize`], appending into a reused buffer.
pub fn normalize_into(text: &str, out: &mut String) {
    for c in text.chars() {
        let code = c as u32;
        if (BASE..=LAST).contains(&code) {
            let index = code - BASE;
            let cho = index / (21 * 28);
            let jung = (index % (21 * 28)) / 28;
            let jong = index % 28;
            out.push(CHO[cho as usize]);
            out.push(JUNG[jung as usize]);
            if jong != 0 {
                out.push(JONG[jong as usize]);
            }
        } else if c.is_alphanumeric() || ('ㄱ'..='ㅣ').contains(&c) {
            out.extend(c.to_lowercase());
        }
        // Whitespace and punctuation carry nothing worth matching on.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decomposes_syllables() {
        assert_eq!(normalize("한"), "ㅎㅏㄴ");
        assert_eq!(normalize("가"), "ㄱㅏ");
        assert_eq!(normalize("닭"), "ㄷㅏㄺ");
    }

    #[test]
    fn bounded_codes_keep_latin_words_apart() {
        // `Bella tomorrow 2` used to read as `bellatomorrow2`, so searching
        // for the artist `llato` matched it.
        let title = codes_bounded("una Bella tomorrow 2");
        assert!(memchr(&title, &codes_bounded("llato")).is_none());
        assert!(memchr(&title, &codes_bounded("bella")).is_some());
        assert!(memchr(&title, &codes_bounded("tomorrow 2")).is_some());
    }

    #[test]
    fn bounded_codes_still_ignore_korean_spacing() {
        let title = codes_bounded("Sea Garden | 바다 정원");
        assert!(memchr(&title, &codes_bounded("바다정원")).is_some());
        assert!(memchr(&title, &codes_bounded("바다 정원")).is_some());
        assert!(memchr(&title, &codes_bounded("garden")).is_some());
    }

    /// Naive substring search, enough for these tests.
    fn memchr(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len().max(1)).position(|w| w == needle)
    }

    #[test]
    fn other_scripts_are_escaped_not_dropped() {
        let japanese = codes("やめて");
        assert_eq!(japanese.len(), 15, "three characters, five bytes each");
        assert!(japanese.chunks(5).all(|c| c[0] == ESCAPE));
        assert!(memchr(&codes("やめてください"), &japanese).is_some());
        assert!(memchr(&japanese, &codes("あきらめて")).is_none());
    }

    #[test]
    fn scripts_cannot_match_across_a_character_boundary() {
        // A needle never begins with a nibble byte, so it cannot align
        // inside an escaped character.
        for text in ["漢字", "ひらがな", "Привет", "한글", "mixed 漢 text"] {
            let encoded = codes(text);
            assert!(
                encoded.iter().all(|&b| b < 0x80 || (0x80..=0xC3).contains(&b) || b >= ESCAPE),
                "unexpected byte in {text}"
            );
        }
        // The two share nibble bytes but must not match each other.
        assert!(memchr(&codes("漢"), &codes("字")).is_none());
    }

    #[test]
    fn mixed_scripts_round_trip_through_a_search() {
        let page = codes("これは 안녕 test 漢字 です");
        for needle in ["안녕", "test", "漢字", "これは"] {
            assert!(memchr(&page, &codes(needle)).is_some(), "{needle}");
        }
    }

    #[test]
    fn strips_whitespace_and_punctuation_and_lowercases() {
        assert_eq!(normalize("Hello, 세계!"), "helloㅅㅔㄱㅖ");
        assert_eq!(normalize("낫겠어요."), normalize("낫겠어요"));
    }

    #[test]
    fn codes_are_one_byte_per_jamo_and_ascii_safe() {
        let c = codes("한 A1");
        assert_eq!(c.len(), 5);
        assert!(c[..3].iter().all(|&b| (0x80..=0xC3).contains(&b)));
        assert_eq!(&c[3..], b"a1");
        // A bare consonant is read as an initial; only composed syllables
        // carry final-consonant codes.
        assert_eq!(codes("ㅎㅏ"), codes("하"));
    }

    #[test]
    fn a_final_consonant_error_differs_by_one_jamo() {
        let right = normalize("빌리는");
        let wrong = normalize("빌리눈");
        assert_eq!(right.chars().count(), wrong.chars().count());
        let diff = right.chars().zip(wrong.chars()).filter(|(a, b)| a != b).count();
        assert_eq!(diff, 1);
    }
}
