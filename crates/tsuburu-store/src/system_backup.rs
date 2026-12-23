//! The phone's own system backup leaves out the files
//! [`KEPT_OUT_OF_SYSTEM_BACKUP`] names; this checks the Android rules say
//! the same.

use crate::KEPT_OUT_OF_SYSTEM_BACKUP;
use std::collections::BTreeSet;

const ANDROID_XML: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../mobile/src-tauri/gen/android/app/src/main/res/xml/"
);

/// The `path` of every `<exclude>` in `xml`, checking each is in the
/// `root` domain: where Tauri's `app_data_dir()` points on Android.
fn excluded(xml: &str) -> BTreeSet<String> {
    xml.split("<exclude")
        .skip(1)
        .map(|rest| {
            let element = &rest[..rest.find("/>").expect("a self-closing <exclude/>")];
            assert!(element.contains(r#"domain="root""#), "outside the data directory: {element}");
            let path = element.split(r#"path=""#).nth(1).expect("an exclude with a path");
            path[..path.find('"').unwrap()].to_string()
        })
        .collect()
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
    let xml = std::fs::read_to_string(format!("{ANDROID_XML}data_extraction_rules.xml")).unwrap();
    assert_eq!(excluded(section(&xml, "cloud-backup")), expected());
    assert_eq!(excluded(section(&xml, "device-transfer")), expected());
    assert!(!xml.contains("<include"), "an include would leave everything else out");
}

#[test]
fn android_11_and_earlier_leave_out_exactly_these_files() {
    let xml = std::fs::read_to_string(format!("{ANDROID_XML}backup_rules.xml")).unwrap();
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
