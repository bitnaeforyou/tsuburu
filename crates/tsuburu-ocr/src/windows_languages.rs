//! Which Windows recognizer may read a page, decided from what Windows
//! answers, so the rule is tested on every system.

use crate::OcrError;

/// How far the engine may stray from the requested languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    /// Only a recognizer for a requested language. The sweep stores what it
    /// reads as text in that language, so text read with another language's
    /// recognizer would be stored as if it were.
    Requested,
    /// Otherwise one for the reader's profile languages. Recognition is worse
    /// in the wrong language, but for a page the reader is looking at,
    /// silence would be worse still.
    OrProfile,
}

/// Tags Vision uses that are not BCP-47, and the tag Windows knows the same
/// language by. Vision names Vietnamese `vi-VT`; `VT` is no region.
const VISION_TO_WINDOWS: &[(&str, &str)] = &[("vi-VT", "vi-VN")];

/// `requested` as Windows names the languages.
pub(crate) fn windows_tags(requested: &[String]) -> Vec<String> {
    requested.iter().map(|tag| windows_tag(tag).to_string()).collect()
}

fn windows_tag(tag: &str) -> &str {
    VISION_TO_WINDOWS.iter().find(|(vision, _)| *vision == tag).map_or(tag, |&(_, windows)| windows)
}

/// `tag` without its region subtag, if it has one: `pt-BR` becomes `pt`, and
/// `zh-Hans`, whose last subtag is a script, has none to drop.
fn without_region(tag: &str) -> Option<&str> {
    let (base, last) = tag.rsplit_once('-')?;
    let is_region = (last.len() == 2 && last.bytes().all(|b| b.is_ascii_alphabetic()))
        || (last.len() == 3 && last.bytes().all(|b| b.is_ascii_digit()));
    is_region.then_some(base)
}

/// The tags to ask Windows for, best first: every requested tag as it is,
/// then each without its region.
///
/// Windows may hold only another region's data for a language (`pt-PT` where
/// `pt-BR` is asked), and the bare language can still reach it. That is a
/// recognizer for the requested language either way, never the profile's.
fn candidates(requested: &[String]) -> Vec<String> {
    let exact = windows_tags(requested);
    let bare: Vec<String> =
        exact.iter().filter_map(|tag| without_region(tag)).map(str::to_string).collect();
    let mut out: Vec<String> = Vec::with_capacity(exact.len() + bare.len());
    for tag in exact.into_iter().chain(bare) {
        if !out.contains(&tag) {
            out.push(tag);
        }
    }
    out
}

/// The first recognizer `for_tag` gives for a `requested` BCP-47 tag (or the
/// same language without its region), and with [`Reach::OrProfile`] whatever
/// `for_profile` gives when none does.
///
/// # Errors
///
/// [`OcrError::MissingLanguage`] naming `requested`, as Windows names them,
/// when none has a recognizer and `reach` is [`Reach::Requested`]; otherwise
/// the error of `for_profile`.
pub(crate) fn choose_engine<E>(
    requested: &[String],
    reach: Reach,
    mut for_tag: impl FnMut(&str) -> Option<E>,
    for_profile: impl FnOnce() -> Result<E, OcrError>,
) -> Result<E, OcrError> {
    if let Some(engine) = candidates(requested).iter().find_map(|tag| for_tag(tag)) {
        return Ok(engine);
    }
    match reach {
        Reach::Requested => Err(OcrError::MissingLanguage(windows_tags(requested))),
        Reach::OrProfile => for_profile(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|tag| (*tag).to_string()).collect()
    }

    /// Stands in for Windows: a recognizer exists only for `installed`, and
    /// the profile always gives one.
    fn choose(requested: &[&str], installed: &[&str], reach: Reach) -> Result<String, OcrError> {
        choose_engine(
            &tags(requested),
            reach,
            |tag| installed.contains(&tag).then(|| tag.to_string()),
            || Ok("profile".to_string()),
        )
    }

    #[test]
    fn a_requested_language_is_read_with_its_own_recognizer() {
        for reach in [Reach::Requested, Reach::OrProfile] {
            assert_eq!(choose(&["zh-Hans", "zh-Hant"], &["zh-Hant"], reach).unwrap(), "zh-Hant");
        }
    }

    /// Only a profile language (here `en-US`) having a recognizer would have
    /// the sweep store what that made of a Korean page, so it is told the
    /// language is missing.
    #[test]
    fn the_sweep_is_never_given_a_profile_recognizer() {
        let chosen = choose(&["ko-KR"], &["en-US"], Reach::Requested);
        assert!(
            matches!(&chosen, Err(OcrError::MissingLanguage(named)) if named == &["ko-KR"]),
            "{chosen:?}"
        );
    }

    /// Windows decides whether another region of the language serves the
    /// requested tag or the bare language, so an installed `pt-PT` that it
    /// refuses for both leaves the sweep with nothing, not with the profile
    /// recognizer.
    #[test]
    fn a_tag_windows_refuses_is_missing_even_when_its_language_is_installed() {
        let chosen = choose(&["pt-BR"], &["pt-PT"], Reach::Requested);
        assert!(matches!(chosen, Err(OcrError::MissingLanguage(_))), "{chosen:?}");
    }

    #[test]
    fn a_regional_tag_windows_refuses_is_asked_again_without_its_region() {
        for reach in [Reach::Requested, Reach::OrProfile] {
            assert_eq!(choose(&["pt-BR"], &["pt"], reach).unwrap(), "pt");
        }
    }

    #[test]
    fn the_requested_region_is_asked_before_the_bare_language() {
        let mut asked = Vec::new();
        let chosen = choose_engine(
            &tags(&["pt-BR"]),
            Reach::Requested,
            |tag| {
                asked.push(tag.to_string());
                (tag == "pt-BR").then(|| tag.to_string())
            },
            || panic!("the profile was asked"),
        );
        assert_eq!(chosen.unwrap(), "pt-BR");
        assert_eq!(asked, ["pt-BR"]);
    }

    /// Simplified and traditional Chinese are different recognizers, so the
    /// script stays and plain `zh` is never asked.
    #[test]
    fn chinese_keeps_its_script() {
        let mut asked = Vec::new();
        let chosen = choose_engine(
            &tags(&["zh-Hans", "zh-Hant"]),
            Reach::Requested,
            |tag| {
                asked.push(tag.to_string());
                None::<String>
            },
            || panic!("the profile was asked"),
        );
        assert!(matches!(chosen, Err(OcrError::MissingLanguage(_))), "{chosen:?}");
        assert_eq!(asked, ["zh-Hans", "zh-Hant"]);
    }

    /// Vision's `vi-VT` is not a tag Windows has data under; asking for it
    /// would hold the sweep for good and name a pack no one can install.
    #[test]
    fn vietnamese_is_asked_for_as_windows_names_it() {
        assert_eq!(choose(&["vi-VT"], &["vi-VN"], Reach::Requested).unwrap(), "vi-VN");
        assert_eq!(choose(&["vi-VT"], &["vi"], Reach::Requested).unwrap(), "vi");
        let chosen = choose(&["vi-VT"], &[], Reach::Requested);
        assert!(
            matches!(&chosen, Err(OcrError::MissingLanguage(named)) if named == &["vi-VN"]),
            "{chosen:?}"
        );
    }

    #[test]
    fn no_tag_used_by_the_sweep_is_left_as_vision_names_it() {
        for language in ["korean", "japanese", "chinese", "vietnamese", "portuguese", "other"] {
            for tag in windows_tags(&crate::OcrOptions::for_language(language).languages) {
                assert_ne!(tag, "vi-VT", "{language}");
            }
        }
    }

    #[test]
    fn a_page_the_reader_opens_falls_back_to_the_profile_languages() {
        assert_eq!(choose(&["ko-KR"], &["en-US"], Reach::OrProfile).unwrap(), "profile");
    }

    #[test]
    fn the_profile_is_not_asked_while_a_requested_language_answers() {
        let chosen = choose_engine(
            &tags(&["ko-KR"]),
            Reach::OrProfile,
            |tag| Some(tag.to_string()),
            || panic!("the profile was asked"),
        );
        assert_eq!(chosen.unwrap(), "ko-KR");
    }
}
