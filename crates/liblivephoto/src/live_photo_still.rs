use std::error::Error;
use std::fmt;

use liblivephoto_format::{exif_makernote, heif_exif_tiff, jpeg_exif_tiff, replace_exif_makernote};

const APPLE_MAKERNOTE_PREFIX: &[u8] = b"Apple iOS\0\0\x01MM";
const APPLE_ASSET_IDENTIFIER_TAG: u16 = 0x0011;
const ASCII_TIFF_TYPE: u16 = 2;
const APPLE_MAKERNOTE_IFD_OFFSET: usize = 14;
const APPLE_MAKERNOTE_ENTRY_SIZE: usize = 12;
const APPLE_MAKERNOTE_NEXT_IFD_SIZE: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LivePhotoStillError {
    detail: String,
}

impl LivePhotoStillError {
    fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }

    fn external(context: &str, error: impl fmt::Display) -> Self {
        Self::new(format!("{context}: {error}"))
    }
}

impl fmt::Display for LivePhotoStillError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.detail)
    }
}

impl Error for LivePhotoStillError {}

pub type LivePhotoStillResult<T> = std::result::Result<T, LivePhotoStillError>;

/// Build an Apple MakerNote that stores the pairing identifier out-of-line.
///
/// The identifier must be at least 4 ASCII characters. TIFF stores an ASCII value
/// of at most 4 bytes inline, and macOS ImageIO/PFMetadataImage mis-decodes an
/// inline tag 17 value, so a shorter identifier cannot be represented in a pair
/// that the platform decodes correctly.
pub fn build_apple_makernote(content_identifier: &str) -> LivePhotoStillResult<Vec<u8>> {
    if content_identifier.is_empty()
        || !content_identifier.is_ascii()
        || content_identifier.as_bytes().contains(&0)
    {
        return Err(LivePhotoStillError::new(
            "Live Photo content identifier must be non-empty ASCII without NUL bytes",
        ));
    }
    if content_identifier.len() < 4 {
        return Err(LivePhotoStillError::new(
            "Live Photo content identifier must be at least 4 ASCII characters so the MakerNote value can be stored out-of-line",
        ));
    }

    let identifier = content_identifier.to_ascii_uppercase();
    let mut value = identifier.into_bytes();
    value.push(0);
    let value_count = u32::try_from(value.len())
        .map_err(|_| LivePhotoStillError::new("Live Photo content identifier is too large"))?;

    let mut output = APPLE_MAKERNOTE_PREFIX.to_vec();
    output.extend_from_slice(&1_u16.to_be_bytes());
    output.extend_from_slice(&APPLE_ASSET_IDENTIFIER_TAG.to_be_bytes());
    output.extend_from_slice(&ASCII_TIFF_TYPE.to_be_bytes());
    output.extend_from_slice(&value_count.to_be_bytes());
    let value_offset = APPLE_MAKERNOTE_IFD_OFFSET
        .checked_add(2)
        .and_then(|offset| offset.checked_add(APPLE_MAKERNOTE_ENTRY_SIZE))
        .and_then(|offset| offset.checked_add(APPLE_MAKERNOTE_NEXT_IFD_SIZE))
        .ok_or_else(|| LivePhotoStillError::new("Apple MakerNote offset overflow"))?;
    let value_offset = u32::try_from(value_offset)
        .map_err(|_| LivePhotoStillError::new("Apple MakerNote offset exceeds u32"))?;
    output.extend_from_slice(&value_offset.to_be_bytes());
    output.extend_from_slice(&0_u32.to_be_bytes());
    output.extend_from_slice(&value);
    Ok(output)
}

fn tiff_type_byte_width(field_type: u16) -> Option<usize> {
    match field_type {
        1 | 2 | 6 | 7 => Some(1),
        3 | 8 => Some(2),
        4 | 9 | 11 | 13 => Some(4),
        5 | 10 | 12 => Some(8),
        _ => None,
    }
}

fn byte_ranges_overlap(a_start: usize, a_end: usize, b_start: usize, b_end: usize) -> bool {
    a_start < b_end && b_start < a_end
}

/// Returns `Some(None)` for inline values (which live inside the IFD entry bytes) and
/// `Some(Some((start, end)))` for in-bounds out-of-line value ranges. Returns `None` whenever
/// overlap safety cannot be proven so callers conservatively fall back to append-only updates.
fn maker_note_external_range(maker_note: &[u8], entry: &[u8]) -> Option<Option<(usize, usize)>> {
    let field_type = u16::from_be_bytes([*entry.get(2)?, *entry.get(3)?]);
    let width = tiff_type_byte_width(field_type)?;
    let count = usize::try_from(u32::from_be_bytes([
        *entry.get(4)?,
        *entry.get(5)?,
        *entry.get(6)?,
        *entry.get(7)?,
    ]))
    .ok()?;
    let byte_len = width.checked_mul(count)?;
    if byte_len <= 4 {
        return Some(None);
    }
    let offset = usize::try_from(u32::from_be_bytes([
        *entry.get(8)?,
        *entry.get(9)?,
        *entry.get(10)?,
        *entry.get(11)?,
    ]))
    .ok()?;
    let end = offset.checked_add(byte_len)?;
    if end > maker_note.len() {
        return None;
    }
    Some(Some((offset, end)))
}

/// Write `value` into the existing tag 17 slot when it is provably exclusive to tag 17, or append
/// a new out-of-line value at the end of `output` otherwise. Returns `(true, old_off)`-style patch
/// data via direct mutation of `output` so every non-tag-17 byte and offset stays valid.
fn write_makernote_identifier_slot(
    output: &mut Vec<u8>,
    old: &[u8],
    entry_count: usize,
    target_entry_start: usize,
    ifd_end: usize,
    value: &[u8],
) {
    let target = &old[target_entry_start..target_entry_start + 12];
    let old_field_type = u16::from_be_bytes([target[2], target[3]]);
    let old_count = usize::try_from(u32::from_be_bytes([
        target[4], target[5], target[6], target[7],
    ]))
    .unwrap_or(usize::MAX);
    let old_offset = usize::try_from(u32::from_be_bytes([
        target[8], target[9], target[10], target[11],
    ]))
    .unwrap_or(usize::MAX);
    let old_end = old_offset.checked_add(old_count);

    let mut safe_slot = old_field_type == ASCII_TIFF_TYPE
        && old_count > 4
        && old_offset >= ifd_end
        && old_end.is_some_and(|end| end <= old.len());

    if safe_slot {
        let slot_start = old_offset;
        let slot_end = old_end.unwrap_or(usize::MAX);
        for index in 0..entry_count {
            let start = 16 + index * 12;
            if start == target_entry_start {
                continue;
            }
            let entry = &old[start..start + 12];
            match maker_note_external_range(old, entry) {
                Some(None) => {}
                Some(Some((other_start, other_end))) => {
                    if byte_ranges_overlap(slot_start, slot_end, other_start, other_end) {
                        safe_slot = false;
                        break;
                    }
                }
                None => {
                    safe_slot = false;
                    break;
                }
            }
        }
    }

    let len = match u32::try_from(value.len()) {
        Ok(len) => len,
        Err(_) => return,
    };
    output[target_entry_start + 2..target_entry_start + 4]
        .copy_from_slice(&ASCII_TIFF_TYPE.to_be_bytes());
    output[target_entry_start + 4..target_entry_start + 8].copy_from_slice(&len.to_be_bytes());

    if safe_slot {
        let slot_end = old_end.unwrap_or(usize::MAX);
        if slot_end == old.len() {
            // Exclusive tail slot: truncate old tail and write compact new tail.
            output.truncate(old_offset);
            output.extend_from_slice(value);
            if let Ok(offset) = u32::try_from(old_offset) {
                output[target_entry_start + 8..target_entry_start + 12]
                    .copy_from_slice(&offset.to_be_bytes());
            }
            return;
        }
        if value.len() <= old_count {
            // Non-tail exclusive slot: overwrite in place without moving any other offset.
            output[old_offset..old_offset + value.len()].copy_from_slice(value);
            output[old_offset + value.len()..slot_end].fill(0);
            if let Ok(offset) = u32::try_from(old_offset) {
                output[target_entry_start + 8..target_entry_start + 12]
                    .copy_from_slice(&offset.to_be_bytes());
            }
            return;
        }
    }

    // Conservative fallback: preserve every existing byte and offset by appending at EOF.
    if let Ok(offset) = u32::try_from(output.len()) {
        output[target_entry_start + 8..target_entry_start + 12]
            .copy_from_slice(&offset.to_be_bytes());
    }
    output.extend_from_slice(value);
}

pub(crate) fn pairing_makernote(
    tiff: Option<&[u8]>,
    identifier: &str,
) -> LivePhotoStillResult<Vec<u8>> {
    let generated = build_apple_makernote(identifier)?;
    let Some(old) = tiff
        .map(exif_makernote)
        .transpose()
        .map_err(|e| LivePhotoStillError::external("read source MakerNote", e))?
        .flatten()
    else {
        return Ok(generated);
    };
    if !old.starts_with(APPLE_MAKERNOTE_PREFIX) {
        return Ok(generated);
    }
    let count = u16::from_be_bytes(
        old.get(14..16)
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| LivePhotoStillError::new("truncated Apple MakerNote"))?,
    ) as usize;
    let entries_bytes = count
        .checked_mul(APPLE_MAKERNOTE_ENTRY_SIZE)
        .ok_or_else(|| LivePhotoStillError::new("Apple MakerNote entry-count overflow"))?;
    let ifd_end = 16_usize
        .checked_add(entries_bytes)
        .and_then(|end| end.checked_add(APPLE_MAKERNOTE_NEXT_IFD_SIZE))
        .ok_or_else(|| LivePhotoStillError::new("Apple MakerNote IFD size overflow"))?;
    old.get(16..16 + entries_bytes)
        .ok_or_else(|| LivePhotoStillError::new("truncated Apple MakerNote entry"))?;
    old.get(ifd_end - APPLE_MAKERNOTE_NEXT_IFD_SIZE..ifd_end)
        .ok_or_else(|| LivePhotoStillError::new("truncated Apple MakerNote next-IFD pointer"))?;

    let value = [identifier.to_ascii_uppercase().as_bytes(), &[0]].concat();
    u32::try_from(value.len()).map_err(|_| LivePhotoStillError::new("identifier too large"))?;

    let mut output = old.clone();
    let mut found = false;
    for n in 0..count {
        let start = 16 + n * 12;
        let entry = old
            .get(start..start + 12)
            .ok_or_else(|| LivePhotoStillError::new("truncated Apple MakerNote entry"))?;
        if u16::from_be_bytes([entry[0], entry[1]]) != APPLE_ASSET_IDENTIFIER_TAG {
            continue;
        }
        if found {
            return Err(LivePhotoStillError::new(
                "duplicate Apple pairing identifier",
            ));
        }
        found = true;
        write_makernote_identifier_slot(&mut output, &old, count, start, ifd_end, &value);
    }
    if !found {
        return Err(LivePhotoStillError::new(
            "Apple MakerNote lacks an editable identifier",
        ));
    }
    Ok(output)
}

fn apple_makernote_identifier(maker_note: &[u8]) -> LivePhotoStillResult<Option<String>> {
    if !maker_note.starts_with(APPLE_MAKERNOTE_PREFIX) {
        return Ok(None);
    }
    let count_offset = APPLE_MAKERNOTE_IFD_OFFSET;
    let count_end = count_offset
        .checked_add(2)
        .ok_or_else(|| LivePhotoStillError::new("Apple MakerNote entry-count overflow"))?;
    let count_bytes = maker_note.get(count_offset..count_end).ok_or_else(|| {
        LivePhotoStillError::new("Apple MakerNote is truncated before entry count")
    })?;
    let entry_count =
        usize::from(u16::from_be_bytes(count_bytes.try_into().map_err(
            |_| LivePhotoStillError::new("invalid Apple MakerNote entry count"),
        )?));

    let entries_start = count_end;
    for index in 0..entry_count {
        let entry_start = entries_start
            .checked_add(
                index
                    .checked_mul(APPLE_MAKERNOTE_ENTRY_SIZE)
                    .ok_or_else(|| {
                        LivePhotoStillError::new("Apple MakerNote entry offset overflow")
                    })?,
            )
            .ok_or_else(|| LivePhotoStillError::new("Apple MakerNote entry offset overflow"))?;
        let entry_end = entry_start
            .checked_add(APPLE_MAKERNOTE_ENTRY_SIZE)
            .ok_or_else(|| LivePhotoStillError::new("Apple MakerNote entry end overflow"))?;
        let entry = maker_note
            .get(entry_start..entry_end)
            .ok_or_else(|| LivePhotoStillError::new("Apple MakerNote entry is truncated"))?;
        let tag = u16::from_be_bytes([entry[0], entry[1]]);
        let field_type = u16::from_be_bytes([entry[2], entry[3]]);
        if tag != APPLE_ASSET_IDENTIFIER_TAG || field_type != ASCII_TIFF_TYPE {
            continue;
        }
        let component_count =
            usize::try_from(u32::from_be_bytes([entry[4], entry[5], entry[6], entry[7]])).map_err(
                |_| LivePhotoStillError::new("Apple MakerNote value count exceeds usize"),
            )?;
        if component_count == 0 {
            return Err(LivePhotoStillError::new(
                "Apple MakerNote asset identifier is empty",
            ));
        }
        let value = if component_count <= 4 {
            entry.get(8..8 + component_count).ok_or_else(|| {
                LivePhotoStillError::new("inline Apple MakerNote value is truncated")
            })?
        } else {
            let offset = usize::try_from(u32::from_be_bytes([
                entry[8], entry[9], entry[10], entry[11],
            ]))
            .map_err(|_| LivePhotoStillError::new("Apple MakerNote value offset exceeds usize"))?;
            let end = offset
                .checked_add(component_count)
                .ok_or_else(|| LivePhotoStillError::new("Apple MakerNote value range overflow"))?;
            maker_note
                .get(offset..end)
                .ok_or_else(|| LivePhotoStillError::new("Apple MakerNote value is out of bounds"))?
        };
        let value = value.strip_suffix(&[0]).unwrap_or(value);
        if value.is_empty() || !value.is_ascii() {
            return Err(LivePhotoStillError::new(
                "Apple MakerNote asset identifier is not valid ASCII",
            ));
        }
        return String::from_utf8(value.to_vec())
            .map(Some)
            .map_err(|error| LivePhotoStillError::external("Apple MakerNote identifier", error));
    }
    Ok(None)
}

/// Read the Apple Live Photo ContentIdentifier without decoding unrelated EXIF tags.
///
/// Real Android files can contain vendor EXIF encodings that strict third-party
/// semantic decoders reject. Pair validation only needs the structurally located
/// MakerNote, so the rest of the TIFF graph remains opaque.
pub fn read_apple_content_identifier(data: &[u8]) -> LivePhotoStillResult<Option<String>> {
    let tiff = if data.starts_with(&[0xff, 0xd8]) {
        jpeg_exif_tiff(data)
            .map_err(|error| LivePhotoStillError::external("read JPEG EXIF APP1", error))?
    } else {
        heif_exif_tiff(data)
            .map_err(|error| LivePhotoStillError::external("read HEIF EXIF item", error))?
    };
    let Some(tiff) = tiff else {
        return Ok(None);
    };
    let Some(maker_note) = exif_makernote(&tiff)
        .map_err(|error| LivePhotoStillError::external("read TIFF MakerNote", error))?
    else {
        return Ok(None);
    };
    apple_makernote_identifier(&maker_note)
}

/// Build raw TIFF EXIF for a JPEG-derived Live Photo still.
///
/// The JPEG APP1 payload is preserved structurally. Only the ExifIFD MakerNote
/// is replaced, so unknown Android vendor tags and their original value offsets
/// never have to be decoded or reserialized. The returned bytes begin directly
/// at the TIFF header, which is the input contract of libheif's EXIF writer.
pub fn build_live_photo_jpeg_exif(
    source_jpeg: &[u8],
    content_identifier: &str,
) -> LivePhotoStillResult<Vec<u8>> {
    let source_tiff = jpeg_exif_tiff(source_jpeg)
        .map_err(|error| LivePhotoStillError::external("read source JPEG raw EXIF", error))?;
    let maker_note = pairing_makernote(source_tiff.as_deref(), content_identifier)?;
    replace_exif_makernote(source_tiff.as_deref(), &maker_note)
        .map_err(|error| LivePhotoStillError::external("replace JPEG EXIF MakerNote", error))
}

#[cfg(test)]
fn disable_motion_photo_flag(data: &mut [u8]) -> bool {
    const PATTERNS: &[&[u8]] = &[
        b"Camera:MotionPhoto=\"1\"",
        b"GCamera:MotionPhoto=\"1\"",
        b"Camera:MotionPhoto='1'",
        b"GCamera:MotionPhoto='1'",
        b"Camera:MicroVideo=\"1\"",
        b"GCamera:MicroVideo=\"1\"",
        b"Camera:MicroVideo='1'",
        b"GCamera:MicroVideo='1'",
    ];
    let mut changed = false;
    for pattern in PATTERNS {
        let value_index = pattern.len().saturating_sub(2);
        let mut start = 0usize;
        while start < data.len() {
            let Some(relative) = data[start..]
                .windows(pattern.len())
                .position(|window| window == *pattern)
            else {
                break;
            };
            let match_start = start + relative;
            let absolute_value = match_start + value_index;
            data[absolute_value] = b'0';
            changed = true;
            start = match_start + pattern.len();
        }
    }
    changed
}

pub fn write_live_photo_heif_still(
    static_heif: &[u8],
    content_identifier: &str,
) -> LivePhotoStillResult<Vec<u8>> {
    let output = crate::heif_io::apple_still(static_heif, content_identifier)
        .map_err(|error| LivePhotoStillError::external("append Live Photo HEIF metadata", error))?;

    let expected = content_identifier.to_ascii_uppercase();
    let actual = read_apple_content_identifier(&output)?.ok_or_else(|| {
        LivePhotoStillError::new("written Live Photo HEIF is missing Apple asset identifier")
    })?;
    if actual != expected {
        return Err(LivePhotoStillError::new(format!(
            "written Live Photo HEIF asset identifier mismatch: expected {expected}, found {actual}"
        )));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rekeying_preserves_unknown_apple_makernote_entries_and_payloads() {
        let mut note = APPLE_MAKERNOTE_PREFIX.to_vec();
        note.extend_from_slice(&2_u16.to_be_bytes());
        note.extend_from_slice(&APPLE_ASSET_IDENTIFIER_TAG.to_be_bytes());
        note.extend_from_slice(&ASCII_TIFF_TYPE.to_be_bytes());
        note.extend_from_slice(&5_u32.to_be_bytes());
        note.extend_from_slice(&44_u32.to_be_bytes());
        note.extend_from_slice(&0xf123_u16.to_be_bytes());
        note.extend_from_slice(&7_u16.to_be_bytes());
        note.extend_from_slice(&4_u32.to_be_bytes());
        note.extend_from_slice(b"keep");
        note.extend_from_slice(&0_u32.to_be_bytes());
        note.extend_from_slice(b"OLD!\0opaque future payload");
        let tiff = replace_exif_makernote(None, &note).unwrap();
        let rewritten = pairing_makernote(Some(&tiff), "NEW-PAIR").unwrap();
        assert_eq!(&rewritten[28..note.len()], &note[28..]);
        assert_eq!(
            apple_makernote_identifier(&rewritten).unwrap().as_deref(),
            Some("NEW-PAIR")
        );
    }

    #[test]
    fn apple_makernote_round_trips_asset_identifier() {
        let maker = build_apple_makernote("df64c2ae-ed3c-4778-bfca-c15277e521d2").unwrap();
        assert!(maker.starts_with(APPLE_MAKERNOTE_PREFIX));
        assert_eq!(
            apple_makernote_identifier(&maker).unwrap().as_deref(),
            Some("DF64C2AE-ED3C-4778-BFCA-C15277E521D2")
        );
    }

    #[test]
    fn apple_makernote_rejects_unrepresentable_short_identifiers() {
        for short in ["A", "AB", "ABC"] {
            let error = build_apple_makernote(short).unwrap_err();
            assert!(
                error.to_string().contains("at least 4 ASCII characters"),
                "{short}: {error}"
            );
        }
        for length in [4, 5, 16, 36, 63] {
            let identifier: String = "AB12".chars().cycle().take(length).collect();
            let maker = build_apple_makernote(&identifier).unwrap();
            let entry = &maker[APPLE_MAKERNOTE_IFD_OFFSET + 2..][..APPLE_MAKERNOTE_ENTRY_SIZE];
            assert_eq!(
                u16::from_be_bytes([entry[0], entry[1]]),
                APPLE_ASSET_IDENTIFIER_TAG
            );
            assert_eq!(u16::from_be_bytes([entry[2], entry[3]]), ASCII_TIFF_TYPE);
            let count = u32::from_be_bytes([entry[4], entry[5], entry[6], entry[7]]);
            assert_eq!(count as usize, identifier.len() + 1);
            let offset = u32::from_be_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
            assert_eq!(
                &maker[offset..offset + identifier.len()],
                identifier.as_bytes()
            );
            assert_eq!(maker[offset + identifier.len()], 0);
        }
    }

    #[test]
    fn rekeying_short_identifiers_is_rejected() {
        let maker = build_apple_makernote("LONG-INITIAL-ID").unwrap();
        let tiff = replace_exif_makernote(None, &maker).unwrap();
        assert!(pairing_makernote(Some(&tiff), "A").is_err());
        let rekeyed = pairing_makernote(Some(&tiff), "ABCD").unwrap();
        assert_eq!(
            apple_makernote_identifier(&rekeyed).unwrap().as_deref(),
            Some("ABCD")
        );
    }

    #[test]
    fn motion_photo_flag_is_disabled_without_changing_length() {
        let mut xmp = b"<rdf:Description Camera:MotionPhoto=\"1\"/>".to_vec();
        let len = xmp.len();
        assert!(disable_motion_photo_flag(&mut xmp));
        assert_eq!(xmp.len(), len);
        assert!(xmp
            .windows(b"Camera:MotionPhoto=\"0\"".len())
            .any(|window| { window == b"Camera:MotionPhoto=\"0\"" }));
    }

    #[test]
    fn pairing_makernote_repeated_uuid_rekey_is_byte_idempotent_and_compact() {
        let u1 = "11111111-2222-4333-8444-555555555555";
        let u2 = "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE";
        let m0 = build_apple_makernote(u1).unwrap();
        let expected_len = m0.len();
        let mut current = m0.clone();

        for cycle in 0..10 {
            let target = if cycle % 2 == 0 { u2 } else { u1 };
            let tiff = replace_exif_makernote(None, &current).unwrap();
            let rekeyed = pairing_makernote(Some(&tiff), target).unwrap();
            assert_eq!(
                rekeyed.len(),
                expected_len,
                "cycle {cycle}: MakerNote must not accumulate orphan strings"
            );
            assert_eq!(
                apple_makernote_identifier(&rekeyed).unwrap().as_deref(),
                Some(target)
            );

            // Re-applying the identical pairing identifier must be byte-identical.
            let tiff2 = replace_exif_makernote(None, &rekeyed).unwrap();
            let again = pairing_makernote(Some(&tiff2), target).unwrap();
            assert_eq!(
                again, rekeyed,
                "cycle {cycle}: repeated rekey must be idempotent"
            );
            current = rekeyed;
        }
    }

    #[test]
    fn pairing_makernote_tail_slot_grow_and_shrink_replace_orphans() {
        let m0 = build_apple_makernote("AAAAAAAA").unwrap(); // 32-byte IFD area + 9-byte value
        let t0 = replace_exif_makernote(None, &m0).unwrap();
        let grown = pairing_makernote(Some(&t0), "BBBBBBBBBBBB").unwrap();
        assert_eq!(
            grown.len(),
            32 + 13,
            "tail slot must be replaced, not appended after"
        );
        assert!(
            !grown.windows(8).any(|w| w == b"AAAAAAAA"),
            "old identifier bytes must not remain orphaned in MakerNote"
        );
        assert_eq!(
            apple_makernote_identifier(&grown).unwrap().as_deref(),
            Some("BBBBBBBBBBBB")
        );

        let t1 = replace_exif_makernote(None, &grown).unwrap();
        let shrunk = pairing_makernote(Some(&t1), "CCCC").unwrap();
        assert_eq!(
            shrunk.len(),
            32 + 5,
            "shrinking tail slot must compact cleanly"
        );
        assert_eq!(
            apple_makernote_identifier(&shrunk).unwrap().as_deref(),
            Some("CCCC")
        );
        assert_eq!(&shrunk[32..37], b"CCCC\0");
    }

    #[test]
    fn pairing_makernote_overlap_and_inline_safety_fallbacks() {
        // Tag 17 occupies [44, 56), but sibling entry points at [46, 50) inside that slot.
        let mut note = APPLE_MAKERNOTE_PREFIX.to_vec();
        note.extend_from_slice(&2_u16.to_be_bytes());
        note.extend_from_slice(&APPLE_ASSET_IDENTIFIER_TAG.to_be_bytes());
        note.extend_from_slice(&ASCII_TIFF_TYPE.to_be_bytes());
        note.extend_from_slice(&12_u32.to_be_bytes());
        note.extend_from_slice(&44_u32.to_be_bytes());
        note.extend_from_slice(&2_u16.to_be_bytes()); // tag 0x0002
        note.extend_from_slice(&7_u16.to_be_bytes()); // type UNDEFINED (out-of-line since count > 4)
        note.extend_from_slice(&6_u32.to_be_bytes());
        note.extend_from_slice(&46_u32.to_be_bytes());
        note.extend_from_slice(&0_u32.to_be_bytes()); // next IFD
        note.extend_from_slice(b"OLD-PAIR-ID\0");
        assert_eq!(note.len(), 56);
        let sibling_range = note[46..52].to_vec();

        let tiff = replace_exif_makernote(None, &note).unwrap();
        let rewritten = pairing_makernote(Some(&tiff), "ABCD").unwrap();
        assert!(
            rewritten.len() > note.len(),
            "overlapping slot must conservatively fall back to append"
        );
        assert_eq!(
            &rewritten[46..52],
            sibling_range.as_slice(),
            "overlapping sibling payload bytes must not be overwritten in place"
        );
        assert_eq!(
            apple_makernote_identifier(&rewritten).unwrap().as_deref(),
            Some("ABCD")
        );

        // Inline tag 17 (count <= 4) must never write into an in-band offset.
        let mut inline_note = APPLE_MAKERNOTE_PREFIX.to_vec();
        inline_note.extend_from_slice(&2_u16.to_be_bytes());
        inline_note.extend_from_slice(&APPLE_ASSET_IDENTIFIER_TAG.to_be_bytes());
        inline_note.extend_from_slice(&ASCII_TIFF_TYPE.to_be_bytes());
        inline_note.extend_from_slice(&4_u32.to_be_bytes());
        inline_note.extend_from_slice(b"OLD\0");
        inline_note.extend_from_slice(&3_u16.to_be_bytes()); // tag 0x0003
        inline_note.extend_from_slice(&7_u16.to_be_bytes());
        inline_note.extend_from_slice(&4_u32.to_be_bytes());
        inline_note.extend_from_slice(&44_u32.to_be_bytes());
        inline_note.extend_from_slice(&0_u32.to_be_bytes());
        inline_note.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);

        let tiff2 = replace_exif_makernote(None, &inline_note).unwrap();
        let rekeyed_inline = pairing_makernote(Some(&tiff2), "NEWTAG").unwrap();
        assert_eq!(
            &rekeyed_inline[44..48],
            &[0xDE, 0xAD, 0xBE, 0xEF],
            "bytes after inline IFD entries must stay at their original offsets"
        );
        assert_eq!(
            apple_makernote_identifier(&rekeyed_inline)
                .unwrap()
                .as_deref(),
            Some("NEWTAG")
        );
    }
}
