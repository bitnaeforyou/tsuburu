//! Lists of digests the publisher signed.
//!
//! A release and the published corpus each carry a `SHA256SUMS`, in the
//! text form `sha256sum` writes, and a `SHA256SUMS.sig` over its exact
//! bytes. [`SignedList`] is the only way to read one, and the only way to
//! make one is to check its signature, so no caller can read a list it has
//! not verified.

use ed25519_dalek::{Signature, VerifyingKey};

/// The key that says a release is ours.
///
/// Public, so it belongs in the source: this is the half that checks, and
/// the half that signs has never been on GitHub and never will be. It lives
/// on one machine beside the key that signs the Android package, which is
/// what makes this worth more than the digests alone - whoever takes the
/// account that publishes cannot sign with it.
///
/// Changing this abandons everyone running an older copy: their update will
/// refuse a release they cannot verify, which is the right answer and also a
/// dead end. Losing the other half means the same thing, for the corpus too.
pub(crate) const PUBLISHER: [u8; 32] = [
    0x7e, 0xf5, 0x29, 0xbf, 0x94, 0x5a, 0xe8, 0x73, 0x23, 0x1c, 0x5d, 0xe6, 0x2a, 0xdc, 0x58, 0xc3,
    0xed, 0xc3, 0x8d, 0x2c, 0xd9, 0xe8, 0xf3, 0xc2, 0x46, 0xdd, 0xea, 0x86, 0x7a, 0x0d, 0x12, 0x54,
];

/// Hosts a release may be fetched from.
///
/// Each file's address comes out of the release listing rather than being
/// built here, so it is a value from the network saying where the next
/// version of this program should be downloaded from.
const PUBLISHERS: &[&str] =
    &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];

/// Whether `url` is an `https` address on one of the hosts releases are
/// published at.
pub fn is_published_at(url: &str) -> bool {
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .map(|host| host.split(':').next().unwrap_or(host))
        .unwrap_or_default();
    PUBLISHERS.contains(&host)
}

/// A list that does not carry the publisher's signature, or is not text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the list was not signed by whoever publishes tsuburu")]
pub struct NotSigned;

/// The text of a `SHA256SUMS` whose signature has been checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedList(String);

impl SignedList {
    /// Checks `signature` over the exact bytes of `list` with [`PUBLISHER`].
    ///
    /// `verify_strict` rather than `verify`: it refuses the small-order keys
    /// and signatures that make a plain check accept one thing as two.
    ///
    /// # Errors
    ///
    /// [`NotSigned`] when the signature is not 64 bytes, does not verify, or
    /// the list is not UTF-8.
    pub fn verify(list: &[u8], signature: &[u8]) -> Result<Self, NotSigned> {
        Self::verified_by(&PUBLISHER, list, signature)
    }

    /// [`SignedList::verify`] with another key. Tests only: a list signed
    /// with the real key in shard or release form would be a list every
    /// installed copy takes.
    ///
    /// # Errors
    ///
    /// As [`SignedList::verify`].
    #[cfg(any(test, feature = "test-util"))]
    pub fn verify_with(key: &[u8; 32], list: &[u8], signature: &[u8]) -> Result<Self, NotSigned> {
        Self::verified_by(key, list, signature)
    }

    fn verified_by(key: &[u8; 32], list: &[u8], signature: &[u8]) -> Result<Self, NotSigned> {
        let key = VerifyingKey::from_bytes(key).map_err(|_| NotSigned)?;
        let signature: [u8; 64] = signature.try_into().map_err(|_| NotSigned)?;
        key.verify_strict(list, &Signature::from_bytes(&signature)).map_err(|_| NotSigned)?;
        let text = std::str::from_utf8(list).map_err(|_| NotSigned)?;
        Ok(Self(text.to_owned()))
    }

    /// The list exactly as it was signed.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `(digest, name)` for each line that has the two spaces `sha256sum`
    /// writes between them, split at the first two, neither trimmed nor
    /// lowercased. A line without them is skipped.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.lines().filter_map(|line| line.split_once("  "))
    }

    /// The digest the first line naming `name` gives, trimmed and
    /// lowercased; the name is compared trimmed.
    pub fn listed_digest(&self, name: &str) -> Option<String> {
        self.entries().find_map(|(digest, said)| {
            (said.trim() == name).then(|| digest.trim().to_ascii_lowercase())
        })
    }
}

/// A list and its signature made with the publisher's key, for tests that
/// show the key in [`SignedList::verify`] is the publisher's.
#[cfg(any(test, feature = "test-util"))]
pub mod vectors {
    /// A one-line release list.
    pub const SIGNED_LISTING: &[u8] = b"aaaa  tsuburu-x86_64-unknown-linux-gnu.tar.gz\n";
    /// [`SIGNED_LISTING`] signed with the key that is kept off this
    /// machine's repository, by `openssl pkeyutl -sign -rawin`, which is what
    /// the release script runs.
    pub const REAL_SIGNATURE: [u8; 64] = [
        0xdf, 0x82, 0x2a, 0x2a, 0x1b, 0xb5, 0x36, 0x68, 0x83, 0x26, 0xc4, 0x36, 0x2d, 0xa9, 0xfd,
        0xd3, 0x7e, 0x03, 0x07, 0x99, 0xdb, 0x55, 0xcf, 0xa2, 0x09, 0x88, 0xed, 0x02, 0x2a, 0x7f,
        0x5a, 0x6d, 0x19, 0xe8, 0x30, 0x1d, 0x53, 0x82, 0xef, 0x88, 0xbe, 0x60, 0x66, 0x69, 0xe3,
        0x65, 0x80, 0x19, 0x88, 0xe0, 0xad, 0x35, 0x48, 0x70, 0x56, 0x65, 0x8a, 0xb9, 0x7f, 0x3c,
        0x83, 0x20, 0xbb, 0x0f,
    ];
}

#[cfg(test)]
mod tests {
    use super::vectors::{REAL_SIGNATURE, SIGNED_LISTING};
    use super::*;

    fn list(text: &str) -> SignedList {
        SignedList(text.to_owned())
    }

    #[test]
    fn a_listing_the_publisher_signed_is_accepted() {
        let got = SignedList::verify(SIGNED_LISTING, &REAL_SIGNATURE).unwrap();
        assert_eq!(got.as_str().as_bytes(), SIGNED_LISTING);
    }

    #[test]
    fn a_listing_that_was_changed_after_signing_is_refused() {
        let tampered = b"bbbb  tsuburu-x86_64-unknown-linux-gnu.tar.gz\n";
        assert_eq!(SignedList::verify(tampered, &REAL_SIGNATURE), Err(NotSigned));
    }

    #[test]
    fn a_signature_by_somebody_else_is_refused() {
        let mut theirs = REAL_SIGNATURE;
        theirs[0] ^= 0x01;
        assert_eq!(SignedList::verify(SIGNED_LISTING, &theirs), Err(NotSigned));
        // And nothing at all where a signature should be.
        assert_eq!(SignedList::verify(SIGNED_LISTING, &[]), Err(NotSigned));
        assert_eq!(SignedList::verify(SIGNED_LISTING, &[0u8; 63]), Err(NotSigned));
    }

    #[test]
    fn a_list_the_publisher_signed_is_refused_under_another_key() {
        let other = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]).verifying_key().to_bytes();
        assert_eq!(
            SignedList::verify_with(&other, SIGNED_LISTING, &REAL_SIGNATURE),
            Err(NotSigned)
        );
    }

    #[test]
    fn only_github_is_fetched_from() {
        assert!(is_published_at("https://github.com/owner/repo/releases/download/v1/x.zip"));
        assert!(is_published_at("https://objects.githubusercontent.com/whatever"));
        assert!(!is_published_at("https://evil.example/x.zip"));
        assert!(!is_published_at("http://github.com/x.zip"));
        assert!(!is_published_at("https://github.com.evil.example/x.zip"));
    }

    #[test]
    fn a_digest_is_read_by_the_name_beside_it() {
        let sums = list(
            "\
aaaa  tsuburu-x86_64-pc-windows-msvc.zip
bbbb  tsuburu-aarch64-apple-darwin.zip
",
        );
        assert_eq!(sums.listed_digest("tsuburu-aarch64-apple-darwin.zip").as_deref(), Some("bbbb"));
        assert_eq!(sums.listed_digest("tsuburu-0.4.0.apk"), None);
    }

    #[test]
    fn a_digest_is_read_from_the_first_line_naming_the_file_as_written() {
        let sums = list(
            "\
AAAA  tsuburu-aarch64-apple-darwin.zip
bbbb  tsuburu-aarch64-apple-darwin.zip
 cccc   tsuburu-x86_64-pc-windows-msvc.zip
dddd tsuburu-0.4.0.apk
",
        );
        // The digest is lowercased and the name trimmed; the first line wins.
        assert_eq!(sums.listed_digest("tsuburu-aarch64-apple-darwin.zip").as_deref(), Some("aaaa"));
        // Split on the first two spaces, so the name's own leading space is trimmed.
        assert_eq!(
            sums.listed_digest("tsuburu-x86_64-pc-windows-msvc.zip").as_deref(),
            Some("cccc")
        );
        // One space is not the separator.
        assert_eq!(sums.listed_digest("tsuburu-0.4.0.apk"), None);
    }

    #[test]
    fn entries_are_the_raw_halves_of_each_line_with_two_spaces() {
        let sums = list("AAAA  name  \nno separator\n cccc   other\n");
        let got: Vec<(&str, &str)> = sums.entries().collect();
        assert_eq!(got, vec![("AAAA", "name  "), (" cccc", " other")]);
    }
}
