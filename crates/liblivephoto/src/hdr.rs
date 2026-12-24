//! Read-only HDR, Gain Map, JPEG MPF, ISO 21496-1, and HEIF `tmap`/`auxC` inspection.
//!
//! This module inspects container declarations and byte ranges without decoding
//! pixels, generating gain maps, or performing tone mapping.

use std::collections::BTreeMap;

use liblivephoto_format::isobmff::{parse_boxes, parse_meta_box, scan_top_level_boxes};
use liblivephoto_format::jpeg_segments::jpeg_metadata_segments;
use liblivephoto_format::FourCC;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;
use quick_xml::XmlVersion;

use crate::{ByteRange, MotionPhoto, MotionPhotoReadError as Error};

/// Adobe HDR Gain Map XMP namespace (`hdrgm:*`).
pub const HDRGM_NAMESPACE: &str = "http://ns.adobe.com/hdr-gain-map/1.0/";
/// Apple HDR Gain Map XMP namespace (`HDRGainMap:*`).
pub const APPLE_HDRGM_NAMESPACE: &str = "http://ns.apple.com/HDRGainMap/1.0/";
/// ISO/TS 21496-1 JPEG APP2 URN prefix (with trailing NUL).
pub const ISO_21496_1_URN_TS: &str = "urn:iso:std:iso:ts:21496:-1";
/// ISO 21496-1 JPEG APP2 URN prefix without `:ts:` (observed in newer writers).
pub const ISO_21496_1_URN: &str = "urn:iso:std:iso:21496:-1";
/// Apple HEIF Gain Map `auxC` URN.
pub const APPLE_HEIF_GAINMAP_URN: &str = "urn:com:apple:photo:2020:aux:hdrgainmap";
/// Xiaohongshu / Red HEIF Gain Map `auxC` URN.
pub const RED_HEIF_GAINMAP_URN: &str = "urn:com:red:photo:2020:aux:hdrgainmap";

const MPF_VERSION_TAG: u16 = 0xb000;
const MPF_NUMBER_OF_IMAGES_TAG: u16 = 0xb001;
const MPF_ENTRY_TAG: u16 = 0xb002;
const MAX_XMP_FIELDS: usize = 128;
const MAX_XMP_VALUE_LEN: usize = 1024;
const MAX_MPF_ENTRIES: usize = 256;

/// One CIPA DC-007 MPF image entry (`0xB002`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JpegMpfEntry {
    pub index: usize,
    pub attributes: u32,
    pub size: u32,
    pub relative_offset: u32,
    /// Absolute range within the JPEG still container when computable and non-empty.
    pub absolute_range: Option<ByteRange>,
    /// True when `absolute_range` lies completely inside `0..still_len`.
    pub in_bounds: bool,
    /// True when `in_bounds` and the image starts with JPEG SOI (`FF D8`).
    pub starts_with_soi: bool,
}

/// Integrity checks across JPEG MPF entries and XMP GainMap declarations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MpfIntegrityReport {
    /// Every non-zero MPF entry lies inside `0..still_len` (before any appended video).
    pub entries_in_bounds: bool,
    /// Every secondary MPF entry (`index > 0`, `size > 0`) starts with JPEG SOI (`FF D8`).
    pub secondary_images_start_with_soi: bool,
    /// Every entry describes one complete, non-overlapping JPEG image; null for a header-only probe.
    pub complete_nonoverlapping_images: Option<bool>,
    /// When XMP declares a positive `Item:Semantic="GainMap"` length and MPF has secondary
    /// entries, whether a secondary entry matches that declared length and lies before video.
    pub gainmap_directory_length_matches: Option<bool>,
}

/// Parsed CIPA DC-007 APP2 `MPF\0` directory and integrity report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JpegMpfInfo {
    pub segment_range: ByteRange,
    pub tiff_base: u64,
    pub little_endian: bool,
    pub version: Option<String>,
    pub number_of_images: Option<u32>,
    pub entries: Vec<JpegMpfEntry>,
    pub integrity: MpfIntegrityReport,
}

/// Read-only HDR Gain Map XMP declarations (`hdrgm:*`, `HDRGainMap:*`, `OpCamera:hdrVersion`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HdrGainMapXmpInfo {
    pub hdrgm_version: Option<String>,
    pub hdrgm_fields: BTreeMap<String, String>,
    pub apple_hdr_gain_map_version: Option<String>,
    pub apple_hdr_gain_map_headroom: Option<String>,
    pub oplus_hdr_version: Option<String>,
    /// Declared `Item:Length` for `Item:Semantic="GainMap"` in `Container:Directory`, if any.
    pub directory_gainmap_length: Option<u64>,
}

impl HdrGainMapXmpInfo {
    pub fn is_empty(&self) -> bool {
        self.hdrgm_version.is_none()
            && self.hdrgm_fields.is_empty()
            && self.apple_hdr_gain_map_version.is_none()
            && self.apple_hdr_gain_map_headroom.is_none()
            && self.oplus_hdr_version.is_none()
            && self.directory_gainmap_length.is_none()
    }
}

/// Read-only ISO 21496-1 APP2 metadata detection in JPEG primary and/or secondary images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iso21496Info {
    pub urn: String,
    pub in_primary: bool,
    pub in_secondary_image: bool,
    pub minimum_version: Option<u16>,
    pub writer_version: Option<u16>,
    pub payload_ranges: Vec<ByteRange>,
}

/// One HEIF `tmap` derived tone-map item detected in `meta`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeifTmapItem {
    pub item_id: u32,
    /// `dimg` referenced item IDs (typically `[base_image_id, gain_map_id]`).
    pub referenced_item_ids: Vec<u32>,
    /// Payload extents in the HEIF container (`iloc`), if located in-file.
    pub extents: Vec<ByteRange>,
}

/// One HEIF auxiliary Gain Map item identified via an `auxC` property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeifGainMapAuxItem {
    pub item_id: u32,
    pub aux_type_urn: String,
    /// Target item IDs referenced via `auxl` (typically the primary image).
    pub aux_target_item_ids: Vec<u32>,
    pub extents: Vec<ByteRange>,
}

/// Read-only HEIF `tmap` and Gain Map `auxC` detection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HeifHdrGainMapInfo {
    pub tmap_items: Vec<HeifTmapItem>,
    pub gain_map_aux_items: Vec<HeifGainMapAuxItem>,
}

impl HeifHdrGainMapInfo {
    pub fn is_empty(&self) -> bool {
        self.tmap_items.is_empty() && self.gain_map_aux_items.is_empty()
    }
}

/// Unified read-only HDR / Gain Map / MPF summary for a still or Motion Photo container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HdrGainMapSummary {
    pub container_mime: String,
    pub has_gain_map: bool,
    pub xmp: Option<HdrGainMapXmpInfo>,
    pub jpeg_mpf: Option<JpegMpfInfo>,
    pub iso_21496_1: Option<Iso21496Info>,
    pub heif_gain_map: Option<HeifHdrGainMapInfo>,
}

impl HdrGainMapSummary {
    /// JSON projection for `llp parse`, `llp check`, and `llp probe`.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "containerMime": self.container_mime,
            "hasGainMap": self.has_gain_map,
            "xmp": self.xmp.as_ref().map(|xmp| serde_json::json!({
                "hdrgmVersion": xmp.hdrgm_version,
                "hdrgmFields": xmp.hdrgm_fields,
                "appleHdrGainMapVersion": xmp.apple_hdr_gain_map_version,
                "appleHdrGainMapHeadroom": xmp.apple_hdr_gain_map_headroom,
                "oplusHdrVersion": xmp.oplus_hdr_version,
                "directoryGainMapLength": xmp.directory_gainmap_length.map(|v| v.to_string()),
            })),
            "jpegMpf": self.jpeg_mpf.as_ref().map(|mpf| serde_json::json!({
                "segmentRange": {
                    "start": mpf.segment_range.lower_bound.to_string(),
                    "end": mpf.segment_range.upper_bound.to_string(),
                },
                "tiffBase": mpf.tiff_base.to_string(),
                "littleEndian": mpf.little_endian,
                "version": mpf.version,
                "numberOfImages": mpf.number_of_images,
                "entries": mpf.entries.iter().map(|entry| serde_json::json!({
                    "index": entry.index,
                    "attributes": format!("{:#010x}", entry.attributes),
                    "size": entry.size,
                    "relativeOffset": entry.relative_offset,
                    "absoluteRange": entry.absolute_range.map(|range| serde_json::json!({
                        "start": range.lower_bound.to_string(),
                        "end": range.upper_bound.to_string(),
                    })),
                    "inBounds": entry.in_bounds,
                    "startsWithSoi": entry.starts_with_soi,
                })).collect::<Vec<_>>(),
                "integrity": {
                    "entriesInBounds": mpf.integrity.entries_in_bounds,
                    "secondaryImagesStartWithSoi": mpf.integrity.secondary_images_start_with_soi,
                    "completeNonoverlappingImages": mpf.integrity.complete_nonoverlapping_images,
                    "gainMapDirectoryLengthMatches": mpf.integrity.gainmap_directory_length_matches,
                },
            })),
            "iso21496_1": self.iso_21496_1.as_ref().map(|iso| serde_json::json!({
                "urn": iso.urn,
                "inPrimary": iso.in_primary,
                "inSecondaryImage": iso.in_secondary_image,
                "minimumVersion": iso.minimum_version,
                "writerVersion": iso.writer_version,
                "payloadRanges": iso.payload_ranges.iter().map(|range| serde_json::json!({
                    "start": range.lower_bound.to_string(),
                    "end": range.upper_bound.to_string(),
                })).collect::<Vec<_>>(),
            })),
            "heifGainMap": self.heif_gain_map.as_ref().map(|heif| serde_json::json!({
                "tmapItems": heif.tmap_items.iter().map(|item| serde_json::json!({
                    "itemId": item.item_id,
                    "referencedItemIds": item.referenced_item_ids,
                    "extents": item.extents.iter().map(|range| serde_json::json!({
                        "start": range.lower_bound.to_string(),
                        "end": range.upper_bound.to_string(),
                    })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
                "gainMapAuxItems": heif.gain_map_aux_items.iter().map(|item| serde_json::json!({
                    "itemId": item.item_id,
                    "auxTypeUrn": item.aux_type_urn,
                    "auxTargetItemIds": item.aux_target_item_ids,
                    "extents": item.extents.iter().map(|range| serde_json::json!({
                        "start": range.lower_bound.to_string(),
                        "end": range.upper_bound.to_string(),
                    })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })),
        })
    }
}

impl MotionPhoto<'_> {
    /// Inspect read-only HDR, Gain Map, JPEG MPF, ISO 21496-1, and HEIF `tmap`/`auxC`
    /// declarations on this asset's still container without modifying any byte.
    pub fn validate_hdr_fidelity(&self) -> Result<(), Error> {
        let still = self.still_bytes()?;
        if self.still().mime == "image/jpeg" {
            validate_jpeg_hdr(still)?;
        }
        Ok(())
    }

    pub fn hdr_summary(&self) -> Result<HdrGainMapSummary, Error> {
        let still = self.still_bytes()?;
        let mime = &self.still().mime;
        let xmp = self.xmp_bytes().ok().flatten();
        Ok(inspect_still_hdr_summary(still, mime, xmp.as_deref()))
    }
}

/// Inspect read-only HDR / Gain Map / MPF declarations on a standalone still buffer
/// (JPEG, HEIC, or AVIF). Never panics on malformed metadata; malformed optional blocks
/// are omitted cleanly.
pub fn inspect_still_hdr_summary(
    still: &[u8],
    mime: &str,
    xmp_packet: Option<&[u8]>,
) -> HdrGainMapSummary {
    let owned_xmp;
    let xmp_bytes = if let Some(packet) = xmp_packet {
        Some(packet)
    } else if mime == "image/jpeg" {
        crate::jpeg_write::read_xmp(still).ok().flatten()
    } else if crate::heif::is_heif_mime(mime) {
        owned_xmp = crate::heif_io::read_xmp(still).ok().flatten();
        owned_xmp.as_deref()
    } else {
        None
    };

    let mut xmp_info = xmp_bytes.and_then(parse_hdr_xmp);
    if let Some(packet) = xmp_bytes {
        if let Ok(parsed) = crate::android::parse_xmp_with_vendor(packet) {
            let gainmap_len = parsed
                .items
                .iter()
                .find(|item| item.semantic.eq_ignore_ascii_case("GainMap"))
                .map(|item| item.length);
            if let Some(len) = gainmap_len {
                xmp_info
                    .get_or_insert_with(HdrGainMapXmpInfo::default)
                    .directory_gainmap_length = Some(len);
            }
        }
    }
    let directory_gainmap_length = xmp_info
        .as_ref()
        .and_then(|info| info.directory_gainmap_length);

    let (jpeg_mpf, iso_21496_1, heif_gain_map) = if mime == "image/jpeg" {
        let mut mpf = parse_jpeg_mpf(still, directory_gainmap_length);
        if directory_gainmap_length.is_some() {
            let dir_ranges = directory_gainmap_ranges(still, mpf.as_ref()).ok();
            if let Some(index) = &mut mpf {
                index.integrity.gainmap_directory_length_matches =
                    Some(dir_ranges.is_some_and(|ranges| {
                        !ranges.is_empty()
                            && ranges.iter().all(|range| {
                                index.entries.iter().skip(1).any(|entry| {
                                    entry.in_bounds && entry.absolute_range == Some(*range)
                                })
                            })
                    }));
            }
        }
        let iso = detect_jpeg_iso_21496_1(still, mpf.as_ref());
        // Secondary GainMap JPEG may carry its own APP1 XMP with hdrgm:Version when
        // the primary XMP only declares Container:Directory GainMap.
        if let Some(mpf_info) = &mpf {
            merge_secondary_gainmap_xmp(still, mpf_info, &mut xmp_info);
        }
        (mpf, iso, None)
    } else if crate::heif::is_heif_mime(mime) {
        let heif = detect_heif_hdr_gain_map(still);
        (None, None, heif)
    } else {
        (None, None, None)
    };

    let xmp = xmp_info.filter(|info| !info.is_empty());
    let has_gain_map = xmp.as_ref().is_some_and(|info| {
        info.directory_gainmap_length.is_some_and(|len| len > 0)
            || info.hdrgm_version.is_some()
            || !info.hdrgm_fields.is_empty()
            || info.apple_hdr_gain_map_version.is_some()
            || info.oplus_hdr_version.is_some()
    }) || iso_21496_1.is_some()
        || heif_gain_map.as_ref().is_some_and(|h| !h.is_empty());

    HdrGainMapSummary {
        container_mime: mime.to_owned(),
        has_gain_map,
        xmp,
        jpeg_mpf,
        iso_21496_1,
        heif_gain_map,
    }
}

/// Lightweight read-only HDR summary from bounded probe artifacts (XMP packet + optional
/// HEIF `meta` box bytes + optional JPEG header/MPF bytes) without reading the full file.
pub(crate) fn inspect_probe_hdr_summary(
    mime: &str,
    xmp_packet: Option<&[u8]>,
    heif_meta_bytes: Option<(u64, &[u8])>,
    jpeg_head_iso_urn: Option<String>,
) -> Option<HdrGainMapSummary> {
    let mut xmp_info = xmp_packet.and_then(parse_hdr_xmp);
    if let Some(packet) = xmp_packet {
        if let Ok(parsed) = crate::android::parse_xmp_with_vendor(packet) {
            if let Some(len) = parsed
                .items
                .iter()
                .find(|item| item.semantic.eq_ignore_ascii_case("GainMap"))
                .map(|item| item.length)
            {
                xmp_info
                    .get_or_insert_with(HdrGainMapXmpInfo::default)
                    .directory_gainmap_length = Some(len);
            }
        }
    }
    let iso = jpeg_head_iso_urn.map(|urn| Iso21496Info {
        urn,
        in_primary: true,
        in_secondary_image: false,
        minimum_version: None,
        writer_version: None,
        payload_ranges: Vec::new(),
    });
    let heif_gain_map = heif_meta_bytes.and_then(|(meta_start, meta_bytes)| {
        detect_heif_hdr_from_meta_slice(meta_start, meta_bytes)
    });
    let xmp = xmp_info.filter(|info| !info.is_empty());
    if xmp.is_none() && iso.is_none() && heif_gain_map.is_none() {
        return None;
    }
    let has_gain_map = xmp.as_ref().is_some_and(|info| {
        info.directory_gainmap_length.is_some_and(|len| len > 0)
            || info.hdrgm_version.is_some()
            || !info.hdrgm_fields.is_empty()
            || info.apple_hdr_gain_map_version.is_some()
            || info.oplus_hdr_version.is_some()
    }) || iso.is_some()
        || heif_gain_map.as_ref().is_some_and(|h| !h.is_empty());
    Some(HdrGainMapSummary {
        container_mime: mime.to_owned(),
        has_gain_map,
        xmp,
        jpeg_mpf: None,
        iso_21496_1: iso,
        heif_gain_map,
    })
}

/// Parse CIPA DC-007 APP2 `MPF\0` directory and verify entry bounds & SOI signatures.
pub fn parse_jpeg_mpf(still: &[u8], directory_gainmap_length: Option<u64>) -> Option<JpegMpfInfo> {
    let segments = jpeg_metadata_segments(still).ok()?;
    let mpf_seg = segments
        .into_iter()
        .find(|seg| seg.marker == 0xe2 && still[seg.payload.clone()].starts_with(b"MPF\0"))?;
    let segment_range =
        ByteRange::new(mpf_seg.range.start as u64, mpf_seg.range.end as u64).ok()?;
    let tiff_base = (mpf_seg.payload.start + 4) as u64;
    let tiff = &still[mpf_seg.payload.start + 4..mpf_seg.payload.end];
    parse_mpf_index(
        tiff,
        segment_range,
        tiff_base,
        still.len() as u64,
        Some(still),
        directory_gainmap_length,
    )
}

/// Decode just the bounded APP2 index. A probe cannot certify image entropy
/// or the exact EOI; completeNonoverlappingImages is null in that case.
pub(crate) fn parse_mpf_index(
    tiff: &[u8],
    segment_range: ByteRange,
    tiff_base: u64,
    still_len: u64,
    still: Option<&[u8]>,
    directory_gainmap_length: Option<u64>,
) -> Option<JpegMpfInfo> {
    let little_endian = match tiff.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return None,
    };
    let ifd = usize::try_from(read_u32(tiff, 4, little_endian)?).ok()?;
    let count = usize::from(read_u16(tiff, ifd, little_endian)?);
    if count > MAX_MPF_ENTRIES {
        return None;
    }

    let mut seen_entries = false;
    let mut version = None;
    let mut number_of_images = None;
    let mut entries = Vec::new();
    for i in 0..count {
        let entry_pos = ifd.checked_add(2 + i * 12)?;
        let tag = read_u16(tiff, entry_pos, little_endian)?;
        let field_type = read_u16(tiff, entry_pos + 2, little_endian)?;
        let field_count = read_u32(tiff, entry_pos + 4, little_endian)?;
        let value_or_offset = read_u32(tiff, entry_pos + 8, little_endian)?;
        match tag {
            MPF_VERSION_TAG if field_type == 7 && field_count == 4 => {
                if let Some(raw) = tiff.get(entry_pos + 8..entry_pos + 12) {
                    if raw.iter().all(|b| b.is_ascii_graphic()) {
                        version = Some(String::from_utf8_lossy(raw).into_owned());
                    }
                }
            }
            MPF_NUMBER_OF_IMAGES_TAG if field_type == 4 && field_count == 1 => {
                number_of_images = Some(value_or_offset);
            }
            MPF_ENTRY_TAG => {
                if seen_entries || field_type != 7 {
                    return None;
                }
                seen_entries = true;
                let len = usize::try_from(field_count).ok()?;
                let start = usize::try_from(value_or_offset).ok()?;
                if len == 0 || !len.is_multiple_of(16) || len / 16 > MAX_MPF_ENTRIES {
                    return None;
                }
                let end = start.checked_add(len)?;
                if end > tiff.len() {
                    return None;
                }
                for (idx, pos) in (start..end).step_by(16).enumerate() {
                    let attributes = read_u32(tiff, pos, little_endian)?;
                    let size = read_u32(tiff, pos + 4, little_endian)?;
                    let relative_offset = read_u32(tiff, pos + 8, little_endian)?;
                    // Historical writers sometimes leave the primary size at zero.
                    // Recover the primary range from its actual EOI; never infer a secondary.
                    let effective_size = if idx == 0 && size == 0 && relative_offset == 0 {
                        still
                            .and_then(|bytes| liblivephoto_format::jpeg_image_end(bytes, 0).ok())
                            .map_or(0, |end| end as u64)
                    } else {
                        u64::from(size)
                    };
                    let (absolute_range, in_bounds, starts_with_soi) = if effective_size == 0 {
                        (None, true, false)
                    } else {
                        let abs_start = if relative_offset == 0 {
                            0u64
                        } else {
                            tiff_base.checked_add(u64::from(relative_offset))?
                        };
                        let abs_end = abs_start.checked_add(effective_size)?;
                        let range = ByteRange::new(abs_start, abs_end).ok();
                        let ok_bounds = abs_end <= still_len;
                        let soi = ok_bounds
                            && still.and_then(|bytes| {
                                usize::try_from(abs_start)
                                    .ok()
                                    .and_then(|s| bytes.get(s..s + 2))
                            }) == Some(&[0xff, 0xd8]);
                        (range, ok_bounds, soi)
                    };
                    entries.push(JpegMpfEntry {
                        index: idx,
                        attributes,
                        size,
                        relative_offset,
                        absolute_range,
                        in_bounds,
                        starts_with_soi,
                    });
                }
            }
            _ => {}
        }
    }

    let entries_in_bounds = !entries.is_empty()
        && entries
            .iter()
            .all(|e| e.in_bounds && e.absolute_range.is_some());
    let secondary_images_start_with_soi = entries
        .iter()
        .filter(|e| e.index > 0 && e.size > 0)
        .all(|e| e.starts_with_soi);
    let mut ranges: Vec<_> = entries.iter().filter_map(|e| e.absolute_range).collect();
    ranges.sort_by_key(|r| r.lower_bound);
    let complete_nonoverlapping_images = still.map(|still| {
        entries_in_bounds
            && number_of_images == u32::try_from(entries.len()).ok()
            && entries.first().is_some_and(|e| e.relative_offset == 0)
            && entries.iter().skip(1).all(|e| e.relative_offset != 0)
            && ranges
                .windows(2)
                .all(|w| w[0].upper_bound <= w[1].lower_bound)
            && entries.iter().all(|e| {
                e.absolute_range.is_some_and(|r| {
                    let Some(image) = still.get(r.lower_bound as usize..r.upper_bound as usize)
                    else {
                        return false;
                    };
                    liblivephoto_format::jpeg_image_end(image, 0).ok() == Some(image.len())
                })
            })
    });
    let gainmap_directory_length_matches = directory_gainmap_length.map(|declared| {
        declared > 0
            && entries.iter().any(|e| {
                e.index > 0 && u64::from(e.size) == declared && e.in_bounds && e.starts_with_soi
            })
    });

    Some(JpegMpfInfo {
        segment_range,
        tiff_base,
        little_endian,
        version,
        number_of_images,
        entries,
        integrity: MpfIntegrityReport {
            entries_in_bounds,
            secondary_images_start_with_soi,
            complete_nonoverlapping_images,
            gainmap_directory_length_matches,
        },
    })
}

pub(crate) fn parse_hdr_xmp(packet: &[u8]) -> Option<HdrGainMapXmpInfo> {
    let text = std::str::from_utf8(packet).ok()?;
    let upper = text.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return None;
    }
    let mut reader = NsReader::from_str(text);
    reader.config_mut().trim_text(false);
    let mut info = HdrGainMapXmpInfo::default();
    let mut depth = 0usize;
    let mut events = 0usize;
    loop {
        let event = reader.read_event().ok()?;
        events += 1;
        if events > 100_000 {
            return None;
        }
        let started = matches!(&event, Event::Start(_));
        if started {
            depth += 1;
            if depth > 128 {
                return None;
            }
        } else if matches!(&event, Event::End(_)) {
            depth = depth.checked_sub(1)?;
        }
        match event {
            Event::Start(element) | Event::Empty(element) => {
                // Check element attributes on any element (typically rdf:Description).
                for attr in element.attributes().with_checks(true).flatten() {
                    let (ResolveResult::Bound(ns), local) =
                        reader.resolver().resolve_attribute(attr.key)
                    else {
                        continue;
                    };
                    let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0) else {
                        continue;
                    };
                    if val.len() > MAX_XMP_VALUE_LEN {
                        continue;
                    }
                    record_hdr_property(&mut info, ns.as_ref(), local.as_ref(), val.as_ref());
                }
                // Check element-form properties (e.g., <hdrgm:Version>1.0</hdrgm:Version>).
                if started {
                    let (ns_res, local_res) = reader.resolver().resolve_element(element.name());
                    if let ResolveResult::Bound(ns) = ns_res {
                        let ns_str = ns.as_ref().to_owned();
                        let local_str = local_res.as_ref().to_owned();
                        if is_hdr_namespace(&ns_str) {
                            if let Ok(raw_text) = reader.read_text(element.name()) {
                                depth = depth.saturating_sub(1);
                                let trimmed = raw_text.trim();
                                if !trimmed.is_empty() && trimmed.len() <= MAX_XMP_VALUE_LEN {
                                    record_hdr_property(&mut info, &ns_str, &local_str, trimmed);
                                }
                            }
                        }
                    }
                }
            }
            Event::DocType(_) => return None,
            Event::Eof => break,
            _ => {}
        }
    }
    (!info.is_empty()).then_some(info)
}

fn is_hdr_namespace(ns: &str) -> bool {
    matches!(
        ns,
        HDRGM_NAMESPACE
            | APPLE_HDRGM_NAMESPACE
            | "http://ns.oplus.com/photos/1.0/camera/"
            | "http://ns.oppo.com/photos/1.0/camera/"
            | "http://ns.oplus.com/photo/1.0/camera/"
            | "http://ns.oppo.com/photo/1.0/camera/"
    )
}

fn record_hdr_property(info: &mut HdrGainMapXmpInfo, ns: &str, local: &str, value: &str) {
    match ns {
        HDRGM_NAMESPACE => {
            if local == "Version" && info.hdrgm_version.is_none() {
                info.hdrgm_version = Some(value.to_owned());
            }
            if info.hdrgm_fields.len() < MAX_XMP_FIELDS {
                info.hdrgm_fields
                    .entry(local.to_owned())
                    .or_insert_with(|| value.to_owned());
            }
        }
        APPLE_HDRGM_NAMESPACE => match local {
            "HDRGainMapVersion" if info.apple_hdr_gain_map_version.is_none() => {
                info.apple_hdr_gain_map_version = Some(value.to_owned());
            }
            "HDRGainMapHeadroom" if info.apple_hdr_gain_map_headroom.is_none() => {
                info.apple_hdr_gain_map_headroom = Some(value.to_owned());
            }
            _ => {}
        },
        "http://ns.oplus.com/photos/1.0/camera/"
        | "http://ns.oppo.com/photos/1.0/camera/"
        | "http://ns.oplus.com/photo/1.0/camera/"
        | "http://ns.oppo.com/photo/1.0/camera/"
            if local == "hdrVersion" && info.oplus_hdr_version.is_none() =>
        {
            info.oplus_hdr_version = Some(value.to_owned());
        }
        _ => {}
    }
}

fn merge_secondary_gainmap_xmp(
    still: &[u8],
    mpf: &JpegMpfInfo,
    target: &mut Option<HdrGainMapXmpInfo>,
) {
    for entry in mpf
        .entries
        .iter()
        .filter(|e| e.index > 0 && e.starts_with_soi)
    {
        let Some(range) = entry.absolute_range else {
            continue;
        };
        let (Ok(start), Ok(end)) = (
            usize::try_from(range.lower_bound),
            usize::try_from(range.upper_bound),
        ) else {
            continue;
        };
        let Some(slice) = still.get(start..end) else {
            continue;
        };
        let Ok(Some(packet)) = crate::jpeg_write::read_xmp(slice) else {
            continue;
        };
        let Some(sec) = parse_hdr_xmp(packet) else {
            continue;
        };
        merge_hdr_xmp(target, sec);
    }
}

pub(crate) fn merge_hdr_xmp(target: &mut Option<HdrGainMapXmpInfo>, sec: HdrGainMapXmpInfo) {
    let dst = target.get_or_insert_with(HdrGainMapXmpInfo::default);
    if dst.hdrgm_version.is_none() {
        dst.hdrgm_version = sec.hdrgm_version;
    }
    for (k, v) in sec.hdrgm_fields {
        if dst.hdrgm_fields.len() < MAX_XMP_FIELDS {
            dst.hdrgm_fields.entry(k).or_insert(v);
        }
    }
    if dst.apple_hdr_gain_map_version.is_none() {
        dst.apple_hdr_gain_map_version = sec.apple_hdr_gain_map_version;
    }
    if dst.apple_hdr_gain_map_headroom.is_none() {
        dst.apple_hdr_gain_map_headroom = sec.apple_hdr_gain_map_headroom;
    }
    if dst.oplus_hdr_version.is_none() {
        dst.oplus_hdr_version = sec.oplus_hdr_version;
    }
}

pub(crate) fn match_iso_21496_1_prefix(payload: &[u8]) -> Option<(&'static str, usize)> {
    for urn in [ISO_21496_1_URN_TS, ISO_21496_1_URN] {
        let bytes = urn.as_bytes();
        if payload.len() > bytes.len()
            && &payload[..bytes.len()] == bytes
            && payload[bytes.len()] == 0
        {
            return Some((urn, bytes.len() + 1));
        }
    }
    None
}

/// Detect ISO 21496-1 APP2 URN segments in a JPEG primary image and any MPF secondary images.
pub fn detect_jpeg_iso_21496_1(still: &[u8], mpf: Option<&JpegMpfInfo>) -> Option<Iso21496Info> {
    let mut urn_found: Option<String> = None;
    let mut in_primary = false;
    let mut in_secondary = false;
    let mut minimum_version = None;
    let mut writer_version = None;
    let mut payload_ranges = Vec::new();

    let mut scan_image = |slice: &[u8], base_offset: u64, is_primary: bool| {
        let Ok(segs) = jpeg_metadata_segments(slice) else {
            return;
        };
        for seg in segs {
            if seg.marker != 0xe2 {
                continue;
            }
            let payload = &slice[seg.payload.clone()];
            let Some((urn, prefix_len)) = match_iso_21496_1_prefix(payload) else {
                continue;
            };
            if urn_found.is_none() {
                urn_found = Some(urn.to_owned());
            }
            if is_primary {
                in_primary = true;
            } else {
                in_secondary = true;
            }
            let body = &payload[prefix_len..];
            if minimum_version.is_none() && body.len() >= 4 {
                minimum_version = Some(u16::from_be_bytes([body[0], body[1]]));
                writer_version = Some(u16::from_be_bytes([body[2], body[3]]));
            }
            if let (Some(start), Some(end)) = (
                base_offset.checked_add(seg.payload.start as u64),
                base_offset.checked_add(seg.payload.end as u64),
            ) {
                if start < end {
                    if let Ok(range) = ByteRange::new(start, end) {
                        payload_ranges.push(range);
                    }
                }
            }
        }
    };

    scan_image(still, 0, true);
    if let Some(mpf_info) = mpf {
        for entry in mpf_info
            .entries
            .iter()
            .filter(|e| e.index > 0 && e.starts_with_soi)
        {
            let Some(range) = entry.absolute_range else {
                continue;
            };
            if let (Ok(s), Ok(e)) = (
                usize::try_from(range.lower_bound),
                usize::try_from(range.upper_bound),
            ) {
                if let Some(sub) = still.get(s..e) {
                    scan_image(sub, range.lower_bound, false);
                }
            }
        }
    }

    urn_found.map(|urn| Iso21496Info {
        urn,
        in_primary,
        in_secondary_image: in_secondary,
        minimum_version,
        writer_version,
        payload_ranges,
    })
}

/// Detect HEIF `tmap` derived items and Gain Map `auxC` auxiliary items from a HEIF buffer.
pub fn detect_heif_hdr_gain_map(still: &[u8]) -> Option<HeifHdrGainMapInfo> {
    let top = scan_top_level_boxes(still).ok()?;
    let meta = top
        .boxes
        .into_iter()
        .find(|b| b.kind.as_bytes() == b"meta")?;
    detect_heif_hdr_from_meta_with_file(still, &meta)
}

fn detect_heif_hdr_from_meta_slice(
    meta_start: u64,
    meta_bytes: &[u8],
) -> Option<HeifHdrGainMapInfo> {
    let header = liblivephoto_format::isobmff::BoxHeader {
        kind: FourCC::new(*b"meta"),
        box_start: 0,
        data_start: if meta_bytes.len() >= 16 && meta_bytes[..4] == [0, 0, 0, 1] {
            16
        } else {
            8
        },
        data_end: meta_bytes.len(),
        size: meta_bytes.len(),
    };
    let parsed = parse_meta_box(meta_bytes, &header).ok()?;
    extract_heif_hdr_info(meta_bytes, meta_start, &parsed, None)
}

fn detect_heif_hdr_from_meta_with_file(
    file: &[u8],
    meta: &liblivephoto_format::isobmff::BoxHeader,
) -> Option<HeifHdrGainMapInfo> {
    let parsed = parse_meta_box(file, meta).ok()?;
    extract_heif_hdr_info(file, 0, &parsed, Some(file.len() as u64))
}

fn is_gainmap_auxc_urn(urn: &str) -> bool {
    urn == APPLE_HEIF_GAINMAP_URN
        || urn == RED_HEIF_GAINMAP_URN
        || urn == ISO_21496_1_URN_TS
        || urn == ISO_21496_1_URN
        || urn.to_ascii_lowercase().contains("hdrgainmap")
}

fn parse_auxc_urn(payload: &[u8]) -> Option<String> {
    // FullBox: 4 bytes version+flags, followed by NUL-terminated UTF-8 aux_type URN.
    let body = payload.get(4..)?;
    let nul = body.iter().position(|&b| b == 0).unwrap_or(body.len());
    let urn = std::str::from_utf8(&body[..nul]).ok()?.trim();
    (!urn.is_empty() && urn.len() <= 256).then(|| urn.to_owned())
}

fn item_extents(
    parsed: &liblivephoto_format::isobmff::ParsedMeta,
    meta_start: u64,
    item_id: u32,
    file_len: Option<u64>,
) -> Vec<ByteRange> {
    let Some(entry) = parsed.iloc.entries.iter().find(|e| e.item_id == item_id) else {
        return Vec::new();
    };
    if entry.data_reference_index != 0 {
        return Vec::new();
    }
    let base = match entry.construction_method {
        0 => 0u64,
        1 => match parsed.idat.as_ref() {
            Some(idat) => meta_start.saturating_add(idat.data_start as u64),
            None => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for ext in &entry.extents {
        if ext.length == 0 {
            continue;
        }
        let Ok(rel) = entry.resolved_extent_offset(ext) else {
            continue;
        };
        let Some(start) = base.checked_add(rel) else {
            continue;
        };
        let Some(end) = start.checked_add(ext.length) else {
            continue;
        };
        let limit = if entry.construction_method == 1 {
            parsed
                .idat
                .as_ref()
                .and_then(|idat| meta_start.checked_add(idat.data_end as u64))
        } else {
            file_len
        };
        if limit.is_some_and(|limit| end > limit) {
            continue;
        }
        if let Ok(range) = ByteRange::new(start, end) {
            out.push(range);
        }
    }
    out
}

fn extract_heif_hdr_info(
    meta_backing: &[u8],
    meta_start: u64,
    parsed: &liblivephoto_format::isobmff::ParsedMeta,
    file_len: Option<u64>,
) -> Option<HeifHdrGainMapInfo> {
    let mut info = HeifHdrGainMapInfo::default();

    // 1. Detect `tmap` derived image items in `iinf` + their `dimg` references in `iref`.
    for item in &parsed.iinf.entries {
        if item.item_type == Some(FourCC::new(*b"tmap")) {
            let mut refs = Vec::new();
            if let Some(iref) = &parsed.iref {
                for r in &iref.entries {
                    if r.kind.as_bytes() == b"dimg" && r.from_item_id == item.item_id {
                        refs.extend_from_slice(&r.to_item_ids);
                    }
                }
            }
            let extents = item_extents(parsed, meta_start, item.item_id, file_len);
            info.tmap_items.push(HeifTmapItem {
                item_id: item.item_id,
                referenced_item_ids: refs,
                extents,
            });
        }
    }

    // 2. Detect `auxC` properties in `ipco` whose URN indicates a Gain Map.
    let mut gainmap_auxc_props: BTreeMap<u32, String> = BTreeMap::new();
    for prop in &parsed.properties {
        let Ok(boxes) = parse_boxes(meta_backing, prop.box_range.clone()) else {
            continue;
        };
        let Some(b) = boxes.into_iter().next() else {
            continue;
        };
        if b.kind.as_bytes() == b"auxC" {
            if let Some(urn) = parse_auxc_urn(&meta_backing[b.payload_range()]) {
                if is_gainmap_auxc_urn(&urn) {
                    gainmap_auxc_props.insert(prop.index, urn);
                }
            }
        }
    }
    if !gainmap_auxc_props.is_empty() {
        for assoc_entry in &parsed.ipma.entries {
            for assoc in &assoc_entry.associations {
                if let Some(urn) = gainmap_auxc_props.get(&u32::from(assoc.property_index)) {
                    let mut aux_targets = Vec::new();
                    if let Some(iref) = &parsed.iref {
                        for r in &iref.entries {
                            if r.kind.as_bytes() == b"auxl" && r.from_item_id == assoc_entry.item_id
                            {
                                aux_targets.extend_from_slice(&r.to_item_ids);
                            }
                        }
                    }
                    let extents = item_extents(parsed, meta_start, assoc_entry.item_id, file_len);
                    info.gain_map_aux_items.push(HeifGainMapAuxItem {
                        item_id: assoc_entry.item_id,
                        aux_type_urn: urn.clone(),
                        aux_target_item_ids: aux_targets,
                        extents,
                    });
                }
            }
        }
    }

    (!info.is_empty()).then_some(info)
}

fn read_u16(data: &[u8], offset: usize, le: bool) -> Option<u16> {
    let raw: [u8; 2] = data.get(offset..offset + 2)?.try_into().ok()?;
    Some(if le {
        u16::from_le_bytes(raw)
    } else {
        u16::from_be_bytes(raw)
    })
}

fn read_u32(data: &[u8], offset: usize, le: bool) -> Option<u32> {
    let raw: [u8; 4] = data.get(offset..offset + 4)?.try_into().ok()?;
    Some(if le {
        u32::from_le_bytes(raw)
    } else {
        u32::from_be_bytes(raw)
    })
}

/// Detect ISO 21496-1 URN prefix in a single JPEG APP2 payload (used by streaming probe).
pub(crate) fn jpeg_app2_iso_21496_1_urn(payload: &[u8]) -> Option<String> {
    match_iso_21496_1_prefix(payload).map(|(urn, _)| urn.to_owned())
}

/// Validate a JPEG's MPF index and the exact physical XMP GainMap ranges.
/// MPF is optional, but if present it must describe complete JPEGs before video.
pub(crate) fn validate_jpeg_hdr(still: &[u8]) -> Result<Option<JpegMpfInfo>, Error> {
    validate_jpeg_hdr_for_write(still, false)
}

// Some ColorOS 16 originals have a stale primary MPEntry size, and some libuhdr
// files have non-tight secondary sizes; physical SOI..EOI ranges are resolved in
// parse_mpf_index. Complete, non-overlapping JPEG ranges are still required here.
fn validate_jpeg_hdr_for_write(
    still: &[u8],
    allow_primary_size_repair: bool,
) -> Result<Option<JpegMpfInfo>, Error> {
    let segments = jpeg_metadata_segments(still).map_err(|_| Error::InvalidStill)?;
    let mpf_count = segments
        .iter()
        .filter(|seg| seg.marker == 0xe2 && still[seg.payload.clone()].starts_with(b"MPF\0"))
        .count();
    let mpf = if mpf_count == 0 {
        None
    } else {
        if mpf_count != 1 {
            return Err(Error::InvalidStill);
        }
        let info = parse_jpeg_mpf(still, None).ok_or(Error::InvalidStill)?;
        let info = if info.integrity.complete_nonoverlapping_images == Some(true) {
            info
        } else if allow_primary_size_repair {
            // Input-only write/strip normalization: returns physical SOI..EOI ranges
            // only for repairable non-tight directory sizes and rejects truncations.
            repairable_mpf_ranges(still, &info).ok_or(Error::InvalidStill)?
        } else {
            return Err(Error::InvalidStill);
        };
        Some(info)
    };
    for range in directory_gainmap_ranges(still, mpf.as_ref())? {
        let start = range.lower_bound as usize;
        let end = range.upper_bound as usize;
        let bytes = &still[start..end];
        if bytes.is_empty()
            || liblivephoto_format::jpeg_image_end(bytes, 0).ok() != Some(bytes.len())
            || mpf.as_ref().is_some_and(|index| {
                !index.entries.iter().skip(1).any(|entry| {
                    entry.absolute_range.is_some_and(|range| {
                        range.lower_bound == start as u64 && range.upper_bound == end as u64
                    })
                })
            })
        {
            return Err(Error::InvalidStill);
        }
    }
    Ok(mpf)
}

/// Resolve input-only non-tight MPF directory sizes to exact physical JPEG ranges.
///
/// Never heals truncation: a secondary `size` smaller than its physical JPEG span
/// (or missing SOI/EOI) returns `None`. Oversized secondary sizes (`size` includes
/// trailing bytes beyond EOI, as produced by Google libuhdr Ultra HDR) and the
/// historical undersized primary size are bounded by `jpeg_image_end` and must
/// still produce complete, mutually non-overlapping JPEGs starting at exact offsets.
fn repairable_mpf_ranges(still: &[u8], index: &JpegMpfInfo) -> Option<JpegMpfInfo> {
    let eoi = liblivephoto_format::jpeg_image_end(still, 0).ok()?;
    let primary = index.entries.first()?;
    if primary.relative_offset != 0
        || u64::from(primary.size) > eoi as u64
        || index.number_of_images != u32::try_from(index.entries.len()).ok()
    {
        return None;
    }
    let mut physical = Vec::with_capacity(index.entries.len());
    physical.push(ByteRange::new(0, eoi as u64).ok()?);
    for entry in index.entries.iter().skip(1) {
        if entry.relative_offset == 0 {
            return None;
        }
        let s_u64 = index
            .tiff_base
            .checked_add(u64::from(entry.relative_offset))?;
        let s = usize::try_from(s_u64).ok()?;
        if s < eoi || s >= still.len() {
            return None;
        }
        let phys_len = liblivephoto_format::jpeg_image_end(still.get(s..)?, 0).ok()?;
        // Oversize (`size >= phys_len`) only; an undersized `size` truncates the JPEG.
        if phys_len == 0 || u64::from(entry.size) < phys_len as u64 {
            return None;
        }
        physical.push(ByteRange::new(s as u64, (s + phys_len) as u64).ok()?);
    }
    if physical
        .windows(2)
        .any(|w| w[0].upper_bound > w[1].lower_bound)
    {
        return None;
    }
    let mut normalized = index.clone();
    for (entry, range) in normalized.entries.iter_mut().zip(physical) {
        entry.absolute_range = Some(range);
        entry.in_bounds = true;
        entry.starts_with_soi = true;
    }
    normalized.integrity.entries_in_bounds = true;
    normalized.integrity.secondary_images_start_with_soi =
        normalized.entries.iter().skip(1).all(|e| e.starts_with_soi);
    normalized.integrity.complete_nonoverlapping_images = Some(true);
    Some(normalized)
}

fn mpf_secondary_bytes<'a>(still: &'a [u8], mpf: Option<&JpegMpfInfo>) -> Vec<&'a [u8]> {
    mpf.into_iter()
        .flat_map(|index| index.entries.iter().skip(1))
        .filter_map(|entry| entry.absolute_range)
        .map(|range| &still[range.lower_bound as usize..range.upper_bound as usize])
        .collect()
}

fn iso_payloads<'a>(still: &'a [u8], mpf: Option<&JpegMpfInfo>) -> Vec<&'a [u8]> {
    detect_jpeg_iso_21496_1(still, mpf)
        .into_iter()
        .flat_map(|info| info.payload_ranges)
        .map(|range| &still[range.lower_bound as usize..range.upper_bound as usize])
        .collect()
}

/// Verify the actual preserved secondary JPEG and ISO payload bytes, not only
/// equal lengths or the presence of an HDR marker.
pub(crate) fn verify_jpeg_hdr_preserved(before: &[u8], after: &[u8]) -> Result<(), Error> {
    let source = validate_jpeg_hdr_for_write(before, true)?;
    let target = validate_jpeg_hdr(after)?;
    if source.is_some() && target.is_none()
        || mpf_secondary_bytes(before, source.as_ref())
            != mpf_secondary_bytes(after, target.as_ref())
        || iso_payloads(before, source.as_ref()) != iso_payloads(after, target.as_ref())
        || directory_gainmap_payloads(before, source.as_ref())?
            != directory_gainmap_payloads(after, target.as_ref())?
    {
        return Err(Error::MetadataMismatch("JPEG MPF / ISO gain map payload"));
    }
    let properties = |jpeg: &[u8]| {
        let exif_xmp = liblivephoto_format::jpeg_exif_tiff(jpeg)
            .ok()
            .flatten()
            .and_then(|tiff| liblivephoto_format::exif_xmp(&tiff).ok().flatten());
        let mut info = crate::jpeg_write::read_xmp(jpeg)
            .ok()
            .flatten()
            .or(exif_xmp.as_deref())
            .and_then(parse_hdr_xmp);
        if let Some(info) = &mut info {
            info.directory_gainmap_length = None;
        }
        info
    };
    if properties(before) != properties(after) {
        return Err(Error::MetadataMismatch("JPEG HDR XMP"));
    }
    Ok(())
}

fn directory_gainmap_payloads<'a>(
    still: &'a [u8],
    mpf: Option<&JpegMpfInfo>,
) -> Result<Vec<&'a [u8]>, Error> {
    Ok(directory_gainmap_ranges(still, mpf)?
        .into_iter()
        .map(|range| &still[range.lower_bound as usize..range.upper_bound as usize])
        .collect())
}

fn directory_gainmap_ranges(
    still: &[u8],
    mpf: Option<&JpegMpfInfo>,
) -> Result<Vec<ByteRange>, Error> {
    let exif = liblivephoto_format::jpeg_exif_tiff(still)
        .ok()
        .flatten()
        .and_then(|tiff| liblivephoto_format::exif_xmp(&tiff).ok().flatten());
    let Some(packet) = crate::jpeg_write::read_xmp(still)?.or(exif.as_deref()) else {
        return Ok(Vec::new());
    };
    let parsed = crate::android::parse_xmp_with_vendor(packet)?;
    let Some(last_gain) = parsed
        .items
        .iter()
        .rposition(|item| item.semantic.eq_ignore_ascii_case("GainMap"))
    else {
        return Ok(Vec::new());
    };
    let eoi = liblivephoto_format::jpeg_image_end(still, 0).map_err(|_| Error::InvalidStill)?;
    let padding = parsed.items.first().map_or(0, |item| item.padding);
    let padded = eoi
        .checked_add(usize::try_from(padding).map_err(|_| Error::InvalidStill)?)
        .ok_or(Error::InvalidStill)?;
    // Vendor padding may follow the auxiliary JPEG rather than precede it.
    // Resolve the placement using complete JPEG boundaries and exact MPF
    // entry ranges, not merely the total length of the still.
    let candidate = |mut start: usize| -> Option<Vec<ByteRange>> {
        let mut ranges = Vec::new();
        for item in parsed.items.iter().take(last_gain + 1).skip(1) {
            if item.semantic.eq_ignore_ascii_case("MotionPhoto") {
                return None;
            }
            let declared_end = start.checked_add(usize::try_from(item.length).ok()?)?;
            let span_ok = |end: usize| -> bool {
                let Some(bytes) = still.get(start..end) else {
                    return false;
                };
                if item.semantic.eq_ignore_ascii_case("GainMap") {
                    let range = ByteRange::new(start as u64, end as u64).ok();
                    !bytes.is_empty()
                        && liblivephoto_format::jpeg_image_end(bytes, 0).ok() == Some(bytes.len())
                        && range.is_some()
                        && mpf.as_ref().is_none_or(|index| {
                            index
                                .entries
                                .iter()
                                .skip(1)
                                .any(|entry| entry.absolute_range == range)
                        })
                } else {
                    true
                }
            };
            let end = if span_ok(declared_end) {
                declared_end
            } else {
                let physical_end = liblivephoto_format::jpeg_image_end(still, start)
                    .ok()
                    .filter(|&pe| pe > start && declared_end >= pe && span_ok(pe));
                physical_end?
            };
            if item.semantic.eq_ignore_ascii_case("GainMap") {
                ranges.push(ByteRange::new(start as u64, end as u64).ok()?);
            }
            start = end;
        }
        (!ranges.is_empty()).then_some(ranges)
    };
    match (candidate(eoi), candidate(padded)) {
        (Some(a), Some(b)) if a == b => Ok(a),
        (Some(a), None) | (None, Some(a)) => Ok(a),
        _ => Err(Error::InvalidStill),
    }
}

/// Validate HEIF HDR payloads, item associations and properties after the
/// XMP-only rewrite, including strip/demux (which do not produce a MotionPhoto).
pub(crate) fn verify_heif_hdr_preserved(before: &[u8], after: &[u8]) -> Result<(), Error> {
    let xmp_before = crate::heif_io::read_xmp(before)?;
    let xmp_after = crate::heif_io::read_xmp(after)?;
    if xmp_before.as_deref().and_then(parse_hdr_xmp) != xmp_after.as_deref().and_then(parse_hdr_xmp)
    {
        return Err(Error::MetadataMismatch("HEIF HDR XMP"));
    }
    let source = detect_heif_hdr_gain_map(before);
    let target = detect_heif_hdr_gain_map(after);
    match (source, target) {
        (None, None) => return Ok(()),
        (Some(source), Some(target)) => {
            let mut ids = Vec::new();
            let mut source_shape = source;
            let mut target_shape = target;
            for item in &mut source_shape.tmap_items {
                if item.extents.is_empty() {
                    return Err(Error::InvalidStill);
                }
                ids.push(item.item_id);
                ids.extend_from_slice(&item.referenced_item_ids);
                item.extents.clear();
            }
            for item in &mut source_shape.gain_map_aux_items {
                if item.extents.is_empty() {
                    return Err(Error::InvalidStill);
                }
                ids.push(item.item_id);
                ids.extend_from_slice(&item.aux_target_item_ids);
                item.extents.clear();
            }
            for item in &mut target_shape.tmap_items {
                item.extents.clear();
            }
            for item in &mut target_shape.gain_map_aux_items {
                item.extents.clear();
            }
            if source_shape != target_shape {
                return Err(Error::MetadataMismatch("HEIF HDR item relationships"));
            }
            // Also retain every non-primary-XMP item, including an auxiliary
            // XMP or a codec configuration referenced by a derived image.
            let source_items = crate::heif_io::items(before, 0)?;
            let target_items = crate::heif_io::items(after, 0)?;
            ids.extend(
                source_items
                    .iter()
                    .filter(|item| item.provenance.evidence != "HEIF primary XMP item")
                    .filter_map(|item| item.container_item_id),
            );
            ids.sort_unstable();
            ids.dedup();
            for id in ids {
                let original = source_items
                    .iter()
                    .find(|item| item.container_item_id == Some(id));
                let rewritten = target_items
                    .iter()
                    .find(|item| item.container_item_id == Some(id));
                match (original, rewritten) {
                    (Some(original), Some(rewritten)) => {
                        if original.vendor_role != rewritten.vendor_role
                            || original.extents.len() != rewritten.extents.len()
                            || original
                                .extents
                                .iter()
                                .zip(&rewritten.extents)
                                .any(|(a, b)| {
                                    before.get(a.lower_bound as usize..a.upper_bound as usize)
                                        != after.get(b.lower_bound as usize..b.upper_bound as usize)
                                })
                        {
                            return Err(Error::MetadataMismatch("HEIF HDR item payload"));
                        }
                    }
                    (None, None) => {} // A derived identity item can have no own data.
                    _ => return Err(Error::MetadataMismatch("HEIF HDR item extent")),
                }
            }
        }
        _ => return Err(Error::MetadataMismatch("HEIF HDR item declarations")),
    }
    fn iprp(data: &[u8]) -> Result<Option<&[u8]>, Error> {
        let top = scan_top_level_boxes(data).map_err(|_| Error::InvalidStill)?;
        let meta = top
            .boxes
            .iter()
            .find(|b| b.kind.as_bytes() == b"meta")
            .ok_or(Error::InvalidStill)?;
        let children = parse_boxes(data, meta.data_start + 4..meta.data_end)
            .map_err(|_| Error::InvalidStill)?;
        Ok(children
            .iter()
            .find(|b| b.kind.as_bytes() == b"iprp")
            .map(|b| &data[b.box_range()]))
    }
    if iprp(before)? != iprp(after)? {
        return Err(Error::MetadataMismatch("HEIF HDR item properties"));
    }
    Ok(())
}
