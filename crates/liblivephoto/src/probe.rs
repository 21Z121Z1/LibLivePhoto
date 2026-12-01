//! Lightweight streaming probe for Motion Photo recognition.
//!
//! This module answers "is this a Motion Photo and where are the primary
//! resources?" while reading only bounded header and trailer regions. It never
//! reads the complete movie payload or a full HEIF mdat.
//!
//! The probe deliberately mirrors the recognition thresholds of
//! MotionPhoto::parse: the still container signature, the XMP directory
//! arithmetic, strict/compatible vendor fallbacks and the derived byte ranges.
//! It is not a substitute for a full parse: it does not validate every nested
//! movie box, codec sample table or the JPEG entropy data.
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use liblivephoto_format::isobmff::{parse_meta_box, BoxHeader, ItemInfo, ParsedMeta};
use liblivephoto_format::FourCC;

use crate::android;
use crate::error::MotionPhotoError;
use crate::{
    AssetFormat, ByteRange, MediaTime, MotionPhotoReadError, ParseMode, PhysicalLayout,
    VendorDialect,
};

/// Maximum XMP bytes the Android/HEIF recognition contract scans.
const MAX_XMP_BYTES: usize = 4 * 1024 * 1024;
/// Adobe XMP JPEG APP1 namespace prefix.
const JPEG_XMP_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
/// Upper bounds on structural walks. Every limit fails closed.
const MAX_JPEG_SEGMENTS: usize = 4096;
const MAX_TOP_LEVEL_BOXES: usize = 4096;
const MAX_NORMALIZE_BOXES: usize = 512;
const MAX_SEF_RECORDS: usize = 4096;
const MAX_HONOR_RECORDS: usize = 128;
/// Largest ftyp payload read for brand inspection.
const MAX_FTYP_PAYLOAD: u64 = 4096;
/// Head window searched when a malformed JPEG forces the raw XMP fallback.
const MAX_JPEG_HEAD_PROBE: u64 = 64 * 1024;
/// LPEX text is normally adjacent to the XMP or in the file trailer.
const LPEX_NEEDLES: [&[u8]; 3] = [
    b"lpexLivePhotoExtension",
    b"LivePhotoExtension",
    b"pexLivePhotoExtension",
];

/// Memory and read budgets for a streaming probe. The whole-file budget is
/// checked against the Seek-derived file size; metadata buffers are bounded
/// separately so a malformed file cannot force a large allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeOptions {
    /// Strict and compatible mode follow the same recognition differences as
    /// MotionPhoto::parse.
    pub mode: ParseMode,
    /// Maximum accepted file size for a streaming probe.
    pub max_input_bytes: u64,
    /// Maximum XMP / HEIF meta bytes held in memory at one time.
    pub max_metadata_bytes: usize,
    /// Maximum trailer window used for vendor trailer detection.
    pub max_tail_bytes: usize,
}

impl ProbeOptions {
    pub fn compatible() -> Self {
        Self {
            mode: ParseMode::Compatible,
            max_input_bytes: 4 * 1024 * 1024 * 1024,
            max_metadata_bytes: 4 * 1024 * 1024,
            max_tail_bytes: 256 * 1024,
        }
    }
    pub fn strict() -> Self {
        Self {
            mode: ParseMode::Strict,
            ..Self::compatible()
        }
    }
}

impl Default for ProbeOptions {
    fn default() -> Self {
        Self::compatible()
    }
}

/// A bounded streaming recognition result. Byte-range fields are absolute
/// offsets in the probed file. bytes_read is the exact number of bytes the
/// probe pulled from the reader, for budget auditing by hosts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResult {
    pub is_motion_photo: bool,
    pub format: Option<AssetFormat>,
    pub dialect: Option<VendorDialect>,
    pub layout: Option<PhysicalLayout>,
    pub still_mime: Option<String>,
    pub movie_mime: Option<String>,
    pub still_range: Option<ByteRange>,
    pub video_range: Option<ByteRange>,
    pub presentation_time: Option<MediaTime>,
    /// The bounded XMP packet when one was read. It never exceeds
    /// ProbeOptions::max_metadata_bytes.
    pub xmp: Option<Vec<u8>>,
    /// Bounded read-only HDR / Gain Map / ISO 21496-1 / HEIF `tmap` summary.
    pub hdr_summary: Option<crate::HdrGainMapSummary>,
    pub file_size: u64,
    pub bytes_read: u64,
}

impl ProbeResult {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "isMotionPhoto": self.is_motion_photo,
            "format": self.format.map(|value| format!("{value:?}")),
            "dialect": self.dialect.map(|value| format!("{value:?}")),
            "layout": self.layout.map(|value| format!("{value:?}")),
            "stillMime": self.still_mime,
            "movieMime": self.movie_mime,
            "stillRange": self.still_range.map(|range| serde_json::json!({
                "start": range.lower_bound.to_string(),
                "end": range.upper_bound.to_string(),
            })),
            "videoRange": self.video_range.map(|range| serde_json::json!({
                "start": range.lower_bound.to_string(),
                "end": range.upper_bound.to_string(),
            })),
            "presentationTime": self.presentation_time.map(|time| serde_json::json!({
                "value": time.value.to_string(),
                "timescale": time.timescale,
            })),
            "hdrSummary": self.hdr_summary.as_ref().map(|hdr| hdr.json()),
            "fileSize": self.file_size.to_string(),
            "bytesRead": self.bytes_read.to_string(),
        })
    }
}

/// Probe a single-file Motion Photo from any Read + Seek source.
pub fn probe_reader<R: Read + Seek>(
    reader: &mut R,
    options: ProbeOptions,
) -> Result<ProbeResult, MotionPhotoReadError> {
    let mut budget = BudgetReader::new(reader, options)?;
    let mut result = probe_inner(&mut budget, options)?;
    result.file_size = budget.file_size();
    result.bytes_read = budget.bytes_read();
    Ok(result)
}

/// Probe a local file. The file is opened and read through the same bounded
/// path as probe_reader.
pub fn probe_path(
    path: impl AsRef<Path>,
    options: ProbeOptions,
) -> Result<ProbeResult, MotionPhotoReadError> {
    let mut file = std::fs::File::open(path)?;
    probe_reader(&mut file, options)
}

fn input_limit() -> MotionPhotoReadError {
    MotionPhotoReadError::InputLimit
}

fn parse_error(error: MotionPhotoError) -> MotionPhotoReadError {
    MotionPhotoReadError::Parse(error)
}

fn invalid_range() -> MotionPhotoReadError {
    MotionPhotoReadError::InvalidInputRange
}

fn checked_range(start: u64, end: u64) -> Result<ByteRange, MotionPhotoReadError> {
    ByteRange::new(start, end).map_err(parse_error)
}

fn media_time_us(value: i64) -> MediaTime {
    MediaTime {
        value,
        timescale: 1_000_000,
    }
}

fn blank_result() -> ProbeResult {
    ProbeResult {
        is_motion_photo: false,
        format: None,
        dialect: None,
        layout: None,
        still_mime: None,
        movie_mime: None,
        still_range: None,
        video_range: None,
        presentation_time: None,
        xmp: None,
        hdr_summary: None,
        file_size: 0,
        bytes_read: 0,
    }
}

/// All reads performed by the probe go through this wrapper. It tracks the
/// exact byte count for host budget auditing and enforces the per-buffer and
/// tail-window caps.
struct BudgetReader<'r, R: Read + Seek> {
    reader: &'r mut R,
    file_size: u64,
    bytes_read: u64,
    /// Sorted, merged half-open byte ranges already counted in bytes_read.
    counted: Vec<(u64, u64)>,
    max_metadata_bytes: usize,
    max_tail_bytes: usize,
}

impl<'r, R: Read + Seek> BudgetReader<'r, R> {
    fn new(reader: &'r mut R, options: ProbeOptions) -> Result<Self, MotionPhotoReadError> {
        reader.seek(SeekFrom::Start(0))?;
        let file_size = reader.seek(SeekFrom::End(0))?;
        if file_size > options.max_input_bytes {
            return Err(input_limit());
        }
        Ok(Self {
            reader,
            file_size,
            bytes_read: 0,
            counted: Vec::new(),
            max_metadata_bytes: options.max_metadata_bytes,
            max_tail_bytes: options.max_tail_bytes,
        })
    }

    fn file_size(&self) -> u64 {
        self.file_size
    }

    fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    fn read_at(&mut self, offset: u64, length: usize) -> Result<Vec<u8>, MotionPhotoReadError> {
        if length > self.max_metadata_bytes {
            return Err(input_limit());
        }
        let end = offset
            .checked_add(length as u64)
            .ok_or_else(invalid_range)?;
        if end > self.file_size {
            return Err(invalid_range());
        }
        let mut buffer = vec![0u8; length];
        if length > 0 {
            self.reader.seek(SeekFrom::Start(offset))?;
            self.reader.read_exact(&mut buffer)?;
            self.count_distinct(offset, offset + length as u64);
        }
        Ok(buffer)
    }

    /// Count only bytes that were not already pulled from the reader. The probe
    /// re-reads small headers and trailer windows on purpose; counting distinct
    /// file bytes keeps bytes_read a stable whole-file budget that can never
    /// exceed file_size.
    fn count_distinct(&mut self, start: u64, end: u64) {
        if start >= end {
            return;
        }
        let mut added = end - start;
        for (low, high) in &self.counted {
            let overlap_start = start.max(*low);
            let overlap_end = end.min(*high);
            if overlap_start < overlap_end {
                added -= overlap_end - overlap_start;
            }
        }
        self.counted.push((start, end));
        self.counted.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(self.counted.len());
        for (low, high) in self.counted.drain(..) {
            if let Some(last) = merged.last_mut() {
                if low <= last.1 {
                    last.1 = last.1.max(high);
                    continue;
                }
            }
            merged.push((low, high));
        }
        self.counted = merged;
        self.bytes_read += added;
    }

    fn read_tail(&mut self, wanted: u64) -> Result<(u64, Vec<u8>), MotionPhotoReadError> {
        let cap = (self.max_tail_bytes.min(self.max_metadata_bytes)) as u64;
        let length = wanted.min(cap).min(self.file_size);
        let start = self.file_size - length;
        Ok((start, self.read_at(start, length as usize)?))
    }
}

fn probe_inner<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    options: ProbeOptions,
) -> Result<ProbeResult, MotionPhotoReadError> {
    let file_size = budget.file_size();
    if file_size < 16 {
        return Err(parse_error(MotionPhotoError::FileTooSmall));
    }
    let head = budget.read_at(0, 12)?;
    if head.starts_with(&[0xFF, 0xD8]) {
        let mut result = probe_jpeg(budget, options)?;
        let limit = result
            .still_range
            .map_or(file_size, |range| range.upper_bound);
        result.hdr_summary = inspect_jpeg_probe(budget, limit, result.hdr_summary)?;
        Ok(result)
    } else if head.get(4..8) == Some(b"ftyp") {
        probe_bmff(budget, options)
    } else {
        Ok(blank_result())
    }
}

// ---------------------------------------------------------------------------
// Generic structural helpers
// ---------------------------------------------------------------------------

fn printable_fourcc(kind: &[u8]) -> bool {
    kind.len() == 4 && kind.iter().all(|byte| (0x20..=0x7e).contains(byte))
}

fn u32_be(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn u16_le(bytes: [u8; 2]) -> u16 {
    u16::from_le_bytes(bytes)
}

fn u64_be(bytes: &[u8]) -> u64 {
    u64::from_be_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}

/// Read one top-level box header inside offset..offset+available.
/// Returns (size, kind, header_size); None when the header is malformed,
/// matching motion_video::top_level_box_size.
fn read_box_header<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    offset: u64,
    available: u64,
) -> Result<Option<(u64, [u8; 4], u64)>, MotionPhotoReadError> {
    if available < 8 {
        return Ok(None);
    }
    let header = budget.read_at(offset, 8)?;
    let size32 = u32_be(&header);
    let kind: [u8; 4] = header[4..8].try_into().expect("four byte box kind");
    if !printable_fourcc(&kind) {
        return Ok(None);
    }
    let (size, header_size) = match size32 {
        0 => (available, 8u64),
        1 => {
            if available < 16 {
                return Ok(None);
            }
            let large = budget.read_at(offset + 8, 8)?;
            (u64_be(&large), 16u64)
        }
        value => (u64::from(value), 8u64),
    };
    if size < header_size || size > available {
        return Ok(None);
    }
    Ok(Some((size, kind, header_size)))
}

/// Scan a complete box sequence in start..end strictly, mirroring
/// motion_video::standalone_bmff_length. Only top-level box headers are read.
fn standalone_length<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    start: u64,
    end: u64,
) -> Result<Option<u64>, MotionPhotoReadError> {
    if start >= end {
        return Ok(None);
    }
    let mut offset = start;
    let mut saw_ftyp = false;
    let mut saw_moov = false;
    let mut saw_mdat = false;
    let mut boxes = 0usize;
    while offset < end {
        boxes += 1;
        if boxes > MAX_TOP_LEVEL_BOXES {
            return Err(input_limit());
        }
        let available = end - offset;
        let Some((size, kind, _header)) = read_box_header(budget, offset, available)? else {
            if saw_ftyp && saw_moov && saw_mdat {
                break;
            }
            return Ok(None);
        };
        if offset == start {
            if kind != *b"ftyp" {
                return Ok(None);
            }
            saw_ftyp = true;
        } else if kind == *b"ftyp" {
            if saw_moov && saw_mdat {
                break;
            }
            return Ok(None);
        }
        saw_moov |= kind == *b"moov";
        saw_mdat |= kind == *b"mdat";
        offset = offset
            .checked_add(size)
            .ok_or_else(|| parse_error(MotionPhotoError::ArithmeticOverflow))?;
    }
    if !(saw_ftyp && saw_moov && saw_mdat) {
        return Ok(None);
    }
    Ok(Some(offset - start))
}

/// Is there a complete standalone BMFF stream that consumes exactly start..end?
fn standalone_exact<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    start: u64,
    end: u64,
) -> Result<bool, MotionPhotoReadError> {
    Ok(matches!(
        standalone_length(budget, start, end)?,
        Some(length) if length == end - start
    ))
}

enum Normalized {
    /// The complete movie consumes this many bytes of the declared range.
    Exact(u64),
    /// The bounded header walk could not establish the exact movie length.
    Unverified,
}

/// Best-effort equivalent of normalize_embedded_video over a declared video
/// range. Only top-level box headers are read, so the walk is cheap even for a
/// multi-gigabyte mdat. An unverifiable layout keeps the declared range instead
/// of failing: the streaming probe only promises signature-level recognition.
fn normalize_primary<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    start: u64,
    end: u64,
) -> Result<Normalized, MotionPhotoReadError> {
    if start >= end {
        return Ok(Normalized::Unverified);
    }
    let mut offset = start;
    let mut saw_ftyp = false;
    let mut saw_moov = false;
    let mut saw_mdat = false;
    let mut boxes = 0usize;
    while offset < end {
        boxes += 1;
        if boxes > MAX_NORMALIZE_BOXES {
            return Ok(Normalized::Unverified);
        }
        let available = end - offset;
        match read_box_header(budget, offset, available)? {
            Some((size, kind, _header)) => {
                if offset == start {
                    if kind != *b"ftyp" {
                        return Ok(Normalized::Unverified);
                    }
                    saw_ftyp = true;
                } else if kind == *b"ftyp" {
                    if saw_moov && saw_mdat {
                        break;
                    }
                    return Ok(Normalized::Unverified);
                }
                saw_moov |= kind == *b"moov";
                saw_mdat |= kind == *b"mdat";
                offset = offset
                    .checked_add(size)
                    .ok_or_else(|| parse_error(MotionPhotoError::ArithmeticOverflow))?;
            }
            None => {
                if saw_ftyp && saw_moov && saw_mdat {
                    break;
                }
                return Ok(Normalized::Unverified);
            }
        }
    }
    if !(saw_ftyp && saw_moov && saw_mdat) {
        return Ok(Normalized::Unverified);
    }
    Ok(Normalized::Exact(offset - start))
}

/// Validate a movie start exactly like scanner::is_ftyp_box_start but with the
/// real remaining region length instead of a bounded buffer length.
fn ftyp_start_ok<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    start: u64,
    available: u64,
) -> Result<bool, MotionPhotoReadError> {
    if available < 16
        || start
            .checked_add(16)
            .is_none_or(|end| end > budget.file_size())
    {
        return Ok(false);
    }
    let length = available.min(32) as usize;
    let buffer = budget.read_at(start, length)?;
    if buffer.get(4..8) != Some(b"ftyp") {
        return Ok(false);
    }
    let size32 = u32_be(&buffer);
    let brand_start = if size32 == 1 {
        if available < 24 || buffer.len() < 24 {
            return Ok(false);
        }
        let large = u64_be(&buffer[8..16]);
        if large < 24 || large > available {
            return Ok(false);
        }
        16
    } else {
        if size32 < 16 || u64::from(size32) > available {
            return Ok(false);
        }
        8
    };
    Ok(buffer
        .get(brand_start..brand_start + 4)
        .is_some_and(|brand| brand.iter().all(|byte| (0x20..=0x7e).contains(byte))))
}

/// motion_video::container_mime equivalent for a declared movie range.
fn movie_mime<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    start: u64,
    end: u64,
) -> Result<&'static str, MotionPhotoReadError> {
    if start >= end {
        return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
    }
    let Some((size, kind, header)) = read_box_header(budget, start, end - start)? else {
        return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
    };
    if kind != *b"ftyp" {
        return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
    }
    let payload = size - header;
    if payload < 8 || (payload - 8) % 4 != 0 {
        return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
    }
    let brand = budget.read_at(start + header, 4)?;
    Ok(if brand.as_slice() == b"qt  " {
        "video/quicktime"
    } else {
        "video/mp4"
    })
}

// ---------------------------------------------------------------------------
// Shared final assembly
// ---------------------------------------------------------------------------

struct MotionInfo {
    format: AssetFormat,
    dialect: VendorDialect,
    layout: PhysicalLayout,
    still_mime: &'static str,
    still_range: ByteRange,
    video_range: ByteRange,
    presentation: Option<MediaTime>,
}

fn finish(info: MotionInfo, movie_mime: &'static str, xmp: Option<Vec<u8>>) -> ProbeResult {
    ProbeResult {
        is_motion_photo: true,
        format: Some(info.format),
        dialect: Some(info.dialect),
        layout: Some(info.layout),
        still_mime: Some(info.still_mime.to_owned()),
        movie_mime: Some(movie_mime.to_owned()),
        still_range: Some(info.still_range),
        video_range: Some(info.video_range),
        presentation_time: info.presentation,
        xmp,
        hdr_summary: None,
        file_size: 0,
        bytes_read: 0,
    }
}

fn still_mime_from_ftyp(ftyp_payload: &[u8]) -> Option<&'static str> {
    if ftyp_payload.len() < 8 || !(ftyp_payload.len() - 8).is_multiple_of(4) {
        return None;
    }
    let major = &ftyp_payload[..4];
    let is_avif = |brand: &[u8]| matches!(brand, b"avif" | b"avis");
    let avif = is_avif(major)
        || ftyp_payload[8..]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|brand| is_avif(brand));
    let heif = |brand: &[u8]| {
        matches!(
            brand,
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1" | b"avif" | b"avis"
        )
    };
    let compatible = ftyp_payload[8..]
        .as_chunks::<4>()
        .0
        .iter()
        .any(|brand| heif(brand));
    if !heif(major) && !compatible {
        return None;
    }
    Some(if avif { "image/avif" } else { "image/heic" })
}

// ---------------------------------------------------------------------------
// JPEG path
// ---------------------------------------------------------------------------

struct JpegHead {
    xmp: Option<Vec<u8>>,
    iso_21496_1_urn: Option<String>,
    eoi_end: Option<u64>,
    #[allow(dead_code)]
    sos_end: u64,
}

fn find_bytes(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    if needle.is_empty() || start > haystack.len() {
        return None;
    }
    haystack[start..]
        .windows(needle.len())
        .position(|window| window == needle)
        .and_then(|relative| start.checked_add(relative))
}

/// Raw XMP fallback used by android::extract_xmp when the JPEG segment walk
/// fails. Only the bounded head window is scanned.
fn raw_xmp_scan<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
) -> Result<Option<Vec<u8>>, MotionPhotoReadError> {
    let scan_cap = MAX_XMP_BYTES.min(budget.max_metadata_bytes) as u64;
    let window_len = scan_cap.min(budget.file_size());
    let window = budget.read_at(0, window_len as usize)?;
    let starts = [b"<x:xmpmeta".as_slice(), b"<xmpmeta".as_slice()]
        .into_iter()
        .filter_map(|needle| find_bytes(&window, needle, 0))
        .min();
    let Some(start) = starts else {
        return Ok(None);
    };
    let mut end = None;
    for closing in [b"</x:xmpmeta>".as_slice(), b"</xmpmeta>".as_slice()] {
        if let Some(position) = find_bytes(&window, closing, start) {
            let candidate = position
                .checked_add(closing.len())
                .ok_or_else(|| parse_error(MotionPhotoError::ArithmeticOverflow))?;
            end = Some(end.map_or(candidate, |current: usize| current.min(candidate)));
        }
    }
    match end {
        Some(end) => Ok(Some(window[start..end].to_vec())),
        None if budget.file_size() > window_len => Err(input_limit()),
        None => Err(parse_error(MotionPhotoError::MalformedXmp)),
    }
}

/// Walk the JPEG marker segments up to SOS or EOI, keeping only the Adobe XMP
/// APP1 packet. This is the same region read by jpeg_write::read_xmp.
fn scan_jpeg_head<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
) -> Result<JpegHead, MotionPhotoReadError> {
    let file_size = budget.file_size();
    let soi = budget.read_at(0, 2)?;
    if soi.as_slice() != [0xFF, 0xD8] {
        return Err(MotionPhotoReadError::InvalidStill);
    }
    let mut pos = 2u64;
    let mut xmp = None;
    let mut iso_21496_1_urn = None;
    let mut multiple_xmp = false;
    let mut scan_ok = true;
    let mut eoi_end = None;
    let mut sos_end = 0u64;
    let mut segments = 0usize;
    'segments: while pos < file_size {
        segments += 1;
        if segments > MAX_JPEG_SEGMENTS {
            scan_ok = false;
            break;
        }
        if budget.read_at(pos, 1)?[0] != 0xFF {
            scan_ok = false;
            break;
        }
        let mut cursor = pos + 1;
        let marker = loop {
            if cursor >= file_size {
                scan_ok = false;
                break 'segments;
            }
            let byte = budget.read_at(cursor, 1)?[0];
            if byte == 0xFF {
                cursor += 1;
                continue;
            }
            break byte;
        };
        cursor += 1;
        match marker {
            0xD9 => {
                eoi_end = Some(cursor);
                break;
            }
            0xD8 => {
                scan_ok = false;
                break;
            }
            0x01 | 0xD0..=0xD7 => {
                pos = cursor;
                continue;
            }
            _ => {}
        }
        if cursor + 2 > file_size {
            scan_ok = false;
            break;
        }
        let length_bytes = budget.read_at(cursor, 2)?;
        let length = usize::from(u16::from_be_bytes([length_bytes[0], length_bytes[1]]));
        if length < 2 {
            scan_ok = false;
            break;
        }
        let payload_start = cursor + 2;
        let segment_end = cursor
            .checked_add(length as u64)
            .ok_or_else(invalid_range)?;
        if segment_end > file_size {
            scan_ok = false;
            break;
        }
        if marker == 0xE1 && length > 2 {
            let payload_length = length - 2;
            let prefix_length = payload_length.min(JPEG_XMP_PREFIX.len() + 4);
            let prefix = budget.read_at(payload_start, prefix_length)?;
            if prefix.starts_with(JPEG_XMP_PREFIX) {
                let packet_length = payload_length - JPEG_XMP_PREFIX.len();
                if packet_length > budget.max_metadata_bytes.min(MAX_XMP_BYTES) {
                    return Err(input_limit());
                }
                if xmp.is_some() {
                    multiple_xmp = true;
                } else {
                    let packet = budget
                        .read_at(payload_start + JPEG_XMP_PREFIX.len() as u64, packet_length)?;
                    xmp = Some(packet);
                }
            }
        } else if marker == 0xE2 && length > 2 && iso_21496_1_urn.is_none() {
            let payload_length = length - 2;
            let peek = payload_length.min(40);
            let prefix = budget.read_at(payload_start, peek)?;
            iso_21496_1_urn = crate::hdr::jpeg_app2_iso_21496_1_urn(&prefix);
        }
        pos = segment_end;
        if marker == 0xDA {
            sos_end = pos;
            break;
        }
    }
    if (scan_ok || eoi_end.is_some()) && !multiple_xmp {
        // The segment walk succeeded (or ended at EOI): jpeg_write::read_xmp
        // returns its selected packet directly.
    } else {
        xmp = raw_xmp_scan(budget)?;
    }
    Ok(JpegHead {
        xmp,
        iso_21496_1_urn,
        eoi_end,
        sos_end,
    })
}

/// Backward search for the EOI terminator immediately before a known boundary.
/// A valid JPEG entropy stream cannot contain FF D9, so the last occurrence is
/// the image terminator. Returns the exclusive end offset.
fn jpeg_end_before<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    limit: u64,
) -> Result<Option<u64>, MotionPhotoReadError> {
    if limit < 2 {
        return Ok(None);
    }
    let cap = budget.max_tail_bytes.min(budget.max_metadata_bytes) as u64;
    let window_length = limit.min(cap);
    let start = limit - window_length;
    let window = budget.read_at(start, window_length as usize)?;
    for index in (0..window.len().saturating_sub(1)).rev() {
        if window[index] == 0xFF && window[index + 1] == 0xD9 {
            return Ok(Some(start + index as u64 + 2));
        }
    }
    Ok(None)
}

fn probe_jpeg<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    options: ProbeOptions,
) -> Result<ProbeResult, MotionPhotoReadError> {
    let file_size = budget.file_size();
    let head = scan_jpeg_head(budget)?;
    let mode = effective_mode(options.mode);

    // Samsung SEF is evaluated before every other provider, exactly as in the
    // facade: malformed SEF directories fail the whole read.
    let sef = parse_sef(budget, true, None)?;
    let honor = inspect_honor(budget, &head)?;
    if let Some(honor) = &honor {
        if let Some(video) = honor.video {
            if mode == ParseMode::Strict {
                return Ok(blank_result());
            }
            if sef.is_some() {
                return Err(MotionPhotoReadError::AmbiguousRecovery);
            }
            return finish_honor(budget, honor, video, head.xmp.clone());
        }
    }

    // Compatible mode performs the OPPO vendor enrichment before the standard
    // Android provider. Olive (OpCamera/JXRS) trailers are JPEG-only.
    let mut lpex = None;
    if mode != ParseMode::Strict {
        lpex = find_lpex(budget, head.xmp.as_deref())?;
        if lpex.is_none() {
            if let Some(olive) = olive_info(budget, head.xmp.as_deref())? {
                let android_some = matches!(
                    android_from_jpeg(budget, head.xmp.as_deref(), file_size),
                    Ok(Some(_))
                );
                if !android_some {
                    return finish_olive(budget, head.xmp.clone(), olive);
                }
            }
        }
    }

    let android_result = android_from_jpeg(budget, head.xmp.as_deref(), file_size);
    let parsed = if mode == ParseMode::Strict {
        android_result
    } else {
        match android_result {
            Ok(Some(info)) => {
                let info = enrich_oplus(budget, info, lpex.as_ref())?;
                Ok(Some(info))
            }
            Ok(None) => match oppo_fallback(budget, head.xmp.as_deref(), lpex.as_ref())? {
                Some(info) => Ok(Some(info)),
                None => Ok(None),
            },
            Err(error) => match oppo_fallback(budget, head.xmp.as_deref(), lpex.as_ref())? {
                Some(info) => Ok(Some(info)),
                None => Err(error),
            },
        }
    };

    let parsed = match parsed {
        Ok(None) if mode != ParseMode::Strict && sef.is_none() => {
            match meizu_info(budget, head.xmp.as_deref())? {
                Some(info) => return finish_meizu(info, head.xmp.clone()),
                None => Ok(None),
            }
        }
        other => other,
    };

    let mut result = match parsed {
        Ok(Some(info)) => finish_android(
            budget,
            info,
            "image/jpeg",
            head.xmp.clone(),
            mode == ParseMode::Strict,
        )?,
        Ok(None) if sef.is_some() && mode != ParseMode::Strict => {
            finish_sef(budget, sef.as_ref().expect("checked SEF"), head.xmp.clone())?
        }
        Err(_) if sef.is_some() && mode != ParseMode::Strict => {
            finish_sef(budget, sef.as_ref().expect("checked SEF"), head.xmp.clone())?
        }
        Ok(None) => {
            let mut blank = blank_result();
            blank.hdr_summary = crate::hdr::inspect_probe_hdr_summary(
                "image/jpeg",
                head.xmp.as_deref(),
                None,
                head.iso_21496_1_urn.clone(),
            );
            return Ok(blank);
        }
        Err(error) => return Err(error),
    };
    apply_sef(&mut result, sef.as_ref())?;
    result.hdr_summary = crate::hdr::inspect_probe_hdr_summary(
        "image/jpeg",
        result.xmp.as_deref(),
        None,
        head.iso_21496_1_urn,
    );
    Ok(result)
}

fn apply_sef(result: &mut ProbeResult, sef: Option<&SefInfo>) -> Result<(), MotionPhotoReadError> {
    if let Some(sef) = sef {
        if result.video_range != Some(sef.motion) {
            return Err(MotionPhotoReadError::InvalidResource);
        }
        result.dialect = Some(VendorDialect::SamsungSef);
    }
    Ok(())
}

#[derive(Default)]
struct HdrJpegHeader {
    xmp: Option<Vec<u8>>,
    mpf: Option<(ByteRange, u64, Vec<u8>)>,
    iso: Option<crate::Iso21496Info>,
}

fn hdr_read<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    remaining: &mut usize,
    offset: u64,
    length: usize,
) -> Result<Option<Vec<u8>>, MotionPhotoReadError> {
    if length > *remaining {
        return Ok(None);
    }
    *remaining -= length;
    budget.read_at(offset, length).map(Some)
}

/// Walk only marker headers and selected metadata; never read image entropy.
fn scan_hdr_jpeg_header<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    remaining: &mut usize,
    start: u64,
    end: u64,
    primary: bool,
) -> Result<Option<HdrJpegHeader>, MotionPhotoReadError> {
    let mut header = HdrJpegHeader::default();
    if end.saturating_sub(start) < 2
        || hdr_read(budget, remaining, start, 2)?.as_deref() != Some(&[0xff, 0xd8])
    {
        return Ok(None);
    }
    let mut pos = start + 2;
    for _ in 0..MAX_JPEG_SEGMENTS {
        if pos + 2 > end {
            break;
        }
        let marker_start = pos;
        let Some(pair) = hdr_read(budget, remaining, pos, 2)? else {
            break;
        };
        if pair[0] != 0xff {
            break;
        }
        let mut marker = pair[1];
        pos += 2;
        while marker == 0xff && pos < end {
            let Some(byte) = hdr_read(budget, remaining, pos, 1)? else {
                return Ok(Some(header));
            };
            marker = byte[0];
            pos += 1;
        }
        if matches!(marker, 0xd8 | 0xd9 | 0xda) {
            break;
        }
        if matches!(marker, 0x01 | 0xd0..=0xd7) {
            continue;
        }
        if pos + 2 > end {
            break;
        }
        let Some(bytes) = hdr_read(budget, remaining, pos, 2)? else {
            break;
        };
        let len = usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
        let segment_end = pos.checked_add(len as u64).ok_or_else(invalid_range)?;
        if len < 2 || segment_end > end {
            break;
        }
        let payload_start = pos + 2;
        let payload_len = len - 2;
        if matches!(marker, 0xe1 | 0xe2) && payload_len > 0 {
            let Some(prefix) = hdr_read(budget, remaining, payload_start, payload_len.min(40))?
            else {
                break;
            };
            if marker == 0xe1 && prefix.starts_with(JPEG_XMP_PREFIX) && header.xmp.is_none() {
                header.xmp = hdr_read(
                    budget,
                    remaining,
                    payload_start + JPEG_XMP_PREFIX.len() as u64,
                    payload_len - JPEG_XMP_PREFIX.len(),
                )?;
            } else if primary
                && marker == 0xe2
                && prefix.starts_with(b"MPF\0")
                && header.mpf.is_none()
            {
                if let Some(tiff) = hdr_read(budget, remaining, payload_start + 4, payload_len - 4)?
                {
                    header.mpf = Some((
                        checked_range(marker_start, segment_end)?,
                        payload_start + 4,
                        tiff,
                    ));
                }
            } else if marker == 0xe2 {
                if let Some((urn, prefix_len)) = crate::hdr::match_iso_21496_1_prefix(&prefix) {
                    let body = &prefix[prefix_len..];
                    let iso = header.iso.get_or_insert_with(|| crate::Iso21496Info {
                        urn: urn.to_owned(),
                        in_primary: primary,
                        in_secondary_image: !primary,
                        minimum_version: None,
                        writer_version: None,
                        payload_ranges: Vec::new(),
                    });
                    if body.len() >= 4 && iso.minimum_version.is_none() {
                        iso.minimum_version = Some(u16::from_be_bytes([body[0], body[1]]));
                        iso.writer_version = Some(u16::from_be_bytes([body[2], body[3]]));
                    }
                    if payload_len > prefix_len {
                        iso.payload_ranges.push(checked_range(
                            payload_start + prefix_len as u64,
                            segment_end,
                        )?);
                    }
                }
            }
        }
        pos = segment_end;
    }
    Ok(Some(header))
}

fn inspect_jpeg_probe<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    limit: u64,
    existing: Option<crate::HdrGainMapSummary>,
) -> Result<Option<crate::HdrGainMapSummary>, MotionPhotoReadError> {
    let mut remaining = budget.max_metadata_bytes;
    let Some(head) = scan_hdr_jpeg_header(budget, &mut remaining, 0, limit, true)? else {
        return Ok(existing);
    };
    let mut summary = existing.unwrap_or_else(|| crate::HdrGainMapSummary {
        container_mime: "image/jpeg".into(),
        has_gain_map: false,
        xmp: None,
        jpeg_mpf: None,
        iso_21496_1: None,
        heif_gain_map: None,
    });
    if summary.xmp.is_none() {
        summary.xmp = head.xmp.as_deref().and_then(crate::hdr::parse_hdr_xmp);
    }
    if head.iso.is_some() {
        summary.iso_21496_1 = head.iso;
    }
    if let Some((range, base, tiff)) = head.mpf {
        let length = summary
            .xmp
            .as_ref()
            .and_then(|x| x.directory_gainmap_length);
        if let Some(mut mpf) = crate::hdr::parse_mpf_index(&tiff, range, base, limit, None, length)
        {
            for entry in &mut mpf.entries {
                if let Some(range) = entry.absolute_range.filter(|_| entry.in_bounds) {
                    if entry.index == 0 {
                        entry.starts_with_soi = true;
                        continue;
                    }
                    if let Some(secondary) = scan_hdr_jpeg_header(
                        budget,
                        &mut remaining,
                        range.lower_bound,
                        range.upper_bound,
                        false,
                    )? {
                        entry.starts_with_soi = true;
                        if let Some(xmp) =
                            secondary.xmp.as_deref().and_then(crate::hdr::parse_hdr_xmp)
                        {
                            crate::hdr::merge_hdr_xmp(&mut summary.xmp, xmp);
                        }
                        if let Some(secondary_iso) = secondary.iso {
                            if let Some(iso) = &mut summary.iso_21496_1 {
                                iso.in_secondary_image = true;
                                iso.payload_ranges.extend(secondary_iso.payload_ranges);
                            } else {
                                summary.iso_21496_1 = Some(secondary_iso);
                            }
                        }
                    }
                }
            }
            mpf.integrity.secondary_images_start_with_soi =
                mpf.entries.iter().skip(1).all(|e| e.starts_with_soi);
            // A streaming header walk cannot verify exact EOI/entropy or the
            // positional directory match, so leave the latter unverified.
            mpf.integrity.gainmap_directory_length_matches = None;
            summary.jpeg_mpf = Some(mpf);
        }
    }
    summary.has_gain_map |= summary.xmp.is_some() || summary.iso_21496_1.is_some();
    Ok((summary.has_gain_map || summary.jpeg_mpf.is_some()).then_some(summary))
}

// ---------------------------------------------------------------------------
// Android/XMP directory path shared by JPEG stills
// ---------------------------------------------------------------------------

struct AndroidInfo {
    kind: crate::MotionPhotoSourceKind,
    is_oppo: bool,
    still_range: ByteRange,
    video_range: ByteRange,
    presentation: Option<MediaTime>,
    /// JPEG-mime directory resolved through the HEIF mpvd contract.
    force_layout: Option<PhysicalLayout>,
}

/// Re-implementation of android::parse_android_motion_photo for a streaming
/// still whose XMP packet is already bounded.
fn android_from_jpeg<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    xmp: Option<&[u8]>,
    file_size: u64,
) -> Result<Option<AndroidInfo>, MotionPhotoReadError> {
    let Some(packet) = xmp else {
        return Ok(None);
    };
    let parsed = android::parse_xmp_with_vendor(packet).map_err(parse_error)?;
    if !parsed.motion_photo_enabled {
        return Ok(None);
    }
    let (kind, items) = if !parsed.items.is_empty() {
        if xmp_version(&parsed) != Some(1) {
            return Err(parse_error(MotionPhotoError::UnsupportedVersion(
                xmp_version(&parsed),
            )));
        }
        let kind = if crate::heif::is_heif_mime(&parsed.items[0].mime) {
            crate::MotionPhotoSourceKind::AndroidHeifMotionPhotoV1
        } else {
            crate::MotionPhotoSourceKind::AndroidMotionPhotoV1
        };
        (kind, parsed.items.clone())
    } else if let Some(offset) = parsed.legacy_micro_video_offset {
        if offset <= 0 {
            return Err(parse_error(MotionPhotoError::InvalidItemLength));
        }
        (
            crate::MotionPhotoSourceKind::LegacyMicroVideoV1b,
            vec![
                crate::model::MotionPhotoItem {
                    mime: "image/jpeg".into(),
                    semantic: "Primary".into(),
                    length: 0,
                    padding: 0,
                },
                crate::model::MotionPhotoItem {
                    mime: "video/mp4".into(),
                    semantic: "MotionPhoto".into(),
                    length: offset as u64,
                    padding: 0,
                },
            ],
        )
    } else {
        return Err(parse_error(MotionPhotoError::InvalidDirectory));
    };
    android::validate_directory(&items).map_err(parse_error)?;
    let presentation = match xmp_timestamp(&parsed) {
        Some(value) if value >= 0 => Some(media_time_us(value)),
        Some(_) => return Err(MotionPhotoReadError::InvalidPresentation),
        None => None,
    };
    if kind == crate::MotionPhotoSourceKind::AndroidHeifMotionPhotoV1 {
        // A HEIF item directory inside a JPEG source cannot resolve: the
        // reference implementation fails on the missing top-level boxes.
        return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
    }
    let (still_range, video_range) = derive_jpeg_ranges(&items, file_size)?;
    if !ftyp_start_ok(
        budget,
        video_range.lower_bound,
        video_range.upper_bound - video_range.lower_bound,
    )? {
        return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
    }
    Ok(Some(AndroidInfo {
        kind,
        is_oppo: false,
        still_range,
        video_range,
        presentation,
        force_layout: None,
    }))
}

/// Exact copy of android::derive_jpeg_style_ranges (private in android.rs).
fn derive_jpeg_ranges(
    items: &[crate::model::MotionPhotoItem],
    file_size: u64,
) -> Result<(ByteRange, ByteRange), MotionPhotoReadError> {
    let mut item_start = file_size;
    let mut primary_encoding_end = None;
    let mut video_start = None;
    let mut video_end = None;
    for index in (0..items.len()).rev() {
        let item = &items[index];
        let mut item_end = item_start;
        if index == 0 {
            let unpadded_end = item_start
                .checked_sub(item.padding)
                .ok_or_else(|| parse_error(MotionPhotoError::ArithmeticOverflow))?;
            item_start = 0;
            item_end = unpadded_end;
            primary_encoding_end = Some(item_end);
        } else {
            item_start = item_start
                .checked_sub(item.length)
                .ok_or_else(|| parse_error(MotionPhotoError::ArithmeticOverflow))?;
        }
        let is_video = item.semantic.eq_ignore_ascii_case("MotionPhoto");
        if is_video && item_start != item_end {
            video_start = Some(item_start);
            video_end = Some(item_end);
        }
    }
    let primary_encoding_end =
        primary_encoding_end.ok_or_else(|| parse_error(MotionPhotoError::InvalidByteRange))?;
    let video_start = video_start.ok_or_else(|| parse_error(MotionPhotoError::InvalidByteRange))?;
    let video_end = video_end.ok_or_else(|| parse_error(MotionPhotoError::InvalidByteRange))?;
    if primary_encoding_end > video_start || video_end != file_size {
        return Err(parse_error(MotionPhotoError::InvalidByteRange));
    }
    Ok((
        checked_range(0, video_start)?,
        checked_range(video_start, video_end)?,
    ))
}

/// Facade equivalent: android provider result -> physical ranges, layout,
/// format, dialect, presentation and strict diagnostics.
fn finish_android<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    mut info: AndroidInfo,
    still_mime: &'static str,
    xmp: Option<Vec<u8>>,
    strict: bool,
) -> Result<ProbeResult, MotionPhotoReadError> {
    let file_size = budget.file_size();
    let mut removed = false;
    match normalize_primary(
        budget,
        info.video_range.lower_bound,
        info.video_range.upper_bound,
    )? {
        Normalized::Exact(consumed) => {
            if consumed < info.video_range.length() {
                info.video_range = checked_range(
                    info.video_range.lower_bound,
                    info.video_range.lower_bound + consumed,
                )?;
                removed = true;
            }
        }
        Normalized::Unverified => {}
    }
    let opaque_suffix = info.video_range.upper_bound < file_size;
    if strict && (removed || opaque_suffix) {
        return Ok(blank_result());
    }
    let mime = movie_mime(
        budget,
        info.video_range.lower_bound,
        info.video_range.upper_bound,
    )?;
    let format = if info.kind == crate::MotionPhotoSourceKind::LegacyMicroVideoV1b {
        AssetFormat::LegacyMicroVideo
    } else {
        AssetFormat::AndroidMotionPhoto
    };
    let dialect = if info.is_oppo {
        VendorDialect::Oplus
    } else if format == AssetFormat::LegacyMicroVideo {
        VendorDialect::LegacyMicroVideo
    } else {
        VendorDialect::AndroidStandard
    };
    let layout = info
        .force_layout
        .unwrap_or(if crate::heif::is_heif_mime(still_mime) {
            PhysicalLayout::BmffVideoBox
        } else {
            PhysicalLayout::AppendedResources
        });
    let presentation = info.presentation;
    Ok(finish(
        MotionInfo {
            format,
            dialect,
            layout,
            still_mime,
            still_range: info.still_range,
            video_range: info.video_range,
            presentation,
        },
        mime,
        xmp,
    ))
}

fn finish_meizu(
    info: MeizuInfo,
    xmp: Option<Vec<u8>>,
) -> Result<ProbeResult, MotionPhotoReadError> {
    Ok(finish(
        MotionInfo {
            format: AssetFormat::Unspecified,
            dialect: VendorDialect::MeizuLegacy,
            layout: PhysicalLayout::AppendedResources,
            still_mime: "image/jpeg",
            still_range: checked_range(0, info.video_start)?,
            video_range: checked_range(info.video_start, info.end)?,
            presentation: Some(info.time),
        },
        "video/mp4",
        xmp,
    ))
}

// ---------------------------------------------------------------------------
// HEIF / AVIF path
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct TopBox {
    start: u64,
    header: u64,
    size: u64,
    kind: [u8; 4],
}

impl TopBox {
    fn end(self) -> u64 {
        self.start + self.size
    }
    fn payload_start(self) -> u64 {
        self.start + self.header
    }
    fn payload_len(self) -> u64 {
        self.size - self.header
    }
}

struct BmffTop {
    boxes: Vec<TopBox>,
}

fn scan_top_boxes<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
) -> Result<BmffTop, MotionPhotoReadError> {
    let file_size = budget.file_size();
    let mut offset = 0u64;
    let mut boxes = Vec::new();
    while offset < file_size {
        if boxes.len() >= MAX_TOP_LEVEL_BOXES {
            return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
        }
        let available = file_size - offset;
        let Some((size, kind, header)) = read_box_header(budget, offset, available)? else {
            return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
        };
        boxes.push(TopBox {
            start: offset,
            header,
            size,
            kind,
        });
        offset = offset
            .checked_add(size)
            .ok_or_else(|| parse_error(MotionPhotoError::ArithmeticOverflow))?;
    }
    Ok(BmffTop { boxes })
}

fn probe_bmff<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    options: ProbeOptions,
) -> Result<ProbeResult, MotionPhotoReadError> {
    let mode = effective_mode(options.mode);
    let top = scan_top_boxes(budget)?;
    let first = top
        .boxes
        .first()
        .copied()
        .ok_or(MotionPhotoReadError::InvalidStill)?;
    if first.kind != *b"ftyp" {
        return Ok(blank_result());
    }
    if first.payload_len() > MAX_FTYP_PAYLOAD {
        return Err(input_limit());
    }
    let ftyp_payload = budget.read_at(first.payload_start(), first.payload_len() as usize)?;
    let Some(still_mime) = still_mime_from_ftyp(&ftyp_payload) else {
        // Not a HEIF/AVIF still container; the reference reader cannot accept it
        // as a motion photo.
        return Ok(blank_result());
    };

    // Samsung SEF trailer is evaluated first.
    let mut sef = parse_sef(budget, false, Some(&top))?;
    if let Some(info) = sef.as_mut() {
        info.still_mime = still_mime;
    }

    let (xmp_result, meta_snapshot) = primary_xmp_with_meta(budget, &top);
    if matches!(xmp_result, Err(MotionPhotoReadError::InputLimit)) {
        return Err(input_limit());
    }
    let xmp_packet = match &xmp_result {
        Ok(packet) => packet.clone(),
        Err(_) => None,
    };
    let mut lpex = None;
    if mode != ParseMode::Strict {
        lpex = find_lpex(budget, xmp_packet.as_deref())?;
    }
    let android_result = match &xmp_result {
        Ok(Some(packet)) => android_from_heif(budget, packet, budget.file_size(), &top),
        Ok(None) => Ok(None),
        Err(_) => Err(parse_error(MotionPhotoError::MalformedXmp)),
    };
    let parsed = if mode == ParseMode::Strict {
        android_result
    } else {
        match android_result {
            Ok(Some(info)) => Ok(Some(enrich_oplus(budget, info, lpex.as_ref())?)),
            other => other,
        }
    };
    let meta_ref = meta_snapshot
        .as_ref()
        .map(|(start, bytes)| (*start, bytes.as_slice()));

    let mut result = match parsed {
        Ok(Some(info)) => finish_android(
            budget,
            info,
            still_mime,
            xmp_packet,
            mode == ParseMode::Strict,
        )?,
        Ok(None) if sef.is_some() && mode != ParseMode::Strict => finish_sef(
            budget,
            sef.as_ref().expect("checked SEF"),
            xmp_packet.clone(),
        )?,
        Err(_) if sef.is_some() && mode != ParseMode::Strict => {
            finish_sef(budget, sef.as_ref().expect("checked SEF"), xmp_packet)?
        }
        Ok(None) => {
            let mut blank = blank_result();
            blank.hdr_summary = crate::hdr::inspect_probe_hdr_summary(
                still_mime,
                xmp_packet.as_deref(),
                meta_ref,
                None,
            );
            return Ok(blank);
        }
        Err(error) if is_negative_recognition_error(&error) => return Ok(blank_result()),
        Err(error) => return Err(error),
    };
    apply_sef(&mut result, sef.as_ref())?;
    result.hdr_summary =
        crate::hdr::inspect_probe_hdr_summary(still_mime, result.xmp.as_deref(), meta_ref, None);
    Ok(result)
}

type MetaXmpPair = (
    Result<Option<Vec<u8>>, MotionPhotoReadError>,
    Option<(u64, Vec<u8>)>,
);

/// Read the primary XMP item of the single top-level meta box, exactly like
/// heif_io::read_xmp. Returns the bounded meta bytes alongside the XMP so
/// HDR/tmap/auxC probing requires zero additional I/O.
fn primary_xmp_with_meta<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    top: &BmffTop,
) -> MetaXmpPair {
    let metas: Vec<_> = top
        .boxes
        .iter()
        .filter(|current| current.kind == *b"meta")
        .copied()
        .collect();
    if metas.len() != 1 {
        return (Err(parse_error(MotionPhotoError::MalformedXmp)), None);
    }
    let meta = metas[0];
    if meta.size > budget.max_metadata_bytes as u64 {
        return (Err(input_limit()), None);
    }
    let meta_bytes = match budget.read_at(meta.start, meta.size as usize) {
        Ok(bytes) => bytes,
        Err(error) => return (Err(error), None),
    };
    let header = BoxHeader {
        kind: FourCC::new(*b"meta"),
        box_start: 0,
        data_start: meta.header as usize,
        data_end: meta.size as usize,
        size: meta.size as usize,
    };
    let parsed = match parse_meta_box(&meta_bytes, &header) {
        Ok(parsed) => parsed,
        Err(_) => return (Err(parse_error(MotionPhotoError::MalformedXmp)), None),
    };
    let xmp = read_meta_xmp(budget, meta.start, &meta_bytes, &parsed);
    (xmp, Some((meta.start, meta_bytes)))
}

fn item_is_xmp(meta_bytes: &[u8], item: &ItemInfo) -> bool {
    item.item_type == Some(FourCC::new(*b"mime"))
        && meta_bytes.get(item.box_range.clone()).is_some_and(|range| {
            range
                .windows(b"application/rdf+xml\0".len())
                .any(|window| window == b"application/rdf+xml\0")
        })
}

fn read_meta_xmp<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    meta_start: u64,
    meta_bytes: &[u8],
    parsed: &ParsedMeta,
) -> Result<Option<Vec<u8>>, MotionPhotoReadError> {
    let mut explicit = Vec::new();
    let mut unassociated = Vec::new();
    for item in &parsed.iinf.entries {
        if !item_is_xmp(meta_bytes, item) {
            continue;
        }
        let mut describes_any = false;
        let mut describes_primary = false;
        if let Some(iref) = &parsed.iref {
            for reference in iref.entries.iter().filter(|reference| {
                reference.kind.as_bytes() == b"cdsc" && reference.from_item_id == item.item_id
            }) {
                describes_any |= !reference.to_item_ids.is_empty();
                describes_primary |= reference.to_item_ids.contains(&parsed.primary_item_id);
            }
        }
        if describes_primary {
            explicit.push(item);
        } else if !describes_any {
            unassociated.push(item);
        }
    }
    let selected = match (explicit.as_slice(), unassociated.as_slice()) {
        ([item], _) | ([], [item]) => Some(*item),
        ([], []) => None,
        _ => return Err(parse_error(MotionPhotoError::MalformedXmp)),
    };
    let Some(item) = selected else {
        return Ok(None);
    };
    let entry = parsed
        .iloc
        .entries
        .iter()
        .find(|entry| entry.item_id == item.item_id)
        .ok_or_else(|| parse_error(MotionPhotoError::MalformedXmp))?;
    if entry.data_reference_index != 0 || entry.extents.is_empty() || entry.extents.len() > 4096 {
        return Err(parse_error(MotionPhotoError::MalformedXmp));
    }
    let (base, limit) = match entry.construction_method {
        0 => (0u64, budget.file_size()),
        1 => {
            let idat = parsed
                .idat
                .as_ref()
                .ok_or_else(|| parse_error(MotionPhotoError::MalformedXmp))?;
            (
                meta_start + idat.data_start as u64,
                meta_start + idat.data_end as u64,
            )
        }
        _ => return Err(parse_error(MotionPhotoError::MalformedXmp)),
    };
    let mut total = 0u64;
    let mut ranges = Vec::new();
    for extent in &entry.extents {
        let relative = entry
            .base_offset
            .checked_add(extent.offset)
            .ok_or_else(|| parse_error(MotionPhotoError::ArithmeticOverflow))?;
        let start = base
            .checked_add(relative)
            .ok_or_else(|| parse_error(MotionPhotoError::ArithmeticOverflow))?;
        let end = start
            .checked_add(extent.length)
            .filter(|end| *end <= limit)
            .ok_or_else(|| parse_error(MotionPhotoError::MalformedXmp))?;
        total = total
            .checked_add(extent.length)
            .filter(|total| *total <= MAX_XMP_BYTES as u64)
            .ok_or_else(input_limit)?;
        if total as usize > budget.max_metadata_bytes {
            return Err(input_limit());
        }
        ranges.push(start..end);
    }
    if total == 0 {
        return Ok(Some(Vec::new()));
    }
    let mut output = Vec::with_capacity(total as usize);
    for range in ranges {
        output.extend_from_slice(&budget.read_at(range.start, (range.end - range.start) as usize)?);
    }
    Ok(Some(output))
}

fn heif_ranges<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    top: &BmffTop,
    items: &[crate::model::MotionPhotoItem],
    file_size: u64,
) -> Result<(ByteRange, ByteRange), MotionPhotoReadError> {
    let primary = items
        .first()
        .ok_or_else(|| parse_error(MotionPhotoError::InvalidDirectory))?;
    let motion = items
        .last()
        .ok_or_else(|| parse_error(MotionPhotoError::InvalidDirectory))?;
    if !crate::heif::is_heif_mime(&primary.mime)
        || !motion.semantic.eq_ignore_ascii_case("MotionPhoto")
    {
        return Err(parse_error(MotionPhotoError::InvalidDirectory));
    }
    if !matches!(primary.padding, 8 | 16) {
        return Err(parse_error(MotionPhotoError::InvalidItemLength));
    }
    let mpvds: Vec<_> = top
        .boxes
        .iter()
        .filter(|current| current.kind == *b"mpvd")
        .copied()
        .collect();
    if mpvds.len() != 1 {
        return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
    }
    let mpvd = mpvds[0];
    // Motion Photo 1.0 forbids the generic zero-sized last-box encoding for
    // mpvd even though ISOBMFF permits it elsewhere.
    if budget.read_at(mpvd.start, 4)?.as_slice() == [0, 0, 0, 0] {
        return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
    }
    if primary.padding != mpvd.header {
        return Err(parse_error(MotionPhotoError::InvalidItemLength));
    }
    let payload_start = mpvd.payload_start();
    if payload_start >= mpvd.end() {
        return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
    }
    let declared_start = file_size
        .checked_sub(motion.length)
        .ok_or_else(|| parse_error(MotionPhotoError::InvalidByteRange))?;
    if declared_start != payload_start {
        return Err(parse_error(MotionPhotoError::InvalidByteRange));
    }
    Ok((
        checked_range(0, mpvd.start)?,
        checked_range(payload_start, mpvd.end())?,
    ))
}

fn android_from_heif<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    packet: &[u8],
    file_size: u64,
    top: &BmffTop,
) -> Result<Option<AndroidInfo>, MotionPhotoReadError> {
    let parsed = android::parse_xmp_with_vendor(packet).map_err(parse_error)?;
    if !parsed.motion_photo_enabled {
        return Ok(None);
    }
    let (kind, items) = if !parsed.items.is_empty() {
        if xmp_version(&parsed) != Some(1) {
            return Err(parse_error(MotionPhotoError::UnsupportedVersion(
                xmp_version(&parsed),
            )));
        }
        let kind = if crate::heif::is_heif_mime(&parsed.items[0].mime) {
            crate::MotionPhotoSourceKind::AndroidHeifMotionPhotoV1
        } else {
            crate::MotionPhotoSourceKind::AndroidMotionPhotoV1
        };
        (kind, parsed.items.clone())
    } else if let Some(offset) = parsed.legacy_micro_video_offset {
        if offset <= 0 {
            return Err(parse_error(MotionPhotoError::InvalidItemLength));
        }
        (
            crate::MotionPhotoSourceKind::LegacyMicroVideoV1b,
            vec![
                crate::model::MotionPhotoItem {
                    mime: "image/jpeg".into(),
                    semantic: "Primary".into(),
                    length: 0,
                    padding: 0,
                },
                crate::model::MotionPhotoItem {
                    mime: "video/mp4".into(),
                    semantic: "MotionPhoto".into(),
                    length: offset as u64,
                    padding: 0,
                },
            ],
        )
    } else {
        return Err(parse_error(MotionPhotoError::InvalidDirectory));
    };
    android::validate_directory(&items).map_err(parse_error)?;
    let presentation = match xmp_timestamp(&parsed) {
        Some(value) if value >= 0 => Some(media_time_us(value)),
        Some(_) => return Err(MotionPhotoReadError::InvalidPresentation),
        None => None,
    };
    if kind == crate::MotionPhotoSourceKind::AndroidHeifMotionPhotoV1 {
        let (still_range, video_range) = heif_ranges(budget, top, &items, file_size)?;
        if !ftyp_start_ok(
            budget,
            video_range.lower_bound,
            video_range.upper_bound - video_range.lower_bound,
        )? {
            return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
        }
        Ok(Some(AndroidInfo {
            kind,
            is_oppo: false,
            still_range,
            video_range,
            presentation,
            force_layout: Some(PhysicalLayout::BmffVideoBox),
        }))
    } else {
        // The reference implementation derives EOF-relative ranges and then
        // validates the still container; the streaming probe keeps the same
        // arithmetic but does not re-validate the still.
        let (still_range, video_range) = derive_jpeg_ranges(&items, file_size)?;
        if !ftyp_start_ok(
            budget,
            video_range.lower_bound,
            video_range.upper_bound - video_range.lower_bound,
        )? {
            return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
        }
        Ok(Some(AndroidInfo {
            kind,
            is_oppo: false,
            still_range,
            video_range,
            presentation,
            force_layout: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// OPPO enrichment and fallback (compatible mode only)
// ---------------------------------------------------------------------------

fn window_contains_lpex(window: &[u8]) -> bool {
    LPEX_NEEDLES
        .iter()
        .any(|needle| find_bytes(window, needle, 0).is_some())
}

fn find_lpex<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    xmp: Option<&[u8]>,
) -> Result<Option<crate::model::OppoMetadata>, MotionPhotoReadError> {
    if let Some(packet) = xmp {
        if let Some(metadata) = crate::lpex::parse_first_lpex_object(packet) {
            return Ok(Some(metadata));
        }
    }
    let head_length = MAX_JPEG_HEAD_PROBE
        .min(budget.file_size())
        .min(budget.max_metadata_bytes as u64);
    if head_length > 0 {
        let head = budget.read_at(0, head_length as usize)?;
        if window_contains_lpex(&head) {
            if let Some(metadata) = crate::lpex::parse_first_lpex_object(&head) {
                return Ok(Some(metadata));
            }
        }
    }
    let (_, tail) = budget.read_tail(u64::MAX)?;
    if window_contains_lpex(&tail) {
        if let Some(metadata) = crate::lpex::parse_first_lpex_object(&tail) {
            return Ok(Some(metadata));
        }
    }
    Ok(None)
}

fn ftyp_offsets_in_window(
    window_start: u64,
    window: &[u8],
    range_start: u64,
    range_end: u64,
) -> Vec<u64> {
    let mut offsets = Vec::new();
    let low = range_start.max(window_start);
    let high = range_end.min(window_start + window.len() as u64);
    if high <= low + 4 {
        return offsets;
    }
    let start_index = (low - window_start) as usize;
    let end_index = (high - window_start) as usize;
    let mut index = start_index;
    while index + 4 <= end_index {
        if window[index..index + 4] == *b"ftyp" && index >= 4 {
            let candidate = window_start + index as u64 - 4;
            if candidate >= range_start && candidate + 16 <= high {
                let available = range_end - candidate;
                if ftyp_header_ok(&window[(candidate - window_start) as usize..], available) {
                    offsets.push(candidate);
                }
            }
        }
        index += 1;
    }
    offsets.sort_unstable();
    offsets.dedup();
    offsets
}

fn ftyp_header_ok(buffer: &[u8], available: u64) -> bool {
    if buffer.len() < 16 || available < 16 {
        return false;
    }
    if &buffer[4..8] != b"ftyp" {
        return false;
    }
    let size32 = u32_be(buffer);
    if size32 == 1 {
        if buffer.len() < 24 || available < 24 {
            return false;
        }
        let large = u64_be(&buffer[8..16]);
        if large < 24 || large > available {
            return false;
        }
        buffer[16..20]
            .iter()
            .all(|byte| (0x20..=0x7e).contains(byte))
    } else {
        if size32 < 16 || u64::from(size32) > available {
            return false;
        }
        buffer[8..12]
            .iter()
            .all(|byte| (0x20..=0x7e).contains(byte))
    }
}

/// compatible-mode android enrichment: LPEX metadata can turn a standard
/// directory asset into the OPPO dialect and, for LPEX version >= 1, expose a
/// penultimate ftyp as the start of the primary stream.
fn enrich_oplus<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    info: AndroidInfo,
    lpex: Option<&crate::model::OppoMetadata>,
) -> Result<AndroidInfo, MotionPhotoReadError> {
    let Some(lpex) = lpex else {
        return Ok(info);
    };
    let mut info = info;
    info.is_oppo = true;
    let file_size = budget.file_size();
    if lpex.version >= 1 {
        let declared_video_start = info.video_range.lower_bound;
        let (window_start, window) = budget.read_tail(u64::MAX)?;
        let offsets = ftyp_offsets_in_window(window_start, &window, window_start, file_size);
        if offsets.len() >= 2 {
            let stream1 = offsets[offsets.len() - 2];
            if stream1 < declared_video_start {
                let video = checked_range(stream1, file_size)?;
                let within = ftyp_offsets_in_window(
                    window_start,
                    &window,
                    video.lower_bound,
                    video.upper_bound,
                );
                if within.len() >= 2 {
                    let primary =
                        checked_range(within[within.len() - 2], within[within.len() - 1])?;
                    let (still_range, video_range) = match normalize_primary(
                        budget,
                        primary.lower_bound,
                        primary.upper_bound,
                    )? {
                        Normalized::Exact(consumed) => (
                            checked_range(0, primary.lower_bound)?,
                            checked_range(primary.lower_bound, primary.lower_bound + consumed)?,
                        ),
                        Normalized::Unverified => (checked_range(0, primary.lower_bound)?, primary),
                    };
                    info.still_range = still_range;
                    info.video_range = video_range;
                }
            }
        }
    }
    Ok(info)
}

struct MeizuInfo {
    video_start: u64,
    end: u64,
    time: MediaTime,
}

fn meizu_info<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    xmp: Option<&[u8]>,
) -> Result<Option<MeizuInfo>, MotionPhotoReadError> {
    let Some(packet) = xmp else {
        return Ok(None);
    };
    let parsed = android::parse_xmp_with_vendor(packet).map_err(parse_error)?;
    let Some((origin_ms, length)) = parsed.meizu_live else {
        return Ok(None);
    };
    let file_size = budget.file_size();
    let start = file_size
        .checked_sub(length)
        .ok_or_else(|| parse_error(MotionPhotoError::InvalidVideoPayload))?;
    if !standalone_exact(budget, start, file_size)? {
        return Err(parse_error(MotionPhotoError::InvalidVideoPayload));
    }
    let time = MediaTime {
        value: i64::from(origin_ms),
        timescale: 1000,
    };
    Ok(Some(MeizuInfo {
        video_start: start,
        end: file_size,
        time,
    }))
}

fn oppo_xmp_text(xmp: Option<&[u8]>) -> Option<&str> {
    xmp.and_then(|bytes| std::str::from_utf8(bytes).ok())
}

fn count_digits(text: &str) -> usize {
    text.as_bytes()
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count()
}

fn extract_xmp_value<'a>(xmp: &'a str, tag_name: &str) -> Option<&'a str> {
    let opening = format!("<{tag_name}>");
    let closing = format!("</{tag_name}>");
    if let Some(start) = xmp.find(&opening) {
        let value_start = start.checked_add(opening.len())?;
        let relative_end = xmp.get(value_start..)?.find(&closing)?;
        let end = value_start.checked_add(relative_end)?;
        return Some(xmp.get(value_start..end)?.trim());
    }
    let attribute = format!("{tag_name}=");
    let start = xmp.find(&attribute)?.checked_add(attribute.len())?;
    let remainder = xmp.get(start..)?;
    let quote = remainder.as_bytes().first().copied()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let content = remainder.get(1..)?;
    let end = content.as_bytes().iter().position(|byte| *byte == quote)?;
    Some(content.get(..end)?.trim())
}

fn integer_matches_for_length_label(xmp: &str, label: &str) -> Vec<i64> {
    let mut values = Vec::new();
    let mut search_start = 0usize;
    while let Some(found) = xmp
        .get(search_start..)
        .and_then(|remaining| remaining.find(label))
        .and_then(|relative| search_start.checked_add(relative))
    {
        let Some(after_label) = found.checked_add(label.len()) else {
            break;
        };
        let Some(rest) = xmp.get(after_label..) else {
            break;
        };
        let trimmed = rest.trim_start_matches(char::is_whitespace);
        let value_text = if let Some(after_equals) = trimmed.strip_prefix('=') {
            let after_equals = after_equals.trim_start_matches(char::is_whitespace);
            after_equals
                .strip_prefix('"')
                .or_else(|| after_equals.strip_prefix('\''))
                .unwrap_or(after_equals)
        } else if let Some(after_close) = trimmed.strip_prefix('>') {
            after_close
        } else {
            search_start = after_label;
            continue;
        };
        let digits = count_digits(value_text);
        if digits > 0 && digits <= 19 {
            if let Ok(value) = value_text[..digits].parse::<i64>() {
                if value > 0 {
                    values.push(value);
                }
            }
        }
        search_start = after_label;
    }
    values
}

fn extract_video_length(xmp: &str) -> Option<i64> {
    const MIN_PLAUSIBLE_VIDEO_LENGTH: i64 = 100_000;
    let mut generic_lengths = integer_matches_for_length_label(xmp, "Item:Length");
    generic_lengths.extend(integer_matches_for_length_label(xmp, "Length"));
    if let Some(max_length) = generic_lengths.into_iter().max() {
        if max_length > MIN_PLAUSIBLE_VIDEO_LENGTH {
            return Some(max_length);
        }
    }
    for tag in ["OpCamera:VideoLength", "GCamera:VideoLength", "VideoLength"] {
        let Some(value) = extract_xmp_value(xmp, tag) else {
            continue;
        };
        if value.len() <= 32 {
            if let Ok(length) = value.parse::<i64>() {
                if length > MIN_PLAUSIBLE_VIDEO_LENGTH {
                    return Some(length);
                }
            }
        }
    }
    None
}

fn extract_presentation_timestamp(xmp: &str) -> Option<i64> {
    for tag in [
        "GCamera:MotionPhotoPresentationTimestampUs",
        "MotionPhotoPresentationTimestampUs",
        "GCamera:MicroVideoPresentationTimestampUs",
    ] {
        let Some(value) = extract_xmp_value(xmp, tag) else {
            continue;
        };
        if value.len() <= 32 {
            if let Ok(timestamp) = value.parse::<i64>() {
                return (timestamp != -1).then_some(timestamp);
            }
        }
    }
    None
}

fn has_oppo_signature(xmp: Option<&str>, lpex: Option<&crate::model::OppoMetadata>) -> bool {
    if lpex.is_some() {
        return true;
    }
    let Some(xmp) = xmp else {
        return false;
    };
    if xmp.contains("OpCamera:") {
        return true;
    }
    let lower = xmp.to_lowercase();
    lower.contains("oppo") || lower.contains("oplus")
}

fn oppo_fallback<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    xmp: Option<&[u8]>,
    lpex: Option<&crate::model::OppoMetadata>,
) -> Result<Option<AndroidInfo>, MotionPhotoReadError> {
    let text = oppo_xmp_text(xmp);
    if !has_oppo_signature(text, lpex) {
        return Ok(None);
    }
    let file_size = budget.file_size();
    let declared_length = text.and_then(extract_video_length);
    let presentation = text
        .and_then(extract_presentation_timestamp)
        .map(media_time_us)
        .or_else(|| {
            lpex.and_then(|metadata| metadata.cover_frame_pts_us)
                .map(media_time_us)
        });
    let mut stream_count = 1usize;
    let lpex_video = if lpex.is_some_and(|metadata| metadata.version >= 1) {
        let (window_start, window) = budget.read_tail(u64::MAX)?;
        let offsets = ftyp_offsets_in_window(window_start, &window, window_start, file_size);
        if offsets.len() >= 2 {
            stream_count = 2;
            Some(checked_range(offsets[offsets.len() - 2], file_size)?)
        } else {
            None
        }
    } else {
        None
    };
    let video_range = if let Some(range) = lpex_video {
        range
    } else if let Some(declared) = declared_length.filter(|value| *value > 0) {
        let length = u64::try_from(declared)
            .map_err(|_| parse_error(MotionPhotoError::InvalidItemLength))?;
        if length > file_size {
            return Ok(None);
        }
        let start = file_size - length;
        if !ftyp_start_ok(budget, start, length)? {
            return Ok(None);
        }
        let (window_start, window) = budget.read_tail(u64::MAX)?;
        stream_count = ftyp_offsets_in_window(window_start, &window, start, file_size)
            .len()
            .max(1);
        checked_range(start, file_size)?
    } else {
        let (window_start, window) = budget.read_tail(u64::MAX)?;
        let offsets = ftyp_offsets_in_window(window_start, &window, window_start, file_size);
        let Some(last) = offsets.last().copied() else {
            return Ok(None);
        };
        checked_range(last, file_size)?
    };
    if !ftyp_start_ok(
        budget,
        video_range.lower_bound,
        video_range.upper_bound - video_range.lower_bound,
    )? {
        return Ok(None);
    }
    let mut primary = video_range;
    if stream_count >= 2 {
        let (window_start, window) = budget.read_tail(u64::MAX)?;
        let offsets = ftyp_offsets_in_window(
            window_start,
            &window,
            video_range.lower_bound,
            video_range.upper_bound,
        );
        if offsets.len() >= 2 {
            let stream1 = offsets[offsets.len() - 2];
            let stream2 = offsets[offsets.len() - 1];
            if stream1 >= video_range.lower_bound
                && stream2 > stream1
                && stream2 < video_range.upper_bound
            {
                primary = checked_range(stream1, stream2)?;
            }
        }
    }
    let primary = match normalize_primary(budget, primary.lower_bound, primary.upper_bound)? {
        Normalized::Exact(consumed) => {
            checked_range(primary.lower_bound, primary.lower_bound + consumed)?
        }
        Normalized::Unverified => primary,
    };
    let still_range = checked_range(0, video_range.lower_bound)?;
    Ok(Some(AndroidInfo {
        kind: crate::MotionPhotoSourceKind::OppoLivePhoto,
        is_oppo: true,
        still_range,
        video_range: primary,
        presentation,
        force_layout: None,
    }))
}

struct OliveInfo {
    video: ByteRange,
    presentation: Option<MediaTime>,
}

fn olive_info<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    xmp: Option<&[u8]>,
) -> Result<Option<OliveInfo>, MotionPhotoReadError> {
    let Some(packet) = xmp else {
        return Ok(None);
    };
    let metadata = match crate::inspect_oplus_xmp_metadata(packet) {
        Ok(Some(metadata)) => metadata,
        Ok(None) => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some(declared) = metadata.declared_video_length else {
        // The JXRS/checksum trailer needs the exact JPEG end, which a bounded
        // probe cannot establish. Fall through to the standard providers.
        return Ok(None);
    };
    let file_size = budget.file_size();
    if declared == 0 || declared > file_size {
        return Err(MotionPhotoReadError::InvalidResource);
    }
    if file_size >= 8 {
        let footer = budget.read_at(file_size - 8, 8)?;
        if footer.get(4..8) == Some(b"jxrs") {
            return Err(MotionPhotoReadError::UnsupportedLayout(
                "OPPO JXRS trailer requires the exact JPEG end",
            ));
        }
    }
    let start = file_size - declared;
    if !standalone_exact(budget, start, file_size)? {
        return Err(MotionPhotoReadError::InvalidResource);
    }
    Ok(Some(OliveInfo {
        video: checked_range(start, file_size)?,
        presentation: metadata.photo_time,
    }))
}

fn finish_olive<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    xmp: Option<Vec<u8>>,
    olive: OliveInfo,
) -> Result<ProbeResult, MotionPhotoReadError> {
    let mime = movie_mime(budget, olive.video.lower_bound, olive.video.upper_bound)?;
    Ok(finish(
        MotionInfo {
            format: AssetFormat::Unspecified,
            dialect: VendorDialect::Oplus,
            layout: PhysicalLayout::AppendedResources,
            still_mime: "image/jpeg",
            still_range: checked_range(0, olive.video.lower_bound)?,
            video_range: olive.video,
            presentation: olive.presentation,
        },
        mime,
        xmp,
    ))
}

// ---------------------------------------------------------------------------
// Honor trailer
// ---------------------------------------------------------------------------

fn tag20(raw: &[u8]) -> Option<String> {
    std::str::from_utf8(raw)
        .ok()
        .map(|text| text.trim_matches(['\0', ' ', '\r', '\n', '\t']).to_owned())
}

fn tlv_tag(tag: &str) -> bool {
    tag.starts_with("HiHonor_") || tag.starts_with("LivePhoto_")
}

fn versioned_tag(tag: &str) -> bool {
    let Some((version, frame)) = tag
        .strip_prefix(['v', 'V'])
        .and_then(|rest| rest.split_once('_'))
    else {
        return false;
    };
    !version.is_empty()
        && version.bytes().all(|byte| byte.is_ascii_digit())
        && version.parse::<i32>().is_ok()
        && frame
            .strip_prefix(['f', 'F'])
            .is_some_and(|frame| frame.as_bytes().first().is_some_and(u8::is_ascii_digit))
}

struct HonorInfo {
    jpeg_end: u64,
    video: Option<ByteRange>,
    presentation: Option<MediaTime>,
}

fn malformed_honor() -> MotionPhotoReadError {
    MotionPhotoReadError::UnsupportedLayout("malformed or unsupported Honor JPEG trailer")
}

fn movie_region_ok<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    start: u64,
    end: u64,
) -> Result<bool, MotionPhotoReadError> {
    if start >= end {
        return Ok(false);
    }
    if !ftyp_start_ok(budget, start, end - start)? {
        return Ok(false);
    }
    standalone_exact(budget, start, end)
}

fn honor_tag_at<R: Read + Seek>(budget: &mut BudgetReader<'_, R>, offset: u64) -> Option<String> {
    if offset.checked_add(20)? > budget.file_size() {
        return None;
    }
    let raw = budget.read_at(offset, 20).ok()?;
    tag20(&raw)
}

fn inspect_honor<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    head: &JpegHead,
) -> Result<Option<HonorInfo>, MotionPhotoReadError> {
    let file_size = budget.file_size();
    if file_size < 24 {
        return Ok(None);
    }
    let tail = budget.read_at(file_size - 20, 20)?;
    let Some(tail_tag) = tag20(&tail) else {
        return Ok(None);
    };
    if !tail_tag.starts_with("LIVE_") && !tlv_tag(&tail_tag) {
        return Ok(None);
    }
    let mut jpeg_end = head.eoi_end;
    let mut result = HonorInfo {
        jpeg_end: 0,
        video: None,
        presentation: None,
    };
    if let Some(size_text) = tail_tag.strip_prefix("LIVE_") {
        if size_text.is_empty() || !size_text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(malformed_honor());
        }
        let size = size_text.parse::<u64>().map_err(|_| malformed_honor())?;
        if size == 0 {
            return Err(malformed_honor());
        }
        let end = file_size - 20;
        let normal_start = end.checked_sub(size);
        if jpeg_end.is_none() {
            if let Some(start) = normal_start {
                jpeg_end = jpeg_end_before(budget, start)?;
            }
        }
        let eoi_floor = jpeg_end.unwrap_or(0);
        let normal = normal_start
            .filter(|start| *start >= eoi_floor)
            .filter(|start| movie_region_ok(budget, *start, end).unwrap_or(false));
        let extended = end
            .checked_sub(20)
            .and_then(|end2| end2.checked_sub(size).map(|start| (start, end2)))
            .filter(|(start, _)| *start >= eoi_floor)
            .filter(|(start, end2)| movie_region_ok(budget, *start, *end2).unwrap_or(false));
        let versioned = end
            .checked_sub(40)
            .filter(|end2| honor_tag_at(budget, *end2).is_some_and(|tag| versioned_tag(&tag)))
            .and_then(|end2| {
                size.checked_sub(20)
                    .and_then(|inner| end2.checked_sub(inner))
                    .map(|start| (start, end2))
            })
            .filter(|(start, _)| *start >= eoi_floor)
            .filter(|(start, end2)| movie_region_ok(budget, *start, *end2).unwrap_or(false));
        if [normal.is_some(), extended.is_some(), versioned.is_some()]
            .into_iter()
            .filter(|found| *found)
            .count()
            > 1
        {
            return Err(MotionPhotoReadError::AmbiguousRecovery);
        }
        let (start, end) = if let Some(range) = versioned {
            range
        } else if let Some((start, end2)) = extended {
            if let Some(ms) = honor_tag_at(budget, end2).and_then(|field| field.parse::<u64>().ok())
            {
                result.presentation = MediaTime::new(
                    i64::try_from(ms)
                        .ok()
                        .and_then(|ms| ms.checked_mul(1000))
                        .ok_or(MotionPhotoReadError::InvalidPresentation)?,
                    1_000_000,
                );
            }
            (start, end2)
        } else {
            (normal.ok_or_else(malformed_honor)?, end)
        };
        if jpeg_end.is_none() {
            jpeg_end = jpeg_end_before(budget, start)?;
        }
        let jpeg_end = jpeg_end.ok_or_else(malformed_honor)?;
        if jpeg_end > start {
            return Err(malformed_honor());
        }
        result.jpeg_end = jpeg_end;
        result.video = Some(checked_range(start, end)?);
        return Ok(Some(result));
    }
    // Backward TLV chain: records are stored in reverse file order.
    let known_lower = jpeg_end.unwrap_or(0);
    let mut pos = file_size;
    let mut records = 0usize;
    let mut video: Option<ByteRange> = None;
    while pos >= known_lower + 24 {
        let header = match budget.read_at(pos - 24, 24) {
            Ok(header) => header,
            Err(_) => break,
        };
        let length = u64::from(u32_le(&header[..4]));
        let Some(_name) = tag20(&header[4..24]).filter(|tag| tlv_tag(tag)) else {
            break;
        };
        records += 1;
        if records > MAX_HONOR_RECORDS {
            return Err(malformed_honor());
        }
        let end = pos - 24;
        let start = end
            .checked_sub(length)
            .filter(|start| *start >= known_lower)
            .ok_or_else(malformed_honor)?;
        let range = checked_range(start, end)?;
        if movie_region_ok(budget, start, end)? && video.replace(range).is_some() {
            return Err(MotionPhotoReadError::AmbiguousRecovery);
        }
        pos = start;
    }
    if records == 0 {
        return Err(malformed_honor());
    }
    let jpeg_end = jpeg_end.unwrap_or(pos);
    if pos > jpeg_end {
        let range = checked_range(jpeg_end, pos)?;
        if movie_region_ok(budget, jpeg_end, pos)? && video.replace(range).is_some() {
            return Err(MotionPhotoReadError::AmbiguousRecovery);
        }
    }
    result.jpeg_end = jpeg_end;
    result.video = video;
    Ok(Some(result))
}

fn finish_honor<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    honor: &HonorInfo,
    video: ByteRange,
    xmp: Option<Vec<u8>>,
) -> Result<ProbeResult, MotionPhotoReadError> {
    // The facade validates a declared XMP time against the footer time.
    let declared = match xmp.as_deref() {
        Some(packet) => {
            let parsed = android::parse_xmp_with_vendor(packet).map_err(parse_error)?;
            xmp_timestamp(&parsed)
                .filter(|value| *value >= 0)
                .and_then(|value| MediaTime::new(value, 1_000_000))
        }
        None => None,
    };
    if let (Some(a), Some(b)) = (honor.presentation, declared) {
        if !a.equivalent(b) {
            return Err(MotionPhotoReadError::MetadataMismatch(
                "Honor presentation time",
            ));
        }
    }
    let presentation = honor.presentation.or(declared);
    let mime = movie_mime(budget, video.lower_bound, video.upper_bound)?;
    Ok(finish(
        MotionInfo {
            format: AssetFormat::Unspecified,
            dialect: VendorDialect::Honor,
            layout: PhysicalLayout::AppendedResources,
            still_mime: "image/jpeg",
            still_range: checked_range(0, honor.jpeg_end)?,
            video_range: video,
            presentation,
        },
        mime,
        xmp,
    ))
}

// ---------------------------------------------------------------------------
// Samsung SEF
// ---------------------------------------------------------------------------

struct SefRecord {
    kind: u16,
    name: String,
    payload: ByteRange,
    raw: ByteRange,
}

struct SefInfo {
    #[allow(dead_code)]
    version: u32,
    records: Vec<SefRecord>,
    motion: ByteRange,
    still_end: u64,
    still_mime: &'static str,
}

fn parse_sef<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    is_jpeg: bool,
    top: Option<&BmffTop>,
) -> Result<Option<SefInfo>, MotionPhotoReadError> {
    let file_size = budget.file_size();
    let mut footer_end = None;
    let mut mpvd: Option<ByteRange> = None;
    if is_jpeg {
        if file_size >= 8 && budget.read_at(file_size - 4, 4)?.as_slice() == b"SEFT" {
            footer_end = Some(file_size);
        }
    } else if let Some(top) = top {
        for current in &top.boxes {
            if current.kind == *b"mpvd" {
                let range = checked_range(current.payload_start(), current.end())?;
                if mpvd.replace(range).is_some() {
                    return Err(MotionPhotoReadError::AmbiguousRecovery);
                }
            }
            if current.kind == *b"sefd"
                && current.size >= 8
                && budget.read_at(current.end() - 4, 4)?.as_slice() == b"SEFT"
            {
                if footer_end.is_some_and(|end| end != current.end()) {
                    return Err(MotionPhotoReadError::AmbiguousRecovery);
                }
                footer_end = Some(current.end());
            }
        }
    }
    let Some(footer_end) = footer_end else {
        return Ok(None);
    };
    let mut parsed = parse_sef_directory(budget, footer_end, mpvd)?;
    if let Some(info) = parsed.as_mut() {
        info.still_end = if is_jpeg {
            info.records
                .iter()
                .map(|record| record.raw.lower_bound)
                .min()
                .ok_or(MotionPhotoReadError::InvalidResource)?
        } else {
            let top = top.expect("BMFF SEF requires the top-level box scan");
            top.boxes
                .iter()
                .find(|current| current.kind == *b"mpvd" || current.kind == *b"sefd")
                .map(|current| current.start)
                .ok_or(MotionPhotoReadError::InvalidStill)?
        };
        if !is_jpeg {
            let top = top.expect("BMFF SEF requires the top-level box scan");
            if !top.boxes.iter().any(|current| current.kind == *b"meta") {
                return Err(MotionPhotoReadError::InvalidStill);
            }
        }
    }
    Ok(parsed)
}

fn parse_sef_directory<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    footer_end: u64,
    mpvd: Option<ByteRange>,
) -> Result<Option<SefInfo>, MotionPhotoReadError> {
    let file_size = budget.file_size();
    if footer_end < 8 || footer_end > file_size {
        return Err(MotionPhotoReadError::InvalidResource);
    }
    let raw_size = budget.read_at(footer_end - 8, 4)?;
    let size = u64::from(u32_le(&raw_size));
    let start = footer_end
        .checked_sub(8)
        .and_then(|end| end.checked_sub(size))
        .ok_or(MotionPhotoReadError::InvalidResource)?;
    if size < 12 || footer_end - start > budget.max_tail_bytes as u64 {
        return Err(input_limit());
    }
    let total = (footer_end - start) as usize;
    let directory = budget.read_at(start, total)?;
    if directory.get(..4) != Some(b"SEFH") {
        return Err(MotionPhotoReadError::InvalidResource);
    }
    let version = u32_le(&directory[4..8]);
    let count = u32_le(&directory[8..12]) as usize;
    if count > MAX_SEF_RECORDS || 12 + count * 12 > total {
        return Err(MotionPhotoReadError::InvalidResource);
    }
    let mut records = Vec::with_capacity(count);
    for index in 0..count {
        let entry = 12 + index * 12;
        let tag: [u8; 4] = directory[entry..entry + 4]
            .try_into()
            .expect("four byte SEF tag");
        let offset = u64::from(u32_le(&directory[entry + 4..entry + 8]));
        let length = u64::from(u32_le(&directory[entry + 8..entry + 12]));
        let record_start = start
            .checked_sub(offset)
            .ok_or(MotionPhotoReadError::InvalidResource)?;
        let record_end = record_start
            .checked_add(length)
            .filter(|end| *end <= start)
            .ok_or(MotionPhotoReadError::InvalidResource)?;
        if length < 8 {
            return Err(MotionPhotoReadError::InvalidResource);
        }
        let header = budget.read_at(record_start, 8)?;
        if header[..4] != tag {
            return Err(MotionPhotoReadError::InvalidResource);
        }
        let name_len = u64::from(u32_le(&header[4..8]));
        if name_len > 4096 || name_len > length - 8 {
            return Err(MotionPhotoReadError::InvalidResource);
        }
        let name_raw = budget.read_at(record_start + 8, name_len as usize)?;
        let name = std::str::from_utf8(&name_raw)
            .map_err(|_| MotionPhotoReadError::InvalidResource)?
            .to_owned();
        records.push(SefRecord {
            kind: u16_le([tag[2], tag[3]]),
            name,
            payload: checked_range(record_start + 8 + name_len, record_end)?,
            raw: checked_range(record_start, record_end)?,
        });
    }
    let mut ranges: Vec<_> = records.iter().map(|record| record.raw).collect();
    ranges.sort_by_key(|range| range.lower_bound);
    if ranges
        .windows(2)
        .any(|pair| pair[0].upper_bound > pair[1].lower_bound)
    {
        return Err(MotionPhotoReadError::InvalidResource);
    }
    let primaries: Vec<_> = records
        .iter()
        .enumerate()
        .filter(|(_, record)| record.kind == 0x0A30 && record.name == "MotionPhoto_Data")
        .map(|(index, _)| index)
        .collect();
    if primaries.len() > 1 {
        return Err(MotionPhotoReadError::AmbiguousRecovery);
    }
    let Some(&index) = primaries.first() else {
        return Ok(None);
    };
    let record = &records[index];
    let payload_length = record.payload.length();
    let prefix_length = payload_length.min(12) as usize;
    let prefix = budget.read_at(record.payload.lower_bound, prefix_length)?;
    let magic = prefix
        .get(..4)
        .is_some_and(|magic| magic == b"mpv2" || magic == b"mpv3");
    let motion = if magic {
        if payload_length < 12 {
            return Err(MotionPhotoReadError::InvalidResource);
        }
        let at = u64::from(u32_be(&prefix[4..8]));
        let declared = u64::from(u32_be(&prefix[8..12]));
        if payload_length > 12 {
            if declared != 0 && declared != payload_length - 12 {
                return Err(MotionPhotoReadError::MetadataMismatch(
                    "SEF inline movie length",
                ));
            }
            checked_range(record.payload.lower_bound + 12, record.payload.upper_bound)?
        } else if declared > 0 {
            let end = at
                .checked_add(declared)
                .filter(|end| *end <= budget.file_size())
                .ok_or(MotionPhotoReadError::InvalidResource)?;
            checked_range(at, end)?
        } else {
            mpvd.ok_or(MotionPhotoReadError::InvalidResource)?
        }
    } else if payload_length == 0 {
        mpvd.ok_or(MotionPhotoReadError::InvalidResource)?
    } else {
        record.payload
    };
    if !movie_region_ok(budget, motion.lower_bound, motion.upper_bound)? {
        return Err(MotionPhotoReadError::InvalidResource);
    }
    if records.iter().enumerate().any(|(other, record)| {
        other != index
            && record.raw.lower_bound < motion.upper_bound
            && motion.lower_bound < record.raw.upper_bound
    }) {
        return Err(MotionPhotoReadError::InvalidResource);
    }
    Ok(Some(SefInfo {
        version,
        records,
        motion,
        still_end: 0,
        still_mime: "image/jpeg",
    }))
}

fn finish_sef<R: Read + Seek>(
    budget: &mut BudgetReader<'_, R>,
    sef: &SefInfo,
    xmp: Option<Vec<u8>>,
) -> Result<ProbeResult, MotionPhotoReadError> {
    let mime = movie_mime(budget, sef.motion.lower_bound, sef.motion.upper_bound)?;
    let presentation = match xmp.as_deref() {
        Some(packet) => {
            let parsed = android::parse_xmp_with_vendor(packet).map_err(parse_error)?;
            xmp_timestamp(&parsed).map(media_time_us)
        }
        None => None,
    };
    let layout = if sef.still_mime == "image/jpeg" {
        PhysicalLayout::AppendedResources
    } else {
        PhysicalLayout::BmffVideoBox
    };
    Ok(finish(
        MotionInfo {
            format: AssetFormat::Unspecified,
            dialect: VendorDialect::SamsungSef,
            layout,
            still_mime: sef.still_mime,
            still_range: checked_range(0, sef.still_end)?,
            video_range: sef.motion,
            presentation,
        },
        mime,
        xmp,
    ))
}

// ---------------------------------------------------------------------------
// Mode handling
// ---------------------------------------------------------------------------

/// The probe implements strict and compatible semantics. Forensic enables
/// bounded candidate recovery in the facade, which the streaming probe does not
/// attempt, so it is treated as strict (no vendor fallback, no recovery).
/// XMP absence or malformed metadata is reported as a clean negative by the
/// probe, mirroring recognition rather than full-file validation. Every other
/// error (declared but invalid motion metadata) is propagated.
fn is_negative_recognition_error(error: &MotionPhotoReadError) -> bool {
    matches!(
        error,
        MotionPhotoReadError::Parse(
            MotionPhotoError::MalformedXmp
                | MotionPhotoError::XmpTooLarge
                | MotionPhotoError::FileTooSmall
        )
    )
}

fn effective_mode(mode: ParseMode) -> ParseMode {
    match mode {
        ParseMode::Compatible => ParseMode::Compatible,
        ParseMode::Strict | ParseMode::Forensic => ParseMode::Strict,
    }
}

// ---------------------------------------------------------------------------
// XMP field accessors
//
// ParsedXmp keeps version/timestamp/Meizu-cover fields private to android.rs.
// probe.rs reconstructs the same values from the pub(crate) camera_values map.
// ---------------------------------------------------------------------------

fn xmp_version(parsed: &android::ParsedXmp) -> Option<i64> {
    parsed
        .camera_values
        .get("Camera:MotionPhotoVersion")
        .copied()
}

fn xmp_timestamp(parsed: &android::ParsedXmp) -> Option<i64> {
    [
        "Camera:MotionPhotoPresentationTimestampUs",
        "Camera:MicroVideoPresentationTimestampUs",
    ]
    .iter()
    .find_map(|name| parsed.camera_values.get(*name).copied())
    .map(|value| if value == -1 { None } else { Some(value) })
    .unwrap_or(None)
}
