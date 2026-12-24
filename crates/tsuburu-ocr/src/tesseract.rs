//! Unix backend: a system converter decodes the page and tesseract reads it.
//!
//! Neither is bundled. Linux has no OCR of its own, and hitomi serves AVIF,
//! which leptonica - and so tesseract - cannot read, so a decoder has to sit
//! in front of it. Calling tools the distribution already packages is the
//! same arrangement `import-meta` uses for `sqlite3`, and it keeps the
//! binary free of a C toolchain.

use crate::{Line, Ocr, OcrError, OcrOptions};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How a converter hands the page back: on its stdout, or at a second path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Stdout,
    Files,
}

#[derive(Debug, Clone, Copy)]
struct Converter {
    program: &'static str,
    style: Style,
}

/// Tried in order.
const CONVERTERS: [Converter; 4] = [
    Converter { program: "ffmpeg", style: Style::Stdout },
    Converter { program: "magick", style: Style::Stdout },
    Converter { program: "convert", style: Style::Stdout },
    Converter { program: "avifdec", style: Style::Files },
];

fn on_path(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

/// Names of the tools this platform is missing, in the order to install them.
pub fn missing() -> Vec<&'static str> {
    let mut out = Vec::new();
    if !on_path("tesseract") {
        out.push("tesseract");
    }
    if !CONVERTERS.iter().any(|c| on_path(c.program)) {
        out.push("ffmpeg");
    }
    out
}

/// How long a listing that lacks a requested model is trusted.
///
/// Long enough that a work tesseract cannot read does not start it once a
/// page; short enough that data installed while tsuburu runs is picked up
/// without a restart.
const RELIST_AFTER: Duration = Duration::from_secs(60);

/// What `tesseract --list-langs` said, and when.
#[derive(Debug)]
struct Listing {
    /// `None` when tesseract would not say, in which case nothing is
    /// refused up front and its own error stands.
    languages: Option<Vec<String>>,
    taken: Instant,
}

impl Listing {
    fn take(now: Instant) -> Self {
        Self { languages: list_installed(), taken: now }
    }

    /// The models to name when none of `languages` is installed, asking
    /// tesseract again first if the listing that says so is stale.
    fn refused(
        &mut self,
        languages: &str,
        now: Instant,
        relist: impl FnOnce() -> Option<Vec<String>>,
    ) -> Option<Vec<String>> {
        refused(languages, self.languages.as_deref()?)?;
        if now.duration_since(self.taken) >= RELIST_AFTER {
            *self = Self { languages: relist(), taken: now };
        }
        refused(languages, self.languages.as_deref()?)
    }
}

/// The models to name when this system can read none of `languages`.
fn refused_here(languages: &str) -> Option<Vec<String>> {
    static LISTING: Mutex<Option<Listing>> = Mutex::new(None);
    let now = Instant::now();
    let mut held = LISTING.lock().expect("tesseract listing lock poisoned");
    held.get_or_insert_with(|| Listing::take(now)).refused(languages, now, list_installed)
}

fn list_installed() -> Option<Vec<String>> {
    let output = Command::new("tesseract")
        .arg("--list-langs")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    // Tesseract 3 printed the listing on stderr; 4 and later use stdout.
    parse_listing(&String::from_utf8_lossy(&output.stdout))
        .or_else(|| parse_listing(&String::from_utf8_lossy(&output.stderr)))
}

/// The model names under `--list-langs`'s header line.
fn parse_listing(listing: &str) -> Option<Vec<String>> {
    let mut lines = listing.lines();
    lines.find(|line| line.starts_with("List of available languages"))?;
    Some(lines.map(str::trim).filter(|line| !line.is_empty()).map(String::from).collect())
}

/// Every model in a `-l` argument, when none of them is installed.
///
/// Tesseract skips a model it cannot load and fails only when none loads,
/// so a list with any installed model is left to it, as before.
fn refused(languages: &str, installed: &[String]) -> Option<Vec<String>> {
    let wanted: Vec<&str> = languages.split('+').collect();
    if wanted.iter().any(|name| installed.iter().any(|have| have == name)) {
        return None;
    }
    Some(wanted.into_iter().map(String::from).collect())
}

/// A directory that removes itself. The converters need real files.
///
/// Made with a random name and mode 0700, so on a shared temp directory no
/// other account can read the page, guess where it will go or put a link
/// there to be written through.
struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    fn new() -> std::io::Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        // Named outright: left alone, the directory gets the umask's 0755.
        let private = std::fs::Permissions::from_mode(0o700);
        Ok(Self {
            dir: tempfile::Builder::new().prefix("tsuburu-ocr-").permissions(private).tempdir()?,
        })
    }

    /// A path inside, for a converter to write to.
    fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    /// Writes a new file, refusing one that is already there.
    fn write(&self, name: &str, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
        let path = self.path(name);
        std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?.write_all(bytes)?;
        Ok(path)
    }
}

/// The page formats a converter is handed, named explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageFormat {
    Avif,
    Webp,
    Png,
    Jpeg,
}

impl PageFormat {
    fn ffmpeg_demuxer(self) -> &'static str {
        match self {
            // AVIF is an ISOBMFF file, which ffmpeg reads with its MOV demuxer.
            PageFormat::Avif => "mov",
            PageFormat::Webp => "webp_pipe",
            PageFormat::Png => "png_pipe",
            PageFormat::Jpeg => "jpeg_pipe",
        }
    }

    fn magick_coder(self) -> &'static str {
        match self {
            PageFormat::Avif => "avif",
            PageFormat::Webp => "webp",
            PageFormat::Png => "png",
            PageFormat::Jpeg => "jpeg",
        }
    }
}

/// What a page is, by its magic bytes.
///
/// Left to themselves, ffmpeg and ImageMagick choose a reader by content, and
/// some of their readers (playlists, vector and text formats) open further
/// files or addresses. Only plain raster pages are passed on, with their
/// format named.
fn page_format(encoded: &[u8]) -> Option<PageFormat> {
    match crate::sniff(encoded)? {
        "AVIF" => Some(PageFormat::Avif),
        "WebP" => Some(PageFormat::Webp),
        "PNG" => Some(PageFormat::Png),
        "JPEG" => Some(PageFormat::Jpeg),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct TesseractOcr {
    options: OcrOptions,
    converter: Converter,
}

impl TesseractOcr {
    /// `None` when tesseract or every converter is absent.
    pub fn new(options: OcrOptions) -> Option<Self> {
        if !missing().is_empty() {
            return None;
        }
        let converter = CONVERTERS.iter().copied().find(|c| on_path(c.program))?;
        tracing::debug!(decoder = converter.program, "text recognition through tesseract");
        Some(Self { options, converter })
    }

    /// AVIF is an ISOBMFF container and its decoders seek inside it, so the
    /// page has to arrive as a file; a pipe truncates it.
    fn to_png(&self, encoded: &[u8]) -> Result<Vec<u8>, OcrError> {
        let program = self.converter.program;
        let format = page_format(encoded)
            .filter(|f| self.converter.style != Style::Files || *f == PageFormat::Avif)
            .ok_or_else(|| decode(program, &crate::describe(encoded)))?;
        let scratch = Scratch::new().map_err(|e| decode(program, &e.to_string()))?;
        let input = scratch.write("page", encoded).map_err(|e| decode(program, &e.to_string()))?;
        let source = input.to_string_lossy().to_string();
        let max = self.options.max_side;

        match self.converter.style {
            Style::Stdout if program == "ffmpeg" => capture(
                program,
                &[
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-f",
                    format.ffmpeg_demuxer(),
                    "-i",
                    &source,
                    "-vf",
                    // The quotes are ffmpeg's own: they keep the comma out of
                    // the filtergraph parser. -2 keeps the aspect ratio.
                    &format!("scale=w='min({max},iw)':h=-2"),
                    "-frames:v",
                    "1",
                    "-f",
                    "image2",
                    "-c:v",
                    "png",
                    "pipe:1",
                ],
            ),
            Style::Stdout => {
                let source = format!("{}:{source}", format.magick_coder());
                capture(program, &[&source, "-resize", &format!("{max}x{max}>"), "png:-"])
            }
            Style::Files => {
                let output = scratch.path("page.png");
                let target = output.to_string_lossy().to_string();
                capture(program, &[&source, &target])?;
                std::fs::read(&output).map_err(|e| decode(program, &e.to_string()))
            }
        }
    }
}

impl Ocr for TesseractOcr {
    fn recognize(&self, encoded: &[u8]) -> Result<Vec<Line>, OcrError> {
        // Checked before the page is converted: without the data no page in
        // this language can be read, and tesseract's own "Failed loading
        // language" does not tell a reader what to do about it.
        if let Some(err) = self.unreadable() {
            return Err(err);
        }
        let languages = tesseract_languages(&self.options.languages);
        let png = self.to_png(encoded)?;
        let (width, height) =
            png_size(&png).ok_or_else(|| OcrError::Decode("the converter wrote no PNG".into()))?;
        // Sparse text (11) beats a uniform block on speech bubbles, and the
        // page is not enlarged: measured against Vision's reading of a Korean
        // page, 1125px with psm 11 found 7 of 8 words, psm 6 found four, and
        // both fell off above 2000px.
        let tsv =
            run("tesseract", &["stdin", "stdout", "-l", &languages, "--psm", "11", "tsv"], &png)?;
        let tsv = String::from_utf8_lossy(&tsv);
        Ok(parse_tsv(&tsv, width as f32, height as f32))
    }

    fn unreadable(&self) -> Option<OcrError> {
        refused_here(&tesseract_languages(&self.options.languages)).map(OcrError::MissingLanguage)
    }

    fn name(&self) -> &'static str {
        "tesseract"
    }
}

fn decode(program: &str, detail: &str) -> OcrError {
    tracing::debug!(program, detail, "page could not be decoded");
    OcrError::Decode(format!("{program}: {detail}"))
}

fn run(program: &str, args: &[&str], input: &[u8]) -> Result<Vec<u8>, OcrError> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| OcrError::Recognize(format!("{program} could not be run: {e}")))?;

    // The child writes while we write, so feeding it from this thread would
    // deadlock on a page of any size.
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| OcrError::Recognize(format!("{program} closed its input")))?;
    let bytes = input.to_vec();
    let feeder = std::thread::spawn(move || stdin.write_all(&bytes));

    let output = child
        .wait_with_output()
        .map_err(|e| OcrError::Recognize(format!("{program} failed: {e}")))?;
    let _ = feeder.join();

    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.lines().last().unwrap_or("no output").to_string();
        return Err(if program == "tesseract" {
            OcrError::Recognize(format!("tesseract failed: {detail}"))
        } else {
            decode(program, &detail)
        });
    }
    Ok(output.stdout)
}

/// Runs a converter over paths and returns whatever it put on stdout.
fn capture(program: &str, args: &[&str]) -> Result<Vec<u8>, OcrError> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| OcrError::Recognize(format!("{program} could not be run: {e}")))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(decode(program, detail.lines().last().unwrap_or("no output")));
    }
    Ok(output.stdout)
}

/// Width and height out of a PNG's IHDR, which is always the first chunk.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    let read =
        |at: usize| -> u32 { u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]) };
    Some((read(16), read(20)))
}

/// Tesseract names its models after ISO 639-2, not BCP-47.
fn tesseract_languages(tags: &[String]) -> String {
    let mut out: Vec<&str> = Vec::new();
    for tag in tags {
        let name = match tag.to_lowercase().as_str() {
            "ko-kr" | "ko" => "kor",
            "ja-jp" | "ja" => "jpn",
            "zh-hans" | "zh-cn" => "chi_sim",
            "zh-hant" | "zh-tw" => "chi_tra",
            "es-es" | "es" => "spa",
            "fr-fr" | "fr" => "fra",
            "de-de" | "de" => "deu",
            "it-it" | "it" => "ita",
            "pt-br" | "pt" => "por",
            "ru-ru" | "ru" => "rus",
            "th-th" | "th" => "tha",
            "vi-vt" | "vi-vn" | "vi" => "vie",
            "id-id" | "id" => "ind",
            "pl-pl" | "pl" => "pol",
            "tr-tr" | "tr" => "tur",
            "cs-cz" | "cs" => "ces",
            "nl-nl" | "nl" => "nld",
            "uk-ua" | "uk" => "ukr",
            _ => "eng",
        };
        if !out.contains(&name) {
            out.push(name);
        }
    }
    if out.is_empty() {
        out.push("eng");
    }
    out.join("+")
}

/// Words out of tesseract's TSV, gathered back into the lines they came from.
///
/// Every row carries the block, paragraph and line it belongs to, so the
/// grouping is given rather than guessed; the box is the union of the words'.
fn parse_tsv(tsv: &str, width: f32, height: f32) -> Vec<Line> {
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    struct Pending {
        words: Vec<String>,
        confidence: f32,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
    }

    let mut order: Vec<(u32, u32, u32)> = Vec::new();
    let mut lines: std::collections::HashMap<(u32, u32, u32), Pending> = Default::default();

    for row in tsv.lines().skip(1) {
        let field: Vec<&str> = row.split('\t').collect();
        if field.len() < 12 || field[0] != "5" {
            continue;
        }
        let text = field[11].trim();
        if text.is_empty() {
            continue;
        }
        let number = |at: usize| field[at].parse::<f32>().ok();
        let (Some(block), Some(paragraph), Some(line)) = (
            field[2].parse::<u32>().ok(),
            field[3].parse::<u32>().ok(),
            field[4].parse::<u32>().ok(),
        ) else {
            continue;
        };
        let (Some(left), Some(top), Some(w), Some(h), Some(confidence)) =
            (number(6), number(7), number(8), number(9), number(10))
        else {
            continue;
        };
        if confidence < 0.0 {
            continue;
        }

        let key = (block, paragraph, line);
        match lines.get_mut(&key) {
            Some(pending) => {
                pending.words.push(text.to_string());
                pending.confidence += confidence;
                pending.left = pending.left.min(left);
                pending.top = pending.top.min(top);
                pending.right = pending.right.max(left + w);
                pending.bottom = pending.bottom.max(top + h);
            }
            None => {
                order.push(key);
                lines.insert(
                    key,
                    Pending {
                        words: vec![text.to_string()],
                        confidence,
                        left,
                        top,
                        right: left + w,
                        bottom: top + h,
                    },
                );
            }
        }
    }

    order
        .into_iter()
        .filter_map(|key| lines.remove(&key))
        .map(|pending| Line {
            confidence: pending.confidence / pending.words.len() as f32 / 100.0,
            text: pending.words.join(" "),
            x: pending.left / width,
            y: pending.top / height,
            width: (pending.right - pending.left) / width,
            height: (pending.bottom - pending.top) / height,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_tags_become_model_names() {
        assert_eq!(tesseract_languages(&["ko-KR".into()]), "kor");
        assert_eq!(tesseract_languages(&["zh-Hans".into(), "zh-Hant".into()]), "chi_sim+chi_tra");
        // Nothing is refused; an unknown tag reads as Latin.
        assert_eq!(tesseract_languages(&["kli-KL".into()]), "eng");
        assert_eq!(tesseract_languages(&[]), "eng");
    }

    #[test]
    fn installed_languages_are_read_from_the_listing() {
        let listing = "List of available languages in \"/usr/share/tesseract-ocr/5/tessdata/\" (4):\n\
                       eng\nkor\nosd\nchi_sim\n";
        assert_eq!(parse_listing(listing).unwrap(), ["eng", "kor", "osd", "chi_sim"]);
        // Anything else is not a listing, and so says nothing about what is there.
        assert_eq!(parse_listing("Error opening data file"), None);
        assert_eq!(parse_listing(""), None);
    }

    /// Tesseract loads what it can of a `+` list and gives up only when
    /// nothing loads, so a page is refused only then.
    #[test]
    fn a_page_is_refused_only_when_no_requested_model_is_installed() {
        let installed: Vec<String> = ["eng", "kor", "chi_sim"].map(String::from).to_vec();
        assert_eq!(refused("kor", &installed), None, "none missing");
        assert_eq!(refused("chi_sim+chi_tra", &installed), None, "partly missing reads as before");
        assert_eq!(refused("spa", &installed), Some(vec!["spa".to_string()]));
        assert_eq!(
            refused("spa+fra", &installed),
            Some(vec!["spa".to_string(), "fra".to_string()]),
            "all missing names every one"
        );
    }

    fn listing(languages: &[&str], taken: Instant) -> Listing {
        Listing { languages: Some(languages.iter().map(|l| l.to_string()).collect()), taken }
    }

    /// Data installed while tsuburu runs is seen within a minute, without
    /// asking tesseract again on every page of a work it cannot read.
    #[test]
    fn a_miss_asks_tesseract_again_at_most_once_a_minute() {
        let start = Instant::now();
        let mut held = listing(&["eng"], start);
        let installed_now = || Some(vec!["eng".to_string(), "spa".to_string()]);

        let soon = start + Duration::from_secs(5);
        let relisted = std::cell::Cell::new(false);
        let answer = held.refused("spa", soon, || {
            relisted.set(true);
            installed_now()
        });
        assert_eq!(answer, Some(vec!["spa".to_string()]));
        assert!(!relisted.get(), "asked again within a minute");

        let later = start + RELIST_AFTER + Duration::from_secs(1);
        assert_eq!(held.refused("spa", later, installed_now), None, "the new data is seen");
        assert_eq!(held.taken, later);
    }

    #[test]
    fn a_hit_never_asks_tesseract_again() {
        let start = Instant::now();
        let mut held = listing(&["kor"], start);
        let later = start + RELIST_AFTER * 10;
        assert_eq!(held.refused("kor", later, || panic!("relisted on a hit")), None);
    }

    #[test]
    fn an_unreadable_listing_refuses_nothing() {
        let start = Instant::now();
        let mut held = Listing { languages: None, taken: start };
        assert_eq!(held.refused("spa", start, || None), None);
    }

    #[test]
    fn duplicate_tags_are_asked_for_once() {
        assert_eq!(tesseract_languages(&["ja-JP".into(), "ja".into()]), "jpn");
    }

    #[test]
    fn missing_only_ever_names_the_two_tools() {
        // Whichever machine runs this, the answer is a subset of these.
        for name in missing() {
            assert!(["tesseract", "ffmpeg"].contains(&name), "unexpected: {name}");
        }
    }

    #[test]
    fn png_dimensions_come_from_the_header() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1125u32.to_be_bytes());
        png.extend_from_slice(&1600u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((1125, 1600)));
        assert_eq!(png_size(b"not a png"), None);
    }

    #[test]
    fn words_are_gathered_into_the_lines_they_came_from() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
             5\t1\t1\t1\t1\t1\t10\t20\t30\t10\t90\t나\n\
             5\t1\t1\t1\t1\t2\t50\t20\t40\t12\t80\t역시\n\
             4\t1\t1\t1\t1\t0\t0\t0\t0\t0\t-1\t\n\
             5\t1\t2\t1\t1\t1\t10\t60\t20\t10\t70\t여보\n";
        let lines = parse_tsv(tsv, 100.0, 100.0);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "나 역시");
        assert!((lines[0].confidence - 0.85).abs() < 1e-5);
        // The box spans both words: left 10 to right 90, top 20 to bottom 32.
        assert!((lines[0].x - 0.10).abs() < 1e-5);
        assert!((lines[0].width - 0.80).abs() < 1e-5);
        assert!((lines[0].height - 0.12).abs() < 1e-5);
        assert_eq!(lines[1].text, "여보");
    }

    /// Needs the tools and a real page:
    /// `TSUBURU_OCR_SAMPLE=/path/to/page.avif cargo test -- --ignored`.
    #[test]
    #[ignore = "requires tesseract, a converter and a sample image"]
    fn reads_korean_text_from_a_real_page() {
        let path = std::env::var("TSUBURU_OCR_SAMPLE").expect("TSUBURU_OCR_SAMPLE");
        let bytes = std::fs::read(path).unwrap();
        let ocr = TesseractOcr::new(OcrOptions::default()).expect("tesseract and a converter");
        let lines = ocr.recognize(&bytes).unwrap();
        assert!(!lines.is_empty());
        assert!(lines.iter().any(|l| l.text.chars().any(|c| ('가'..='힣').contains(&c))));
    }

    /// Needs tesseract without Spanish data, as in the container image:
    /// `TSUBURU_OCR_BLANK=/path/to/blank.png cargo test -- --ignored`.
    #[test]
    #[ignore = "requires tesseract without Spanish data and a blank image"]
    fn a_language_without_recognition_data_is_named() {
        if list_installed().is_some_and(|installed| installed.iter().any(|l| l == "spa")) {
            println!("skipped: this machine has Spanish recognition data");
            return;
        }
        let path = std::env::var("TSUBURU_OCR_BLANK").expect("TSUBURU_OCR_BLANK");
        let bytes = std::fs::read(path).unwrap();
        let ocr = TesseractOcr::new(OcrOptions::for_language("spanish"))
            .expect("tesseract and a converter");
        let err = ocr.recognize(&bytes).unwrap_err();
        println!("{err}");
        assert!(matches!(&err, OcrError::MissingLanguage(names) if names == &["spa"]), "{err:?}");
        let probed = ocr.unreadable();
        assert!(
            matches!(&probed, Some(OcrError::MissingLanguage(names)) if names == &["spa"]),
            "the probe agrees without a page: {probed:?}"
        );
    }

    #[test]
    #[ignore = "requires tesseract and a converter"]
    fn garbage_is_a_decode_error() {
        let ocr = TesseractOcr::new(OcrOptions::default()).expect("tesseract and a converter");
        assert!(matches!(ocr.recognize(b"not an image").unwrap_err(), OcrError::Decode(_)));
    }

    fn with_converter(program: &'static str, style: Style) -> TesseractOcr {
        TesseractOcr { options: OcrOptions::default(), converter: Converter { program, style } }
    }

    /// Converters pick a reader by what the bytes look like, and some of
    /// those readers open further files or addresses. Anything that is not a
    /// page image is refused before a converter is run at all.
    #[test]
    fn bytes_that_are_not_a_page_image_never_reach_a_converter() {
        let ocr = with_converter("tsuburu-no-such-converter", Style::Stdout);
        for bytes in [&b"#EXTM3U\n"[..], b"<svg></svg>", b""] {
            match ocr.to_png(bytes) {
                Err(OcrError::Decode(said)) => {
                    assert!(!said.contains("could not be run"), "a converter was started: {said}")
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn each_converter_is_told_the_format_instead_of_guessing() {
        assert_eq!(page_format(b"\x00\x00\x00\x1cftypavif\x00\x00"), Some(PageFormat::Avif));
        assert_eq!(page_format(b"RIFF\x00\x00\x00\x00WEBPVP8 "), Some(PageFormat::Webp));
        assert_eq!(page_format(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0d"), Some(PageFormat::Png));
        assert_eq!(page_format(&[0xff, 0xd8, 0xff, 0xe0, 0, 0]), Some(PageFormat::Jpeg));
        assert_eq!(page_format(b"\x00\x00\x00\x18ftypheic\x00\x00"), None);

        assert_eq!(PageFormat::Avif.ffmpeg_demuxer(), "mov");
        assert_eq!(PageFormat::Webp.ffmpeg_demuxer(), "webp_pipe");
        assert_eq!(PageFormat::Avif.magick_coder(), "avif");
        assert_eq!(PageFormat::Jpeg.magick_coder(), "jpeg");
    }

    /// The page goes into a directory of its own, named at random and closed
    /// to other accounts, rather than at a guessable name in the shared temp
    /// directory.
    #[test]
    fn a_page_is_written_where_no_other_account_can_reach_it() {
        use std::os::unix::fs::PermissionsExt;

        let first = Scratch::new().unwrap();
        let second = Scratch::new().unwrap();
        assert_ne!(first.dir.path(), second.dir.path());
        let mode = std::fs::metadata(first.dir.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        let page = first.write("page", b"bytes").unwrap();
        assert_eq!(std::fs::read(&page).unwrap(), b"bytes");
        assert!(first.write("page", b"again").is_err(), "an existing file is not written through");

        let kept = first.dir.path().to_path_buf();
        drop(first);
        assert!(!kept.exists());
    }

    #[test]
    fn a_page_with_no_words_reads_as_nothing() {
        assert!(parse_tsv("level\tpage\n", 100.0, 100.0).is_empty());
        assert!(parse_tsv("", 0.0, 0.0).is_empty());
    }
}
