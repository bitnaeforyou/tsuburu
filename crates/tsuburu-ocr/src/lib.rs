//! Text recognition behind a platform-neutral trait.
//!
//! No model files are shipped. Each platform calls the OCR it can already
//! reach: Vision on macOS, Windows.Media.Ocr on Windows, and tesseract
//! wherever the system packages it. The pipeline only ever sees [`Ocr`], so
//! a backend can be added without touching it.
//!
//! Measured on an M4 Pro against Korean manga pages: Vision's accurate mode
//! with language correction off, fed a 75% downscale, reaches about
//! 11 pages/s. More cores do not help because requests serialise on the
//! Neural Engine, and fast mode reads Hangul as Latin letters.

use std::fmt;

#[derive(Debug, thiserror::Error)]
pub enum OcrError {
    #[error("image could not be decoded: {0}")]
    Decode(String),
    #[error("recognition failed: {0}")]
    Recognize(String),
    /// The engine has no data for these languages, named as it names them.
    #[error("recognition data for {} {} not installed", .0.join(" and "), if .0.len() == 1 { "is" } else { "are" })]
    MissingLanguage(Vec<String>),
    #[error("text recognition is not available on this platform")]
    Unsupported,
}

/// One recognised line and where it sat on the page.
///
/// Coordinates are normalised to the page, with `y` growing downwards, so
/// lines can be sorted into reading order and grouped into bubbles later.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    pub confidence: f32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone)]
pub struct OcrOptions {
    /// Longest side after decoding. 1125 is 75% of a typical 1500px page:
    /// 1.5x faster than full size for a 6% loss in recognised characters.
    pub max_side: u32,
    /// BCP-47 tags, most likely first.
    pub languages: Vec<String>,
    /// Language correction doubles the time and only prettifies output;
    /// matching does not need it.
    pub language_correction: bool,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self { max_side: 1125, languages: vec!["ko-KR".into()], language_correction: false }
    }
}

impl OcrOptions {
    /// Recognition languages for one of hitomi's language names.
    ///
    /// Vision needs to be told which scripts to expect; asking for all of
    /// them at once costs accuracy. Chinese is requested in both scripts
    /// because hitomi does not say which a work uses.
    pub fn for_language(language: &str) -> Self {
        let languages: Vec<String> = match language.trim().to_lowercase().as_str() {
            "korean" => vec!["ko-KR"],
            "japanese" => vec!["ja-JP"],
            "chinese" => vec!["zh-Hans", "zh-Hant"],
            "spanish" => vec!["es-ES"],
            "french" => vec!["fr-FR"],
            "german" => vec!["de-DE"],
            "italian" => vec!["it-IT"],
            "portuguese" => vec!["pt-BR"],
            "russian" => vec!["ru-RU"],
            "thai" => vec!["th-TH"],
            "vietnamese" => vec!["vi-VT"],
            "indonesian" => vec!["id-ID"],
            "polish" => vec!["pl-PL"],
            "turkish" => vec!["tr-TR"],
            "czech" => vec!["cs-CZ"],
            "dutch" => vec!["nl-NL"],
            "ukrainian" => vec!["uk-UA"],
            // An unknown language is likelier Latin-script than anything else.
            _ => vec!["en-US"],
        }
        .into_iter()
        .map(str::to_string)
        .collect();
        Self { languages, ..Self::default() }
    }
}

pub trait Ocr: Send + Sync {
    /// Recognise text in an encoded image (AVIF, WebP, PNG, JPEG...).
    fn recognize(&self, encoded: &[u8]) -> Result<Vec<Line>, OcrError>;

    /// Like [`Ocr::recognize`], but only with a model for one of the
    /// requested languages.
    ///
    /// The sweep stores what this returns as the text of a work in those
    /// languages, so an engine that would read with another language's model
    /// when the requested one is missing returns
    /// [`OcrError::MissingLanguage`] here instead. Pages the reader opens go
    /// through [`Ocr::recognize`] and keep any such fallback.
    fn recognize_exact(&self, encoded: &[u8]) -> Result<Vec<Line>, OcrError> {
        self.recognize(encoded)
    }

    /// Why no page can be read in this engine's languages, found without
    /// reading one.
    ///
    /// Answered from what the engine has installed, so it is cheap enough to
    /// ask before every gallery and runs no network request. An engine whose
    /// [`Ocr::recognize`] can return [`OcrError::MissingLanguage`] answers
    /// here too: the sweep waits on this answer instead of downloading pages
    /// to find out. May block; call it off the async runtime.
    fn unreadable(&self) -> Option<OcrError> {
        None
    }

    fn name(&self) -> &'static str;
}

impl fmt::Debug for dyn Ocr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Ocr({})", self.name())
    }
}

#[cfg(target_os = "macos")]
mod vision;
#[cfg(target_os = "macos")]
pub use vision::VisionOcr;

#[cfg(windows)]
mod winrt;
// Built for tests everywhere, so the rule the Windows engine is chosen by is
// tested off Windows too.
#[cfg(any(windows, test))]
mod windows_languages;
#[cfg(windows)]
pub use winrt::WindowsOcr;

// Compiled on macOS too, where Vision is preferred, so that the parsing this
// backend does is type-checked and tested on every Unix. Not on a phone,
// where starting the programs it needs can hang the app (see `backend_for`).
#[cfg(all(unix, not(any(target_os = "android", target_os = "ios"))))]
mod tesseract;
#[cfg(all(unix, not(any(target_os = "android", target_os = "ios"))))]
pub use tesseract::TesseractOcr;

/// What a page's first bytes say it is.
///
/// Only enough to name the format in an error: a reader told "image could not
/// be decoded" has nothing to go on, and one told the file is AVIF and this
/// system has no AVIF decoder knows exactly what to install.
pub fn sniff(encoded: &[u8]) -> Option<&'static str> {
    if encoded.len() >= 12 && &encoded[4..8] == b"ftyp" {
        return match &encoded[8..12] {
            b"avif" | b"avis" => Some("AVIF"),
            b"heic" | b"heix" | b"hevc" | b"mif1" => Some("HEIF"),
            _ => None,
        };
    }
    if encoded.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("PNG");
    }
    if encoded.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("JPEG");
    }
    if encoded.len() >= 12 && encoded.starts_with(b"RIFF") && &encoded[8..12] == b"WEBP" {
        return Some("WebP");
    }
    None
}

/// A decode failure, said in terms of the file rather than the call that
/// failed.
pub fn describe(encoded: &[u8]) -> String {
    match sniff(encoded) {
        Some(format) => format!("this system has no {format} decoder"),
        None if encoded.len() < 64 => "the page arrived empty or truncated".into(),
        None => "the page is not an image this system can read".into(),
    }
}

/// The kind of system tsuburu was built for, as far as choosing an OCR goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "a build names only its own target; the tests name every one")
)]
enum Target {
    Macos,
    Windows,
    Android,
    Ios,
    /// Any other Unix: Linux, the BSDs, a container.
    OtherUnix,
    Other,
}

/// Which OCR a target reads pages with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    Vision,
    Windows,
    Tesseract,
    None,
}

#[cfg(target_os = "macos")]
const THIS_TARGET: Target = Target::Macos;
#[cfg(windows)]
const THIS_TARGET: Target = Target::Windows;
#[cfg(target_os = "android")]
const THIS_TARGET: Target = Target::Android;
#[cfg(target_os = "ios")]
const THIS_TARGET: Target = Target::Ios;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "android", target_os = "ios"))))]
const THIS_TARGET: Target = Target::OtherUnix;
#[cfg(not(any(unix, windows)))]
const THIS_TARGET: Target = Target::Other;

/// The OCR `target` uses.
///
/// A phone gets none. Its system offers no recognition this crate calls, and
/// the tesseract backend works by starting programs: a phone has no
/// tesseract to start, and on Android merely trying (std forks and then
/// execs) could leave the child blocked before its exec and the app waiting
/// on it for ever, on the opening page.
const fn backend_for(target: Target) -> Backend {
    match target {
        Target::Macos => Backend::Vision,
        Target::Windows => Backend::Windows,
        Target::OtherUnix => Backend::Tesseract,
        Target::Android | Target::Ios | Target::Other => Backend::None,
    }
}

// Breaks the phone build, rather than a phone's start, if the rule changes.
#[cfg(any(target_os = "android", target_os = "ios"))]
const _: () = assert!(matches!(backend_for(THIS_TARGET), Backend::None));

/// The OCR this platform provides, if any.
///
/// Starts no program on Android or iOS; elsewhere the tesseract backend asks
/// the system for its tools, which does.
pub fn platform_ocr(options: OcrOptions) -> Option<Box<dyn Ocr>> {
    match backend_for(THIS_TARGET) {
        #[cfg(target_os = "macos")]
        Backend::Vision => Some(Box::new(VisionOcr::new(options))),
        #[cfg(windows)]
        Backend::Windows => Some(Box::new(WindowsOcr::new(options))),
        #[cfg(all(unix, not(any(target_os = "macos", target_os = "android", target_os = "ios"))))]
        Backend::Tesseract => TesseractOcr::new(options).map(|ocr| Box::new(ocr) as Box<dyn Ocr>),
        _ => {
            drop(options);
            None
        }
    }
}

/// Why this platform has no recognition, when something can be done about it.
///
/// macOS and Windows always have one, so the answer is only ever about the
/// tools a Unix system has not been given yet - and only a Unix somebody can
/// install things on. A phone is a unix that cannot be given them: there is
/// no command to run and nowhere to put a program, so it is told nothing
/// rather than told to go and install one.
pub fn platform_note() -> Option<String> {
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "android", target_os = "ios"))))]
    {
        let missing = tesseract::missing();
        if missing.is_empty() {
            None
        } else {
            Some(format!("install {} to index dialogue on this platform", missing.join(" and ")))
        }
    }
    #[cfg(not(all(
        unix,
        not(any(target_os = "macos", target_os = "android", target_os = "ios"))
    )))]
    {
        None
    }
}

/// Returns canned lines. Lets the pipeline be tested without an OS OCR.
#[derive(Debug, Clone, Default)]
pub struct MockOcr {
    pub lines: Vec<Line>,
    pub fail: bool,
}

impl MockOcr {
    pub fn saying(texts: &[&str]) -> Self {
        let lines = texts
            .iter()
            .enumerate()
            .map(|(i, t)| Line {
                text: (*t).to_string(),
                confidence: 1.0,
                x: 0.1,
                y: 0.1 * i as f32,
                width: 0.3,
                height: 0.05,
            })
            .collect();
        Self { lines, fail: false }
    }
}

impl Ocr for MockOcr {
    fn recognize(&self, _encoded: &[u8]) -> Result<Vec<Line>, OcrError> {
        if self.fail {
            return Err(OcrError::Recognize("mock failure".into()));
        }
        Ok(self.lines.clone())
    }

    fn name(&self) -> &'static str {
        "mock"
    }
}

/// Puts lines into an order that keeps each speech bubble together.
///
/// Sorting by row alone interleaves bubbles that happen to sit at the same
/// height, which splits phrases and defeats exact matching. Instead, lines
/// are clustered into bubbles by proximity and overlap, read top to bottom
/// inside a bubble, and bubbles are read top to bottom then right to left.
pub fn reading_order(lines: &mut Vec<Line>) {
    if lines.len() < 2 {
        return;
    }
    let mut by_y: Vec<Line> = std::mem::take(lines);
    by_y.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal));

    let mut bubbles: Vec<Vec<Line>> = Vec::new();
    for line in by_y {
        let joined = bubbles.iter_mut().find(|bubble| belongs(bubble, &line));
        match joined {
            Some(bubble) => bubble.push(line),
            None => bubbles.push(vec![line]),
        }
    }

    // Bubbles: those whose tops are close count as one row, read right to left.
    bubbles.sort_by(|a, b| {
        let (ta, tb) = (a[0].y, b[0].y);
        let row_a = (ta / 0.12).floor();
        let row_b = (tb / 0.12).floor();
        row_a.partial_cmp(&row_b).unwrap_or(std::cmp::Ordering::Equal).then_with(|| {
            centre_x(b).partial_cmp(&centre_x(a)).unwrap_or(std::cmp::Ordering::Equal)
        })
    });

    for mut bubble in bubbles {
        bubble.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal));
        lines.extend(bubble);
    }
}

/// A line joins a bubble when it sits just below the bubble's last line and
/// overlaps it horizontally.
fn belongs(bubble: &[Line], line: &Line) -> bool {
    let last = bubble.last().expect("bubbles are never empty");
    let gap = line.y - (last.y + last.height);
    let tolerance = last.height.max(line.height) * 1.2;
    if gap > tolerance {
        return false;
    }
    let left = line.x.max(last.x);
    let right = (line.x + line.width).min(last.x + last.width);
    let overlap = (right - left).max(0.0);
    overlap >= 0.3 * line.width.min(last.width)
}

fn centre_x(bubble: &[Line]) -> f32 {
    let sum: f32 = bubble.iter().map(|l| l.x + l.width / 2.0).sum();
    sum / bubble.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_returns_its_lines() {
        let ocr = MockOcr::saying(&["안녕", "하세요"]);
        let lines = ocr.recognize(b"anything").unwrap();
        assert_eq!(lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["안녕", "하세요"]);
    }

    #[test]
    fn mock_can_fail() {
        let ocr = MockOcr { lines: vec![], fail: true };
        assert!(matches!(ocr.recognize(b"x"), Err(OcrError::Recognize(_))));
    }

    fn mk(t: &str, x: f32, y: f32) -> Line {
        Line { text: t.into(), confidence: 1.0, x, y, width: 0.2, height: 0.04 }
    }

    #[test]
    fn lines_in_one_bubble_stay_together_and_in_order() {
        // Two bubbles side by side at the same height. Row sorting would
        // interleave them; bubble clustering must not.
        let mut lines = vec![
            mk("빌리는 게", 0.6, 0.15),
            mk("낫겠어요", 0.6, 0.20),
            mk("다리가", 0.1, 0.12),
            mk("자전거라도", 0.6, 0.10),
            mk("아파", 0.1, 0.17),
        ];
        reading_order(&mut lines);
        let got: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        // Right bubble first (right to left), each bubble top to bottom.
        assert_eq!(got, ["자전거라도", "빌리는 게", "낫겠어요", "다리가", "아파"]);
    }

    #[test]
    fn a_bubble_further_down_comes_later() {
        let mut lines = vec![mk("lower", 0.7, 0.60), mk("upper", 0.2, 0.10)];
        reading_order(&mut lines);
        assert_eq!(lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["upper", "lower"]);
    }

    #[test]
    fn a_big_vertical_gap_starts_a_new_bubble() {
        let mut lines = vec![mk("b", 0.2, 0.40), mk("a", 0.2, 0.10)];
        reading_order(&mut lines);
        assert_eq!(lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }

    /// The reader is told what is missing, not the engine's own load error.
    #[test]
    fn missing_recognition_data_is_named_plainly() {
        let one = OcrError::MissingLanguage(vec!["spa".into()]);
        assert_eq!(one.to_string(), "recognition data for spa is not installed");
        let two = OcrError::MissingLanguage(vec!["chi_sim".into(), "chi_tra".into()]);
        assert_eq!(two.to_string(), "recognition data for chi_sim and chi_tra are not installed");
    }

    /// An engine that cannot be missing data never holds the sweep back.
    #[test]
    fn an_engine_without_installed_data_to_check_reports_nothing_missing() {
        assert!(MockOcr::saying(&["hi"]).unreadable().is_none());
    }

    #[test]
    fn languages_map_to_recognition_tags() {
        assert_eq!(OcrOptions::for_language("japanese").languages, ["ja-JP"]);
        assert_eq!(OcrOptions::for_language("Chinese").languages, ["zh-Hans", "zh-Hant"]);
        assert_eq!(OcrOptions::for_language("korean").languages, ["ko-KR"]);
        // Nothing is refused; an unknown name falls back rather than failing.
        assert_eq!(OcrOptions::for_language("klingon").languages, ["en-US"]);
    }

    #[test]
    fn a_phone_gets_no_recognition_and_so_starts_no_program() {
        assert_eq!(backend_for(Target::Android), Backend::None);
        assert_eq!(backend_for(Target::Ios), Backend::None);
    }

    #[test]
    fn computers_keep_the_recognition_they_had() {
        assert_eq!(backend_for(Target::Macos), Backend::Vision);
        assert_eq!(backend_for(Target::Windows), Backend::Windows);
        assert_eq!(backend_for(Target::OtherUnix), Backend::Tesseract);
        assert_eq!(backend_for(Target::Other), Backend::None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn platform_ocr_exists_on_macos() {
        assert!(platform_ocr(OcrOptions::default()).is_some());
    }
}

#[cfg(test)]
mod sniff_tests {
    use super::{describe, sniff};

    fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
        let mut bytes = vec![0, 0, 0, 0x20];
        bytes.extend_from_slice(b"ftyp");
        bytes.extend_from_slice(brand);
        bytes.resize(64, 0);
        bytes
    }

    #[test]
    fn names_the_formats_hitomi_serves() {
        assert_eq!(sniff(&ftyp(b"avif")), Some("AVIF"));
        let mut webp = b"RIFF\x00\x00\x00\x00WEBP".to_vec();
        webp.resize(64, 0);
        assert_eq!(sniff(&webp), Some("WebP"));
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n........"), Some("PNG"));
    }

    /// The point of sniffing: a reader who is told the format knows what is
    /// missing, where "could not be decoded" leaves them nothing to do.
    #[test]
    fn a_page_it_cannot_read_says_which_decoder_is_missing() {
        assert_eq!(describe(&ftyp(b"avif")), "this system has no AVIF decoder");
    }

    #[test]
    fn an_empty_page_is_not_blamed_on_a_codec() {
        assert_eq!(describe(b""), "the page arrived empty or truncated");
        assert_eq!(sniff(b""), None);
    }
}
