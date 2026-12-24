//! Whether Windows can read any of the languages a work asks for, decided
//! from the lists Windows gives, so the rule is tested on every system.

use crate::OcrError;

/// Why the sweep cannot read pages, given the BCP-47 tags `requested` and
/// the OCR languages `installed`.
///
/// Only a requested language counts. The engine falls back to the reader's
/// profile languages for a page the reader opens, but a sweep reading with a
/// recognizer for another language would store what that made of the page,
/// so it waits as when nothing is installed.
/// A tag counts as installed when an installed one has the same primary
/// language subtag: Windows itself matches `ko-KR` to its `ko` recognizer,
/// and a loose match lets the engine try, as it did before it was asked.
pub(crate) fn missing_languages(requested: &[String], installed: &[String]) -> Option<OcrError> {
    let is_installed = |tag: &String| {
        installed.iter().any(|have| primary(have).eq_ignore_ascii_case(primary(tag)))
    };
    if requested.iter().any(is_installed) {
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
        let missing = missing_languages(&tags(&["ko-KR"]), &[]);
        let Some(OcrError::MissingLanguage(named)) = missing else {
            panic!("expected missing recognition data, got {missing:?}");
        };
        assert_eq!(named, tags(&["ko-KR"]));
    }

    #[test]
    fn a_requested_language_is_found_by_its_language_part() {
        let requested = tags(&["ko-KR"]);
        assert!(missing_languages(&requested, &tags(&["ko"])).is_none());
        assert!(missing_languages(&requested, &tags(&["KO-kr"])).is_none());
        let chinese = tags(&["zh-Hans", "zh-Hant"]);
        assert!(missing_languages(&chinese, &tags(&["zh-Hans-CN"])).is_none());
    }

    /// Only a profile language having data (here `en-US`) would have the
    /// sweep store what a recognizer for another language made of the page,
    /// so it holds as when nothing is installed.
    #[test]
    fn a_profile_language_alone_holds_the_sweep() {
        let missing = missing_languages(&tags(&["ko-KR"]), &tags(&["en-US"]));
        assert!(matches!(missing, Some(OcrError::MissingLanguage(named)) if named == ["ko-KR"]));
    }

    #[test]
    fn other_installed_languages_do_not_count() {
        let installed = tags(&["ja", "en-US"]);
        let missing = missing_languages(&tags(&["es-ES"]), &installed);
        assert!(matches!(missing, Some(OcrError::MissingLanguage(named)) if named == ["es-ES"]));
    }
}
