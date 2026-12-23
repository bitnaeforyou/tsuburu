//! The phone's own system backup leaves out the files
//! [`KEPT_OUT_OF_SYSTEM_BACKUP`] names; this checks the Android rules say
//! the same.
//!
//! It lives in this crate because the store owns the file names, and the
//! mobile crate is outside `cargo test --workspace`, so a check kept there
//! would not run with the rest.

use crate::KEPT_OUT_OF_SYSTEM_BACKUP;
use std::collections::BTreeSet;

const ANDROID_XML: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../mobile/src-tauri/gen/android/app/src/main/res/xml/"
);

/// `xml` with its `<!-- -->` comments taken out, so an exclude that is
/// commented out does not count.
fn without_comments(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let end = rest[start..].find("-->").map(|end| start + end + "-->".len());
        rest = end.map_or("", |end| &rest[end..]);
    }
    out.push_str(rest);
    out
}

/// The value of attribute `name` in the start tag `element`.
fn attribute<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    let after = element.split(&format!(r#"{name}=""#)).nth(1)?;
    after.split('"').next()
}

/// The `path` of every `<exclude>` in `xml`, whether written `<exclude/>` or
/// `<exclude></exclude>`, checking each is in the `root` domain: where
/// Tauri's `app_data_dir()` points on Android.
fn excluded(xml: &str) -> BTreeSet<String> {
    let xml = without_comments(xml);
    xml.split("<exclude")
        .skip(1)
        .map(|rest| {
            let element = rest.split('>').next().unwrap_or(rest);
            assert_eq!(
                attribute(element, "domain"),
                Some("root"),
                "outside the data directory: {element}"
            );
            attribute(element, "path")
                .unwrap_or_else(|| panic!("an exclude without a path: {element}"))
                .to_string()
        })
        .collect()
}

#[test]
fn the_reader_handles_comments_and_both_ways_of_closing_an_exclude() {
    let xml = r#"<a>
        <!-- <exclude domain="root" path="commented.redb"/> -->
        <exclude domain="root" path="one.redb"/>
        <exclude path="two.redb" domain="root"></exclude>
    </a>"#;
    let found: Vec<String> = excluded(xml).into_iter().collect();
    assert_eq!(found, ["one.redb", "two.redb"]);
}

fn section<'a>(xml: &'a str, tag: &str) -> &'a str {
    let start = xml.find(&format!("<{tag}")).unwrap_or_else(|| panic!("no <{tag}>"));
    let end = xml.find(&format!("</{tag}>")).unwrap_or_else(|| panic!("no </{tag}>"));
    &xml[start..end]
}

fn expected() -> BTreeSet<String> {
    KEPT_OUT_OF_SYSTEM_BACKUP.iter().map(|name| name.to_string()).collect()
}

#[test]
fn android_12_and_later_leave_out_exactly_these_files() {
    let xml = without_comments(
        &std::fs::read_to_string(format!("{ANDROID_XML}data_extraction_rules.xml")).unwrap(),
    );
    assert_eq!(excluded(section(&xml, "cloud-backup")), expected());
    assert_eq!(excluded(section(&xml, "device-transfer")), expected());
    assert!(!xml.contains("<include"), "an include would leave everything else out");
}

#[test]
fn android_11_and_earlier_leave_out_exactly_these_files() {
    let xml = without_comments(
        &std::fs::read_to_string(format!("{ANDROID_XML}backup_rules.xml")).unwrap(),
    );
    assert_eq!(excluded(section(&xml, "full-backup-content")), expected());
    assert!(!xml.contains("<include"), "an include would leave everything else out");
}

#[test]
fn the_manifest_points_at_both_rule_files() {
    let manifest = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../mobile/src-tauri/gen/android/app/src/main/AndroidManifest.xml"
    ))
    .unwrap();
    assert!(manifest.contains(r#"android:dataExtractionRules="@xml/data_extraction_rules""#));
    assert!(manifest.contains(r#"android:fullBackupContent="@xml/backup_rules""#));
}
