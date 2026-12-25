//! 갤러리 메타데이터 파싱.
//!
//! `GET /galleries/{id}.js`는 `var galleryinfo = {...};` 형태의 자바스크립트
//! 한 줄을 반환한다. 접두사를 떼면 JSON이다.

use serde::{Deserialize, Serialize};

const PREFIX: &str = "var galleryinfo =";

#[derive(Debug, thiserror::Error)]
pub enum GalleryError {
    #[error("gallery format changed: missing `{PREFIX}` prefix")]
    MissingPrefix,
    #[error("gallery format changed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("gallery format changed: a page hash is not 64 lowercase hex digits")]
    PageHash,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GalleryFile {
    pub hash: String,
    pub name: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub hasavif: u8,
}

#[derive(Debug, Clone, Deserialize)]
struct RawTag {
    tag: Option<String>,
    #[serde(default)]
    female: serde_json::Value,
    #[serde(default)]
    male: serde_json::Value,
}

/// `[{"artist": "pallomi", "url": "..."}]` and its siblings all carry the name
/// under a different key, so each list gets its own shape.
#[derive(Debug, Clone, Deserialize)]
struct RawArtist {
    artist: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawGroup {
    group: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawParody {
    parody: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawCharacter {
    character: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawGallery {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    japanese_title: Option<String>,
    #[serde(default)]
    galleryurl: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    tags: Option<Vec<RawTag>>,
    #[serde(default)]
    artists: Option<Vec<RawArtist>>,
    #[serde(default)]
    groups: Option<Vec<RawGroup>>,
    #[serde(default)]
    parodys: Option<Vec<RawParody>>,
    #[serde(default)]
    characters: Option<Vec<RawCharacter>>,
    #[serde(default)]
    files: Vec<GalleryFile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Gallery {
    pub title: Option<String>,
    pub japanese_title: Option<String>,
    pub gallery_url: Option<String>,
    pub kind: Option<String>,
    pub language: Option<String>,
    pub date: Option<String>,
    pub tags: Vec<String>,
    pub artists: Vec<String>,
    pub groups: Vec<String>,
    /// hitomi calls these "parodys"; everywhere else they are series.
    pub series: Vec<String>,
    pub characters: Vec<String>,
    pub files: Vec<GalleryFile>,
}

fn is_truthy(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Number(n) => n.as_i64().is_some_and(|i| i != 0),
        serde_json::Value::String(s) => s != "0" && !s.is_empty(),
        serde_json::Value::Bool(b) => *b,
        _ => false,
    }
}

pub fn parse_gallery_info(body: &str) -> Result<Gallery, GalleryError> {
    let json = body
        .trim_start()
        .strip_prefix(PREFIX)
        .ok_or(GalleryError::MissingPrefix)?
        .trim()
        .trim_end_matches(';');

    let raw: RawGallery = serde_json::from_str(json)?;
    if !raw.files.iter().all(|f| crate::image::is_image_hash(&f.hash)) {
        return Err(GalleryError::PageHash);
    }

    let tags = raw
        .tags
        .unwrap_or_default()
        .into_iter()
        .filter_map(|t| {
            let name = t.tag?;
            Some(if is_truthy(&t.female) {
                format!("female:{name}")
            } else if is_truthy(&t.male) {
                format!("male:{name}")
            } else {
                name
            })
        })
        .collect();

    Ok(Gallery {
        title: raw.title,
        japanese_title: raw.japanese_title,
        gallery_url: raw.galleryurl,
        kind: raw.kind,
        language: raw.language,
        date: raw.date,
        tags,
        artists: names(raw.artists, |a| a.artist),
        groups: names(raw.groups, |g| g.group),
        series: names(raw.parodys, |p| p.parody),
        characters: names(raw.characters, |c| c.character),
        files: raw.files,
    })
}

/// These lists are `null` far more often than they are empty.
fn names<T>(list: Option<Vec<T>>, name: impl Fn(T) -> Option<String>) -> Vec<String> {
    list.unwrap_or_default()
        .into_iter()
        .filter_map(|item| name(item).map(|n| n.trim().to_lowercase()))
        .filter(|n| !n.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_gallery_info_fixture() {
        let body = include_str!("../tests/fixtures/gallery.js");
        let g = parse_gallery_info(body).unwrap();
        assert_eq!(g.artists, vec!["fernlow", "quillon"]);
        assert_eq!(g.series, vec!["copper sails", "paper comets", "willow signal"]);
        assert_eq!(g.tags.len(), 7);
        assert!(g.tags.contains(&"male:hat".to_string()));
        assert!(g.groups.is_empty(), "the field is null, not an empty list");
        assert_eq!(g.files.len(), 212);
        assert_eq!(g.files[0].hash.len(), 64);
        assert!(g.files[0].hash.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(g.files[0].width > 0 && g.files[0].height > 0);
        assert!(g.gallery_url.is_some());
    }

    /// A page's hash becomes part of an address on this server and on
    /// hitomi's, so one that is not a hash is the format having changed.
    #[test]
    fn a_page_whose_hash_is_not_a_hash_is_a_format_change() {
        for hash in ["../api/cards?ids=1", "", "ABCDEF", &"A".repeat(64), &"a".repeat(63)] {
            let body =
                format!(r#"var galleryinfo = {{"files":[{{"hash":"{hash}","name":"1.jpg"}}]}};"#);
            assert!(matches!(parse_gallery_info(&body), Err(GalleryError::PageHash)), "{hash:?}");
        }
    }

    #[test]
    fn rejects_body_without_prefix() {
        assert!(matches!(parse_gallery_info(r#"{"files":[]}"#), Err(GalleryError::MissingPrefix)));
    }

    #[test]
    fn reports_json_errors_as_format_changes() {
        assert!(matches!(
            parse_gallery_info("var galleryinfo = {not json};"),
            Err(GalleryError::Json(_))
        ));
    }

    #[test]
    fn namespaces_gendered_tags() {
        let body = r#"var galleryinfo = {"files":[],"tags":[
            {"tag":"glasses","female":"","male":""},
            {"tag":"sole female","female":"1","male":""},
            {"tag":"yaoi","female":"","male":1}]};"#;
        let g = parse_gallery_info(body).unwrap();
        assert_eq!(g.tags, vec!["glasses", "female:sole female", "male:yaoi"]);
    }
}
