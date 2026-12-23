//! Portable snapshots of recognised text.
//!
//! The expensive artefact is the text, not the images: a whole language's
//! worth fits in a few hundred megabytes. A shard is one gallery-id range,
//! named by the hash of its bytes, so that copies from anywhere can be
//! verified and merged. How shards travel (HTTP, torrent, a USB stick) is
//! deliberately outside this crate.

use crate::store::PageText;
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

const MAGIC: &[u8; 4] = b"TSDX";
const VERSION: u16 = 1;

/// How many gallery ids one shard covers. Ids run past four million, so this
/// keeps the file count in the tens.
///
/// Every producer uses this, so a file written from the settings tab and one
/// written from the command line land on the same boundaries, and a reader
/// importing both is never handed two shards that half-overlap.
pub const RANGE: i32 = 100_000;

#[derive(Debug, thiserror::Error)]
pub enum ShardError {
    #[error("not a tsuburu dialogue shard")]
    BadMagic,
    #[error("shard version {0} is newer than this tsuburu understands")]
    NewerVersion(u16),
    #[error("shard is corrupt: {0}")]
    Corrupt(String),
    #[error("shard hash does not match its name")]
    HashMismatch,
    #[error("shard is past what this will take in: {0}")]
    TooBig(Bound),
    /// Raised by [`Shard::encode`], which knows the range, so whoever
    /// publishes the corpus can see which one outgrew the bounds.
    #[error("shard {first_id}..{last_id} is past what readers take in: {bound}")]
    RangeTooBig { first_id: i32, last_id: i32, bound: Bound },
}

/// Which of the bounds every reader holds a shard to was passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    Bytes,
    Strings,
    Containers,
}

impl std::fmt::Display for Bound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bytes => write!(f, "more than {UNPACKED_LIMIT} bytes unpacked"),
            Self::Strings => write!(f, "more than {MAX_STRINGS} strings"),
            Self::Containers => write!(f, "more than {MAX_CONTAINERS} arrays and objects"),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardEntry {
    pub gallery_id: i32,
    pub pages: Vec<PageText>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shard {
    pub first_id: i32,
    pub last_id: i32,
    pub entries: Vec<ShardEntry>,
}

/// The most a shard may come to once unpacked.
///
/// The largest published shard unpacks to about 90 MB; this is room for one
/// well over twice that and still far below what refusing protects.
pub const UNPACKED_LIMIT: u64 = 256 * 1024 * 1024;

/// The most strings (lines and object keys) a shard may hold.
///
/// The byte cap alone does not bound memory: an empty line is three bytes of
/// JSON and a 24-byte `String` once parsed, so a shard at the byte cap could
/// come to gigabytes. The largest published shard holds about 3.83 million
/// by this count; this allows a little over twice that. At the bound a
/// hostile shard of empty lines still builds about 200 MB of `String`s, and
/// up to half again while the vector holding them grows: about what a real
/// shard twice the largest published one would take, which is the price of
/// taking real shards at all.
const MAX_STRINGS: usize = 8_000_000;

/// The most arrays and objects a shard may hold.
///
/// Derived structs read from JSON arrays as well as objects, so a page can
/// be written with no strings at all; this bounds the entries and pages
/// themselves. Each entry and each page opens at least one array or object
/// in either form. The largest published shard holds about 325 thousand of
/// these (measured, brackets inside lines included), so two million leaves
/// room for one six times its size and caps a hostile shard at about a
/// million pages. Memory as a whole is bounded by this and [`MAX_STRINGS`]
/// together, not by either alone.
const MAX_CONTAINERS: usize = 2_000_000;

impl Shard {
    /// Packs the shard into its file form.
    ///
    /// # Errors
    ///
    /// [`ShardError::RangeTooBig`] when the shard is past what
    /// [`Shard::decode`] takes, so no file is written that an installed
    /// reader would refuse.
    pub fn encode(&self) -> Result<Vec<u8>, ShardError> {
        let json = serde_json::to_vec(self).map_err(|e| ShardError::Corrupt(e.to_string()))?;
        check_bounds(&json).map_err(|bound| ShardError::RangeTooBig {
            first_id: self.first_id,
            last_id: self.last_id,
            bound,
        })?;
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&json).map_err(|e| ShardError::Corrupt(e.to_string()))?;
        let body = encoder.finish().map_err(|e| ShardError::Corrupt(e.to_string()))?;

        let mut out = Vec::with_capacity(body.len() + 6);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_be_bytes());
        out.extend_from_slice(&body);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ShardError> {
        if bytes.len() < 6 || &bytes[0..4] != MAGIC {
            return Err(ShardError::BadMagic);
        }
        let version = u16::from_be_bytes([bytes[4], bytes[5]]);
        if version > VERSION {
            return Err(ShardError::NewerVersion(version));
        }
        // Shards are made to be passed between readers, so the bytes are
        // somebody else's. A megabyte of deflated nothing expands to a
        // gigabyte, and with `panic = "abort"` a failed allocation is the
        // whole program rather than a refused import.
        let mut json = Vec::new();
        let mut room = DeflateDecoder::new(&bytes[6..]).take(UNPACKED_LIMIT + 1);
        room.read_to_end(&mut json).map_err(|e| ShardError::Corrupt(e.to_string()))?;
        // Counted before anything is built.
        check_bounds(&json).map_err(ShardError::TooBig)?;
        serde_json::from_slice(&json).map_err(|e| ShardError::Corrupt(e.to_string()))
    }

    /// `dialogue-<first>-<last>-<hash16>.tsd`
    pub fn file_name(&self, encoded: &[u8]) -> String {
        format!("dialogue-{}-{}-{}.tsd", self.first_id, self.last_id, short_hash(encoded))
    }

    /// Reads a name [`Shard::file_name`] writes, refusing every other.
    ///
    /// The grammar is `dialogue-<first>-<last>-<hash>.tsd`: `<first>` and
    /// `<last>` are ASCII decimal digits with no sign and no leading zero (a
    /// lone `0` is fine), each at most [`i32::MAX`], `<first>` not above
    /// `<last>`, and `<hash>` is exactly 16 lowercase hex digits. Nothing
    /// comes before or after. `tools/sign-corpus.sh` checks the same grammar
    /// before it signs a list of shards, and both are tested against
    /// `tools/testdata/shard-names.txt`.
    pub fn parse_file_name(name: &str) -> Option<ShardName<'_>> {
        let rest = name.strip_prefix("dialogue-")?.strip_suffix(".tsd")?;
        let mut parts = rest.split('-');
        let first_id = id_in_name(parts.next()?)?;
        let last_id = id_in_name(parts.next()?)?;
        let hash = parts.next()?;
        let is_hash =
            hash.len() == 16 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        (parts.next().is_none() && is_hash && first_id <= last_id).then_some(ShardName {
            first_id,
            last_id,
            hash,
        })
    }

    /// Refuses a file whose contents do not match the hash in its name.
    pub fn decode_named(name: &str, bytes: &[u8]) -> Result<Self, ShardError> {
        let expected = name
            .strip_suffix(".tsd")
            .and_then(|s| s.rsplit('-').next())
            .ok_or(ShardError::BadMagic)?;
        if expected != short_hash(bytes) {
            return Err(ShardError::HashMismatch);
        }
        Self::decode(bytes)
    }
}

/// What a shard's file name says: its range, and the first 16 hex digits of
/// the SHA-256 of its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShardName<'name> {
    pub first_id: i32,
    pub last_id: i32,
    pub hash: &'name str,
}

/// One id as a file name writes it: digits only, no sign, no leading zero.
/// `str::parse` alone would also take a `+`.
fn id_in_name(digits: &str) -> Option<i32> {
    let canonical = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'));
    canonical.then(|| digits.parse().ok()).flatten()
}

/// Refuses unpacked shard JSON past [`UNPACKED_LIMIT`], [`MAX_STRINGS`] or
/// [`MAX_CONTAINERS`]. Writers and readers share it, so the two cannot drift.
fn check_bounds(json: &[u8]) -> Result<(), Bound> {
    if json.len() as u64 > UNPACKED_LIMIT {
        return Err(Bound::Bytes);
    }
    // Every string has two quotes; an escaped quote inside one only makes
    // this count higher.
    if memchr::memchr_iter(b'"', json).count() / 2 > MAX_STRINGS {
        return Err(Bound::Strings);
    }
    // A bracket inside a line is counted too, which only makes this stricter.
    if memchr::memchr2_iter(b'[', b'{', json).count() > MAX_CONTAINERS {
        return Err(Bound::Containers);
    }
    Ok(())
}

fn short_hash(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {

    /// Shards travel between readers, so a hostile one is a small file that
    /// unpacks to more memory than the machine has.
    #[test]
    fn a_shard_that_unpacks_to_too_much_is_refused() {
        use flate2::write::DeflateEncoder;
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_be_bytes());
        let mut packer = DeflateEncoder::new(Vec::new(), Compression::best());
        let block = vec![b' '; 1 << 20];
        for _ in 0..600 {
            packer.write_all(&block).unwrap();
        }
        out.extend_from_slice(&packer.finish().unwrap());
        assert!(out.len() < 1 << 20, "the packed shard is small: {}", out.len());
        assert!(matches!(Shard::decode(&out), Err(ShardError::TooBig(_))));
    }
    use super::*;

    /// Measured by the same counts `decode` uses, on the largest published
    /// shard (ids 900000-999999): 3,824,753 strings and 325,297 containers.
    const LARGEST_PUBLISHED_STRINGS: usize = 3_825_000;
    const LARGEST_PUBLISHED_CONTAINERS: usize = 325_000;
    /// About 90 MB unpacked.
    const LARGEST_PUBLISHED_BYTES: usize = 90_000_000;

    /// A packed shard of one gallery whose `pages` share `lines` empty lines.
    /// Each page adds two containers and two keys; the shard itself adds four
    /// containers and five keys.
    fn packed_shard_of_empty_lines(pages: usize, lines: usize) -> Vec<u8> {
        let mut json = Vec::with_capacity(lines * 3 + pages * 24 + 128);
        json.extend_from_slice(
            br#"{"first_id":0,"last_id":0,"entries":[{"gallery_id":1,"pages":["#,
        );
        for page in 0..pages {
            if page > 0 {
                json.push(b',');
            }
            json.extend_from_slice(br#"{"page":0,"lines":["#);
            let here = lines / pages + usize::from(page < lines % pages);
            for at in 0..here {
                if at > 0 {
                    json.push(b',');
                }
                json.extend_from_slice(br#""""#);
            }
            json.extend_from_slice(b"]}");
        }
        json.extend_from_slice(b"]}]}");
        assert!((json.len() as u64) < UNPACKED_LIMIT, "under the byte cap on its own");

        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_be_bytes());
        let mut packer = DeflateEncoder::new(Vec::new(), Compression::fast());
        packer.write_all(&json).unwrap();
        out.extend_from_slice(&packer.finish().unwrap());
        out
    }

    /// Small in JSON, large once parsed: an empty line is three bytes of
    /// JSON and a whole `String` in memory.
    #[test]
    fn a_shard_of_more_lines_than_this_will_hold_is_refused() {
        let out = packed_shard_of_empty_lines(1, LARGEST_PUBLISHED_STRINGS * 2 + 500_000);
        assert!(matches!(Shard::decode(&out), Err(ShardError::TooBig(_))));
    }

    /// The bounds hold hostile shards off only as long as the real ones still
    /// fit; a cut below the largest published shard would stop the corpus
    /// fetch at it.
    #[test]
    fn a_shard_the_size_of_the_largest_published_one_is_taken_and_written() {
        let pages = LARGEST_PUBLISHED_CONTAINERS / 2;
        let lines = LARGEST_PUBLISHED_STRINGS - 5 - pages * 2;
        let out = packed_shard_of_empty_lines(pages, lines);
        let shard = Shard::decode(&out).expect("a real-sized shard is taken");
        assert_eq!(shard.entries[0].pages.len(), pages);
        shard.encode().expect("and can be written again");
    }

    /// The byte bound, which the shard above stays far under. Checked on the
    /// gate `encode` and `decode` share: a padded real-sized shard took over
    /// six seconds through `encode`'s compression.
    #[test]
    fn as_many_bytes_as_the_largest_published_shard_are_taken() {
        assert_eq!(check_bounds(&vec![b' '; LARGEST_PUBLISHED_BYTES]), Ok(()));
    }

    /// A producer held to the same bounds as every reader cannot publish a
    /// shard no installed reader will take.
    #[test]
    fn a_shard_past_what_readers_take_is_not_written() {
        let lines = Shard {
            first_id: 300_000,
            last_id: 399_999,
            entries: vec![ShardEntry {
                gallery_id: 300_001,
                pages: vec![PageText { page: 0, lines: vec![String::new(); MAX_STRINGS] }],
            }],
        };
        let refused = lines.encode().unwrap_err();
        assert!(
            matches!(
                refused,
                ShardError::RangeTooBig {
                    first_id: 300_000,
                    last_id: 399_999,
                    bound: Bound::Strings
                }
            ),
            "{refused:?}"
        );
        assert!(refused.to_string().contains("300000..399999"), "{refused}");

        let pages = Shard {
            first_id: 300_000,
            last_id: 399_999,
            entries: vec![ShardEntry {
                gallery_id: 300_001,
                pages: vec![PageText { page: 0, lines: Vec::new() }; MAX_CONTAINERS / 2],
            }],
        };
        let refused = pages.encode().unwrap_err();
        assert!(
            matches!(refused, ShardError::RangeTooBig { bound: Bound::Containers, .. }),
            "{refused:?}"
        );
        assert!(refused.to_string().contains("arrays and objects"), "{refused}");
    }

    /// Structs may also be written as JSON arrays, which need no strings at
    /// all, so the line count alone does not bound how many pages a shard
    /// builds.
    #[test]
    fn a_shard_of_more_pages_than_this_will_hold_is_refused_in_any_json_form() {
        let pages = MAX_CONTAINERS / 2 + 1_000;
        let mut json = Vec::with_capacity(pages * 7 + 64);
        json.extend_from_slice(b"[0,0,[[1,[");
        for at in 0..pages {
            if at > 0 {
                json.push(b',');
            }
            json.extend_from_slice(b"[0,[]]");
        }
        json.extend_from_slice(b"]]]]");
        assert!(!json.contains(&b'"'), "no strings to count");

        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_be_bytes());
        let mut packer = DeflateEncoder::new(Vec::new(), Compression::fast());
        packer.write_all(&json).unwrap();
        out.extend_from_slice(&packer.finish().unwrap());
        assert!(matches!(Shard::decode(&out), Err(ShardError::TooBig(_))));
    }

    #[test]
    fn a_shard_in_array_form_within_the_bounds_still_reads() {
        let json = b"[5,6,[[5,[[0,[]]]]]]";
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_be_bytes());
        let mut packer = DeflateEncoder::new(Vec::new(), Compression::fast());
        packer.write_all(json).unwrap();
        out.extend_from_slice(&packer.finish().unwrap());
        let shard = Shard::decode(&out).unwrap();
        assert_eq!(shard.entries[0].pages, vec![PageText { page: 0, lines: vec![] }]);
    }

    fn sample() -> Shard {
        Shard {
            first_id: 1000,
            last_id: 1999,
            entries: vec![ShardEntry {
                gallery_id: 1234,
                pages: vec![PageText {
                    page: 0, lines: vec!["일단".into(), "구급차라도".into()]
                }],
            }],
        }
    }

    #[test]
    fn round_trips() {
        let shard = sample();
        let bytes = shard.encode().unwrap();
        assert_eq!(Shard::decode(&bytes).unwrap(), shard);
    }

    #[test]
    fn name_carries_range_and_hash_and_is_verified() {
        let shard = sample();
        let bytes = shard.encode().unwrap();
        let name = shard.file_name(&bytes);
        assert!(name.starts_with("dialogue-1000-1999-"));
        assert_eq!(Shard::decode_named(&name, &bytes).unwrap(), shard);

        let mut tampered = bytes.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        assert!(matches!(Shard::decode_named(&name, &tampered), Err(ShardError::HashMismatch)));
    }

    /// Shared with the signing script, so the two read names the same way.
    const NAMES: &str = include_str!("../../../tools/testdata/shard-names.txt");

    #[test]
    fn a_shard_name_is_read_exactly_as_the_signer_reads_it() {
        let mut checked = 0;
        for line in NAMES.lines().filter(|line| !line.starts_with('#') && !line.is_empty()) {
            let (kind, name) = (&line[..2], &line[3..]);
            let parsed = Shard::parse_file_name(name);
            match kind {
                "ok" => assert!(parsed.is_some(), "should be read: {name:?}"),
                "no" => assert!(parsed.is_none(), "should be refused: {name:?}"),
                other => panic!("unknown kind {other:?} in {line:?}"),
            }
            checked += 1;
        }
        assert!(checked > 30, "only {checked} names were read");
    }

    #[test]
    fn a_shard_name_says_its_range_and_hash() {
        let shard = sample();
        let bytes = shard.encode().unwrap();
        let name = shard.file_name(&bytes);
        let parsed = Shard::parse_file_name(&name).unwrap();
        assert_eq!((parsed.first_id, parsed.last_id), (1000, 1999));
        assert_eq!(parsed.hash, &name["dialogue-1000-1999-".len()..name.len() - 4]);
        // Names that cannot sit on one line of the shared file.
        assert!(Shard::parse_file_name("dialogue-0-1-0123456789abcdef.tsd\n").is_none());
        assert!(Shard::parse_file_name("dialogue-0-1-0123456789abcdef.tsd\r").is_none());
        assert!(Shard::parse_file_name("dialogue-0\t-1-0123456789abcdef.tsd").is_none());
    }

    #[test]
    fn rejects_foreign_and_future_files() {
        assert!(matches!(Shard::decode(b"nope"), Err(ShardError::BadMagic)));
        let mut future = sample().encode().unwrap();
        future[4..6].copy_from_slice(&99u16.to_be_bytes());
        assert!(matches!(Shard::decode(&future), Err(ShardError::NewerVersion(99))));
    }

    #[test]
    fn a_reader_refusal_says_more_than_once() {
        let text = ShardError::TooBig(Bound::Strings).to_string();
        assert_eq!(text.matches("more than").count(), 1, "{text}");
        assert!(text.contains(&MAX_STRINGS.to_string()), "{text}");
    }
}
