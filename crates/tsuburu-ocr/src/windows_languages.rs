//! Whether Windows can read any of the languages a work asks for, decided
//! from the lists Windows gives, so the rule is tested on every system.

use crate::OcrError;

/// Why no page can be read, given the BCP-47 tags `requested`, the reader's
/// own `profile` languages and the OCR languages `installed`.
///
/// The engine falls back to the profile languages when none of the requested
/// ones is installed, so a page is refused only when neither list has one.
/// A tag counts as installed when an installed one has the same primary
/// language subtag: Windows itself matches `ko-KR` to its `ko` recognizer,
/// and a loose match lets the engine try, as it did before it was asked.
pub(crate) fn missing_languages(
    requested: &[String],
    profile: &[String],
    installed: &[String],
) -> Option<OcrError> {
    let is_installed = |tag: &String| {
        installed.iter().any(|have| primary(have).eq_ignore_ascii_case(primary(tag)))
    };
    if requested.iter().chain(profile).any(is_installed) {
        return None;
    }
    Some(OcrError::MissingLanguage(requested.to_vec()))
}

/// The language part of a tag: `ko` of `ko-KR`, `zh` of `zh-Hans-CN`.
fn primary(tag: &str) -> &str {
    tag.split(['-', '_']).next().unwrap_or(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|tag| (*tag).to_string()).collect()
    }

    #[test]
    fn nothing_installed_names_the_requested_languages() {
        let missing = missing_languages(&tags(&["ko-KR"]), &tags(&["ko-KR"]), &[]);
        let Some(OcrError::MissingLanguage(named)) = missing else {
            panic!("expected missing recognition data, got {missing:?}");
        };
        assert_eq!(named, tags(&["ko-KR"]));
    }

    #[test]
    fn a_requested_language_is_found_by_its_language_part() {
        let requested = tags(&["ko-KR"]);
        assert!(missing_languages(&requested, &[], &tags(&["ko"])).is_none());
        assert!(missing_languages(&requested, &[], &tags(&["KO-kr"])).is_none());
        let chinese = tags(&["zh-Hans", "zh-Hant"]);
        assert!(missing_languages(&chinese, &[], &tags(&["zh-Hans-CN"])).is_none());
    }

    /// The engine reads in a profile language when none requested is there,
    /// so that is no reason to hold the sweep.
    #[test]
    fn a_profile_language_with_data_is_enough() {
        let installed = tags(&["en-US"]);
        assert!(missing_languages(&tags(&["ko-KR"]), &tags(&["en-GB"]), &installed).is_none());
    }

    #[test]
    fn other_installed_languages_do_not_count() {
        let installed = tags(&["ja", "en-US"]);
        let missing = missing_languages(&tags(&["es-ES"]), &tags(&["ko-KR"]), &installed);
        assert!(matches!(missing, Some(OcrError::MissingLanguage(named)) if named == ["es-ES"]));
    }
}
