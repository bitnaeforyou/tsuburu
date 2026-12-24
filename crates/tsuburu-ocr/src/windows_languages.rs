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

/// The first recognizer `for_tag` gives for a `requested` BCP-47 tag, and
/// with [`Reach::OrProfile`] whatever `for_profile` gives when none does.
///
/// # Errors
///
/// [`OcrError::MissingLanguage`] naming `requested` when no requested tag has
/// a recognizer and `reach` is [`Reach::Requested`]; otherwise the error of
/// `for_profile`.
pub(crate) fn choose_engine<E>(
    requested: &[String],
    reach: Reach,
    mut for_tag: impl FnMut(&str) -> Option<E>,
    for_profile: impl FnOnce() -> Result<E, OcrError>,
) -> Result<E, OcrError> {
    if let Some(engine) = requested.iter().find_map(|tag| for_tag(tag)) {
        return Ok(engine);
    }
    match reach {
        Reach::Requested => Err(OcrError::MissingLanguage(requested.to_vec())),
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

    /// Windows decides whether a region of the same language serves the
    /// requested tag, so an installed `pt-PT` that it refuses for `pt-BR`
    /// leaves the sweep with nothing, not with the profile recognizer.
    #[test]
    fn a_tag_windows_refuses_is_missing_even_when_its_language_is_installed() {
        let chosen = choose(&["pt-BR"], &["pt-PT"], Reach::Requested);
        assert!(matches!(chosen, Err(OcrError::MissingLanguage(_))), "{chosen:?}");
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
