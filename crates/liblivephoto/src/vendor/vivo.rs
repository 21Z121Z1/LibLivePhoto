//! Experimental vivo dual-file Live Photo reader, writer and MediaExtendStream codec.
//!
//! Consumer byte-layout evidence:
//! - `com.vivo.gallery` 3.2.10.3 (30210003): `MediaExtendInfo`, `MediaExtendStream`,
//!   `LivePhotoBestMoment`, `LivePhotoMediaExtendInfo`, `ImageHdrHelper`.
//! - `com.vivo.gallery` 11.0.6.9 (110006009): `z60` (`MediaExtendInfo`/`MediaExtendStream`
//!   version 2203, 12-byte `refocusAlgoSource` prefix, HEIF box mode), `yu.a`/`oa0.j`
//!   (30/60fps `imageTime`, `newCoverTime`, `iosVersion`).
//! - Community reference: brovast/VLiveConvert `FooterUtil.kt` and `VivoDual.kt`.
use crate::{
    Input, MediaTime, MotionPhoto, MotionPhotoReadError as Error, OutputFile, ParseOptions,
    ResourceRole, UnmappedPolicy,
};
use liblivephoto_format::isobmff::{make_box, parse_boxes};
use serde_json::{json, Map, Value};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct VivoXmpMetadata {
    pub motion_photo_version: Option<i64>,
    pub motion_photo_source: Option<i64>,
    pub media_kit_version: Option<String>,
}

impl MotionPhoto<'_> {
    /// Read the vivo declarations in this asset's primary XMP.
    pub fn vivo_xmp(&self) -> Result<Option<VivoXmpMetadata>> {
        let Some(packet) = self.xmp_bytes()? else {
            return Ok(None);
        };
        let metadata = crate::android::parse_xmp_with_vendor(&packet)?.vivo_xmp;
        Ok((metadata != VivoXmpMetadata::default()).then_some(metadata))
    }
}

impl VivoXmpMetadata {
    fn xmp_attributes(&self) -> String {
        let namespace = crate::jpeg_write::VIVO_CAMERA;
        let mut attributes = format!(r#" xmlns:VCamera="{namespace}""#);
        if let Some(version) = self.motion_photo_version {
            attributes.push_str(&format!(r#" VCamera:VMotionPhotoVersion="{version}""#));
        }
        if let Some(source) = self.motion_photo_source {
            attributes.push_str(&format!(r#" VCamera:VMotionPhotoSource="{source}""#));
        }
        if let Some(kit) = &self.media_kit_version {
            let kit = quick_xml::escape::escape(kit);
            attributes.push_str(&format!(r#" VCamera:VMediaKitVersion="{kit}""#));
        }
        attributes
    }
}

type Result<T> = std::result::Result<T, Error>;

const MAGIC: &[u8] = &[
    0x1b, 0x2a, 0x39, 0x48, 0x57, 0x66, 0x75, 0x84, 0x93, 0xa2, 0xb3,
];
const BEST_MOMENT_MAGIC: &[u8] = &[
    0x1b, 0x2a, 0x39, 0x48, 0x57, 0x66, 0x75, 0x84, 0x93, 0xa2, 0xb1,
];
const BEST_MOMENT_LEN: usize = 31;
const MARKER: &[u8] = b"cameralbum!";
const STREAM_DATA_MAGIC: &[u8] = b"streamdata";
const STREAM_INFO_MAGIC: &[u8] = b"streaminfo";
const STREAM_COUNT_MAGIC: &[u8] = b"streamcount";
const BOX_UUID_EXT_INFO: &[u8; 16] = b"vivoMediaExtInfo";
const BOX_UUID_EXT_STREAM: &[u8; 16] = b"vivoMediaEStream";

/// `com.vivo.gallery` 3.2.10.3 and 11.0.6.9 reject reading JSON blocks > 10240 bytes
/// and skip writing blocks >= 10240 bytes unless `debug.camera.extendinfo=yes`.
pub const MAX_JSON_LEN: usize = 10240;
/// Default per-stream payload cap in `MediaExtendStream` (16 MiB).
pub const MAX_STREAM_LEN: usize = 16 * 1024 * 1024;
/// Default `MediaExtendInfo` version written by `com.vivo.gallery` 11.0.6.9 (`z60/j.java`).
pub const DEFAULT_VERSION: u32 = 2203;
/// Stream key for original Live Photo cover JPEG backup inside MP4 `vivoMediaEStream` (`type = 1`).
pub const STREAM_KEY_ORIGINAL_COVER: u32 = 65537;
/// Stream key for vivo private HDR Gain Map inside JPEG `MediaExtendStream` (`type = 0`).
pub const STREAM_KEY_HDR_GAINMAP: u32 = 196609;
/// Single-file Motion Photo 28-byte placeholder written by vivo Camera (`vu/e.java:f128538d`).
pub const SINGLE_FILE_CAMERA_ID: &str = "motionphoto00010000000000000";
/// Single-file Motion Photo 28-byte placeholder written by vivo Gallery composer (`vu/e.java:f128539e`, `yu/a.java:a`).
pub const SINGLE_FILE_GALLERY_ID: &str = "motionphoto00010001000000000";
/// Single-file Motion Photo fallback 28-byte placeholder (`vu/e.java:f128537c`).
pub const SINGLE_FILE_FALLBACK_ID: &str = "motionphoto00000000000000000";
/// Default `VCamera:VMediaKitVersion` written by `com.vivo.gallery` 11.0.6.9 (`a80/c.java`).
pub const DEFAULT_MEDIA_KIT_VERSION: &str = "1.0.0.9";

fn invalid(message: &'static str) -> Error {
    Error::MetadataMismatch(message)
}

fn before_best_moment(data: &[u8]) -> &[u8] {
    let Some(start) = data.len().checked_sub(BEST_MOMENT_LEN) else {
        return data;
    };
    let suffix = &data[start..];
    if suffix[4..8] == (BEST_MOMENT_LEN as u32).to_be_bytes()
        && suffix[16..20] == [255; 4]
        && suffix.ends_with(BEST_MOMENT_MAGIC)
    {
        &data[..start]
    } else {
        data
    }
}

/// Convert vivo `com.android.camera.imageTime` frame index to milliseconds using
/// the OEM formula `((frame * 1000) + 15) / fps` (`LivePhotoBestMoment.R` / `yu.a.e`).
pub fn frame_index_to_ms(frame_index: u32, fps: u32) -> Result<u32> {
    if fps == 0 {
        return Err(invalid("video fps must be non-zero"));
    }
    let ms = (u64::from(frame_index) * 1000 + 15) / u64::from(fps);
    u32::try_from(ms).map_err(|_| Error::InvalidPresentation)
}

/// Convert milliseconds to vivo `com.android.camera.imageTime` frame index using
/// the OEM formula `((ms * fps) + 500) / 1000` (`LivePhotoBestMoment.S` / `yu.a.g`).
pub fn ms_to_frame_index(ms: u32, fps: u32) -> Result<u32> {
    if fps == 0 {
        return Err(invalid("video fps must be non-zero"));
    }
    let frame = (u64::from(ms) * u64::from(fps) + 500) / 1000;
    u32::try_from(frame).map_err(|_| Error::InvalidPresentation)
}

#[derive(Debug, Clone, PartialEq)]
pub struct VivoFooter {
    pub fields: Map<String, Value>,
    pub identifier: String,
    pub prefix: Vec<u8>,
    /// Optional non-zero `com.android.camera.joint.refocusAlgoSource` byte encoded in
    /// the 12-byte block `[0, 0, 0, src, 0, 0, 0, 0, 0, 0, 0, 0]` immediately before
    /// the 47-byte livephoto tail (59 bytes total). Verified in `com.vivo.gallery` 11.0.6.9.
    pub refocus_algo_source: Option<u8>,
    /// True when the file only carries the 47/59-byte tail without a `"cameralbum!"` JSON block
    /// (observed in cloud-sync download paths in `com.vivo.gallery` 3.2.10.3).
    pub legacy_tail_only: bool,
    pub start: usize,
}

impl VivoFooter {
    /// Parse a vivo `MediaExtendInfo` livephoto footer from the end of a file or box payload.
    /// Accepts 47-byte and 59-byte pairing tails, with or without a JSON block.
    /// A 31-byte Gallery best-moment suffix can follow the pairing tail.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let data = before_best_moment(data);
        if !data.ends_with(MAGIC) || data.len() < 47 {
            return Err(invalid("vivo footer magic absent"));
        }
        let tail47_start = data.len() - 47;
        let tail47 = &data[tail47_start..];
        let tail_len_hdr = u32::from_be_bytes(tail47[0..4].try_into().unwrap());
        if tail_len_hdr != 47 && tail_len_hdr != 0xFFFF_FF2F {
            return Err(invalid("invalid vivo 47-byte tail length header"));
        }
        if tail47[32..36] != [255; 4] {
            return Err(invalid("invalid vivo ID separator"));
        }
        let raw_id = &tail47[4..32];
        // `MediaExtendInfo.c()` zero-pads IDs shorter than 28 bytes; accept trailing NULs on read.
        let trimmed_len = raw_id
            .iter()
            .rposition(|&b| b != 0)
            .map_or(0, |pos| pos + 1);
        let id_bytes = &raw_id[..trimmed_len];
        if id_bytes.is_empty() || !id_bytes.iter().all(|b| b.is_ascii_graphic()) {
            return Err(invalid("invalid vivo ID"));
        }
        let identifier =
            String::from_utf8(id_bytes.to_vec()).map_err(|_| invalid("invalid ID encoding"))?;

        // Check for optional 12-byte refocusAlgoSource block immediately before the 47-byte tail.
        let (refocus_algo_source, tail_start) = if data.len() >= 59 {
            let pre12 = &data[data.len() - 59..tail47_start];
            if pre12[0..3] == [0, 0, 0] && pre12[3] != 0 && pre12[4..12] == [0; 8] {
                (Some(pre12[3]), data.len() - 59)
            } else {
                (None, tail47_start)
            }
        } else {
            (None, tail47_start)
        };

        // Check for `"cameralbum!"` JSON block immediately before `tail_start`.
        if tail_start >= 15 && &data[tail_start - 11..tail_start] == MARKER {
            let mark = tail_start - 11;
            let json_end = mark - 4;
            let n = u32::from_be_bytes(data[json_end..mark].try_into().unwrap()) as usize;
            if n > MAX_JSON_LEN {
                return Err(Error::InputLimit);
            }
            let json_start = json_end
                .checked_sub(n)
                .ok_or_else(|| invalid("footer length underflow"))?;
            let (start, prefix) = if data[..json_start].ends_with(b"vivoMediaExtInfovivo") {
                (json_start - 20, b"vivoMediaExtInfovivo".to_vec())
            } else if data[..json_start].ends_with(b"vivo") {
                (json_start - 4, b"vivo".to_vec())
            } else {
                return Err(invalid("footer prefix absent"));
            };
            let Value::Object(fields) =
                crate::camera_album::json_fields(&data[json_start..json_end])?
            else {
                return Err(invalid("vivo footer JSON object"));
            };
            if fields
                .get("com.android.camera.livephoto")
                .is_some_and(|json_id| json_id.as_str() != Some(identifier.as_str()))
            {
                return Err(invalid("footer ID disagrees with JSON"));
            }
            return Ok(Self {
                fields,
                identifier,
                prefix,
                refocus_algo_source,
                legacy_tail_only: false,
                start,
            });
        }

        // Legacy 47/59-byte tail without JSON block.
        let mut fields = Map::new();
        fields.insert("com.android.camera.livephoto".into(), json!(identifier));
        if let Some(src) = refocus_algo_source {
            fields.insert(
                "com.android.camera.joint.refocusAlgoSource".into(),
                json!(src),
            );
        }
        Ok(Self {
            fields,
            identifier,
            prefix: Vec::new(),
            refocus_algo_source,
            legacy_tail_only: true,
            start: tail_start,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.identifier.len() != 28 || !self.identifier.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(invalid("vivo requires exactly 28 printable ASCII ID bytes"));
        }
        if self.refocus_algo_source == Some(0) {
            return Err(invalid("refocus_algo_source must be non-zero when present"));
        }

        let mut bytes = Vec::new();
        if !self.legacy_tail_only {
            if self
                .fields
                .get("com.android.camera.livephoto")
                .and_then(Value::as_str)
                != Some(self.identifier.as_str())
            {
                return Err(invalid("footer ID disagrees with JSON"));
            }
            let body =
                serde_json::to_vec(&self.fields).map_err(|_| invalid("footer serialization"))?;
            // `z60/g.java:606` and `z60/i.java:29` enforce `length < 10240`.
            if body.len() >= MAX_JSON_LEN {
                return Err(Error::InputLimit);
            }
            bytes.extend_from_slice(&self.prefix);
            bytes.extend_from_slice(&body);
            bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
            bytes.extend_from_slice(MARKER);
        }

        if let Some(src) = self.refocus_algo_source {
            bytes.extend_from_slice(&[0, 0, 0, src, 0, 0, 0, 0, 0, 0, 0, 0]);
        }
        bytes.extend_from_slice(&47u32.to_be_bytes());
        bytes.extend_from_slice(self.identifier.as_bytes());
        bytes.extend_from_slice(&[255; 4]);
        bytes.extend_from_slice(MAGIC);

        Self::parse(&bytes)?;
        Ok(bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VivoExtendStreamEntry {
    pub key: u32,
    pub stream_type: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VivoExtendStream {
    pub entries: Vec<VivoExtendStreamEntry>,
    /// Start offset of the stream region in the enclosing buffer (including the
    /// `uuid("vivoMediaEStream")` box header when `boxed == true`).
    pub start: usize,
    /// End offset of the stream region (immediately before `MediaExtendInfo`).
    pub end: usize,
    /// True when wrapped in a top-level ISO BMFF `uuid("vivoMediaEStream")` box.
    pub boxed: bool,
}

impl VivoExtendStream {
    /// Parse a `MediaExtendStream` region immediately preceding `extend_info_start`.
    /// Set `box_format = true` for MP4/HEIF containers and `false` for raw JPEG trailers.
    pub fn parse(data: &[u8], extend_info_start: usize, box_format: bool) -> Result<Option<Self>> {
        if extend_info_start > data.len() || extend_info_start < 13 {
            return Ok(None);
        }
        let count_start = extend_info_start - 13;
        if &data[count_start..count_start + 11] != STREAM_COUNT_MAGIC {
            return Ok(None);
        }
        let count = u16::from_be_bytes([data[count_start + 11], data[count_start + 12]]) as usize;
        if count == 0 {
            return Ok(None);
        }
        if count > 4096 {
            return Err(Error::InputLimit);
        }
        let info_table_len = count
            .checked_mul(19)
            .ok_or_else(|| invalid("stream info table overflow"))?;
        let info_start = count_start
            .checked_sub(info_table_len)
            .ok_or_else(|| invalid("truncated stream info table"))?;

        let mut meta = Vec::with_capacity(count);
        let mut total_data_len = 0usize;
        for i in 0..count {
            let pos = info_start + i * 19;
            if &data[pos..pos + 10] != STREAM_INFO_MAGIC {
                return Err(invalid("streaminfo magic mismatch"));
            }
            let key = u32::from_be_bytes(data[pos + 10..pos + 14].try_into().unwrap());
            let stream_type = data[pos + 14];
            let size = u32::from_be_bytes(data[pos + 15..pos + 19].try_into().unwrap()) as usize;
            if size > MAX_STREAM_LEN {
                return Err(Error::InputLimit);
            }
            total_data_len = total_data_len
                .checked_add(10)
                .and_then(|v| v.checked_add(size))
                .ok_or_else(|| invalid("stream data length overflow"))?;
            meta.push((key, stream_type, size));
        }

        if total_data_len - count * STREAM_DATA_MAGIC.len() > MAX_STREAM_LEN {
            return Err(Error::InputLimit);
        }
        let data_start = info_start
            .checked_sub(total_data_len)
            .ok_or_else(|| invalid("truncated stream data"))?;
        let mut cursor = data_start;
        let mut entries = Vec::with_capacity(count);
        for (key, stream_type, size) in meta {
            if &data[cursor..cursor + 10] != STREAM_DATA_MAGIC {
                return Err(invalid("streamdata magic mismatch"));
            }
            cursor += 10;
            entries.push(VivoExtendStreamEntry {
                key,
                stream_type,
                data: data[cursor..cursor + size].to_vec(),
            });
            cursor += size;
        }

        let (start, boxed) = if box_format
            && data_start >= 24
            && &data[data_start - 20..data_start - 16] == b"uuid"
            && &data[data_start - 16..data_start] == BOX_UUID_EXT_STREAM
        {
            let box_start = data_start - 24;
            let declared_size =
                u32::from_be_bytes(data[box_start..box_start + 4].try_into().unwrap()) as usize;
            if declared_size != extend_info_start - box_start {
                return Err(invalid("vivoMediaEStream box size mismatch"));
            }
            (box_start, true)
        } else {
            (data_start, false)
        };

        Ok(Some(Self {
            entries,
            start,
            end: extend_info_start,
            boxed,
        }))
    }

    /// Encode entries into raw `MediaExtendStream` bytes (for JPEG trailers or inside a uuid box).
    pub fn encode_raw(entries: &[VivoExtendStreamEntry]) -> Result<Vec<u8>> {
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let count = u16::try_from(entries.len()).map_err(|_| Error::InputLimit)?;
        let mut out = Vec::new();
        for entry in entries {
            if entry.data.len() > MAX_STREAM_LEN {
                return Err(Error::InputLimit);
            }
            out.extend_from_slice(STREAM_DATA_MAGIC);
            out.extend_from_slice(&entry.data);
        }
        for entry in entries {
            out.extend_from_slice(STREAM_INFO_MAGIC);
            out.extend_from_slice(&entry.key.to_be_bytes());
            out.push(entry.stream_type);
            let size = u32::try_from(entry.data.len()).map_err(|_| Error::InputLimit)?;
            out.extend_from_slice(&size.to_be_bytes());
        }
        out.extend_from_slice(STREAM_COUNT_MAGIC);
        out.extend_from_slice(&count.to_be_bytes());
        Ok(out)
    }

    /// Encode entries into a top-level ISO BMFF `uuid("vivoMediaEStream")` box (for MP4/HEIF).
    pub fn encode_box(entries: &[VivoExtendStreamEntry]) -> Result<Vec<u8>> {
        let raw = Self::encode_raw(entries)?;
        if raw.is_empty() {
            return Ok(Vec::new());
        }
        let mut payload = Vec::with_capacity(BOX_UUID_EXT_STREAM.len() + raw.len());
        payload.extend_from_slice(BOX_UUID_EXT_STREAM);
        payload.extend_from_slice(&raw);
        make_box(liblivephoto_format::FourCC::new(*b"uuid"), &payload)
            .map_err(|_| Error::InvalidResource)
    }

    pub fn get(&self, key: u32) -> Option<&VivoExtendStreamEntry> {
        self.entries.iter().find(|e| e.key == key)
    }
}

fn footer_region_start(data: &[u8], footer: &VivoFooter, box_format: bool) -> usize {
    if box_format
        && footer.prefix == b"vivoMediaExtInfovivo"
        && footer.start >= 8
        && &data[footer.start - 4..footer.start] == b"uuid"
    {
        footer.start - 8
    } else {
        footer.start
    }
}

fn extract_extend_data(
    data: &[u8],
    box_format_hint: bool,
) -> Result<(Option<VivoFooter>, Vec<VivoExtendStreamEntry>, usize)> {
    if before_best_moment(data).ends_with(MAGIC) {
        let footer = VivoFooter::parse(data)?;
        let box_format = box_format_hint || footer.prefix == b"vivoMediaExtInfovivo";
        let ext_start = footer_region_start(data, &footer, box_format);
        if let Some(stream) = VivoExtendStream::parse(data, ext_start, box_format)? {
            return Ok((Some(footer), stream.entries, stream.start));
        }
        return Ok((Some(footer), Vec::new(), ext_start));
    }
    if let Some(stream) = VivoExtendStream::parse(data, data.len(), box_format_hint)? {
        return Ok((None, stream.entries, stream.start));
    }
    Ok((None, Vec::new(), data.len()))
}

/// Return the byte offset where clean still media ends (before any vivo `MediaExtendStream`
/// and `MediaExtendInfo` trailer).
pub fn still_media_end(still: &[u8]) -> Result<usize> {
    let (_, _, end) = extract_extend_data(still, false)?;
    Ok(end)
}

/// Extract the original cover JPEG backup (`key = 65537`) from a vivo Live Photo MP4, if present.
pub fn extract_original_cover(movie: &[u8]) -> Result<Option<Vec<u8>>> {
    if !before_best_moment(movie).ends_with(MAGIC) {
        return Ok(None);
    }
    let footer = VivoFooter::parse(movie)?;
    let ext_start = footer_region_start(movie, &footer, true);
    let Some(stream) = VivoExtendStream::parse(movie, ext_start, true)? else {
        return Ok(None);
    };
    Ok(stream
        .get(STREAM_KEY_ORIGINAL_COVER)
        .map(|entry| entry.data.clone()))
}

/// Extract the vivo private HDR Gain Map (`key = 196609`) from a vivo JPEG/HEIF still, if present.
pub fn extract_hdr_gain_map(still: &[u8]) -> Result<Option<Vec<u8>>> {
    if !before_best_moment(still).ends_with(MAGIC) {
        return Ok(None);
    }
    let footer = VivoFooter::parse(still)?;
    let box_format = footer.prefix == b"vivoMediaExtInfovivo";
    let ext_start = footer_region_start(still, &footer, box_format);
    let Some(stream) = VivoExtendStream::parse(still, ext_start, box_format)? else {
        return Ok(None);
    };
    Ok(stream
        .get(STREAM_KEY_HDR_GAINMAP)
        .map(|entry| entry.data.clone()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VivoCoverTimeSource {
    /// `com.vivo.gallery.livePhoto.iosVersion` present. The Gallery 11.0.6.9 playback helper uses 0 ms.
    IosVersionZero,
    /// `com.vivo.gallery.livePhoto.newCoverTime` (milliseconds).
    NewCoverTimeMs,
    /// `com.android.camera.imageTime` (frame index converted using `fps`, default 30 or 60).
    ImageTimeFrameIndex { frame_index: u32, fps: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VivoCoverTime {
    pub time: MediaTime,
    pub source: VivoCoverTimeSource,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VivoDualPhoto {
    pub identifier: String,
    pub still_footer: VivoFooter,
    pub movie_footer: VivoFooter,
    pub still_streams: Vec<VivoExtendStreamEntry>,
    pub movie_streams: Vec<VivoExtendStreamEntry>,
    pub cover_time: Option<VivoCoverTime>,
    pub best_time_ms: Option<u32>,
    pub is_ios_version: bool,
}

fn json_u32(fields: &Map<String, Value>, key: &str) -> Option<u32> {
    fields
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
}

/// Resolve cover timestamp from vivo MP4 `MediaExtendInfo` fields following
/// `com.vivo.gallery` 11.0.6.9 (`oa0/j.java:h` & `yu/a.java:o`):
/// `iosVersion` -> `newCoverTime` (ms) -> `imageTime` (frame index at `fps`, default 30).
pub fn resolve_cover_time(
    movie_fields: &Map<String, Value>,
    video_fps_hint: Option<u32>,
) -> Result<Option<VivoCoverTime>> {
    if movie_fields.contains_key("com.vivo.gallery.livePhoto.iosVersion") {
        return Ok(Some(VivoCoverTime {
            time: MediaTime {
                value: 0,
                timescale: 1_000_000,
            },
            source: VivoCoverTimeSource::IosVersionZero,
        }));
    }
    if let Some(ms) = json_u32(movie_fields, "com.vivo.gallery.livePhoto.newCoverTime") {
        return Ok(Some(VivoCoverTime {
            time: MediaTime {
                value: i64::from(ms) * 1000,
                timescale: 1_000_000,
            },
            source: VivoCoverTimeSource::NewCoverTimeMs,
        }));
    }
    if let Some(frame_index) = json_u32(movie_fields, "com.android.camera.imageTime") {
        let fps = video_fps_hint.filter(|&f| f > 0).unwrap_or(30);
        let ms = frame_index_to_ms(frame_index, fps)?;
        return Ok(Some(VivoCoverTime {
            time: MediaTime {
                value: i64::from(ms) * 1000,
                timescale: 1_000_000,
            },
            source: VivoCoverTimeSource::ImageTimeFrameIndex { frame_index, fps },
        }));
    }
    Ok(None)
}

/// Parse a vivo dual-file Live Photo pair (JPEG or HEIF still + MP4 movie),
/// validating matching 28-byte identifiers, extracting any `MediaExtendStream` entries,
/// and resolving cover presentation time.
pub fn parse_vivo_pair(
    still: &[u8],
    movie: &[u8],
    video_fps_hint: Option<u32>,
) -> Result<VivoDualPhoto> {
    let still_footer = VivoFooter::parse(still)?;
    let movie_footer = VivoFooter::parse(movie)?;
    if still_footer.identifier != movie_footer.identifier {
        return Err(Error::IdentifierMismatch);
    }
    let still_boxed = still_footer.prefix == b"vivoMediaExtInfovivo";
    let still_ext_start = footer_region_start(still, &still_footer, still_boxed);
    let still_streams = VivoExtendStream::parse(still, still_ext_start, still_boxed)?
        .map_or_else(Vec::new, |s| s.entries);

    let movie_boxed = movie_footer.prefix == b"vivoMediaExtInfovivo";
    let movie_ext_start = footer_region_start(movie, &movie_footer, movie_boxed);
    let movie_streams = VivoExtendStream::parse(movie, movie_ext_start, movie_boxed)?
        .map_or_else(Vec::new, |s| s.entries);

    let is_ios_version = movie_footer
        .fields
        .contains_key("com.vivo.gallery.livePhoto.iosVersion");
    let cover_time = resolve_cover_time(&movie_footer.fields, video_fps_hint)?;
    let best_time_ms = json_u32(&movie_footer.fields, "com.vivo.gallery.livePhoto.bestTime");

    Ok(VivoDualPhoto {
        identifier: still_footer.identifier.clone(),
        still_footer,
        movie_footer,
        still_streams,
        movie_streams,
        cover_time,
        best_time_ms,
        is_ios_version,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VivoWriteOptions {
    /// Explicit frame index for `com.android.camera.imageTime`. If `None`, derived from
    /// `photo.presentation_time()` and `video_fps` (falling back to 0 when unknown).
    pub image_frame_index: Option<u32>,
    /// Optional explicit `com.vivo.gallery.livePhoto.newCoverTime` (milliseconds).
    pub new_cover_time_ms: Option<u32>,
    /// Nominal video FPS used when converting between milliseconds and `imageTime` (30 or 60).
    pub video_fps: u32,
    /// `MediaExtendInfo` JSON `version` field (default: `DEFAULT_VERSION = 2203`).
    pub version: u32,
    /// Optional non-zero `com.android.camera.joint.refocusAlgoSource` byte (59-byte tail).
    pub refocus_algo_source: Option<u8>,
    /// If true, embed the clean still JPEG into the MP4 `vivoMediaEStream` box under
    /// `STREAM_KEY_ORIGINAL_COVER` (65537, type 1) to support vivo Gallery cover restore.
    pub embed_original_cover: bool,
}

impl Default for VivoWriteOptions {
    fn default() -> Self {
        Self {
            image_frame_index: None,
            new_cover_time_ms: None,
            video_fps: 30,
            version: DEFAULT_VERSION,
            refocus_algo_source: None,
            embed_original_cover: false,
        }
    }
}

#[derive(Debug)]
pub struct ExperimentalVivoPair {
    pub files: Vec<OutputFile>,
    pub report: Value,
}

fn prepare_movie_for_append(original: &[u8]) -> Result<Vec<u8>> {
    let boxes = parse_boxes(original, 0..original.len()).map_err(|_| Error::InvalidResource)?;
    let is_vivo_metadata = |b: &liblivephoto_format::isobmff::BoxHeader| {
        let payload = &original[b.data_start..b.data_end];
        b.kind.as_bytes() == b"uuid"
            && (payload.starts_with(BOX_UUID_EXT_STREAM) || payload.starts_with(BOX_UUID_EXT_INFO))
    };
    // Drop superseded tail boxes. Keep the offsets of any following boxes when
    // vivo metadata occurs inside the movie instead.
    let last = boxes
        .iter()
        .rposition(|b| !is_vivo_metadata(b))
        .ok_or(Error::InvalidResource)?;
    let mut movie = original[..boxes[last].data_end].to_vec();
    for b in &boxes[..=last] {
        if is_vivo_metadata(b) {
            movie[b.box_start + 4..b.box_start + 8].copy_from_slice(b"free");
        }
        // A size-zero last box would absorb appended boxes. Materialize its size.
        if original[b.box_start..b.box_start + 4] == [0; 4] {
            let size = u32::try_from(b.data_end - b.box_start).map_err(|_| Error::InputLimit)?;
            movie[b.box_start..b.box_start + 4].copy_from_slice(&size.to_be_bytes());
        }
    }
    Ok(movie)
}

fn collect_unmapped_files(
    photo: &MotionPhoto<'_>,
    unmapped: UnmappedPolicy,
    files: &mut Vec<OutputFile>,
) -> Result<(Vec<crate::ResourceId>, Vec<crate::ResourceId>)> {
    let extras = photo
        .resources()
        .filter(|r| {
            r.id != photo.still().id && r.id != photo.motion_video().id && r.parent.is_none()
        })
        .collect::<Vec<_>>();
    if !extras.is_empty() && unmapped == UnmappedPolicy::Reject {
        return Err(Error::ConversionBlocked(vec![
            "vivo experiment requires an explicit policy for independent auxiliary resources"
                .into(),
        ]));
    }
    let mut sidecars = Vec::new();
    let mut dropped = Vec::new();
    for r in extras {
        if unmapped == UnmappedPolicy::PreserveSidecars {
            let mut bytes = Vec::new();
            photo.extract(r, &mut bytes)?;
            sidecars.push(r.id);
            files.push(OutputFile {
                role: r.role,
                mime: r.mime.clone(),
                bytes,
                sidecar_for: Some(r.id),
            });
        } else {
            dropped.push(r.id);
        }
    }
    Ok((sidecars, dropped))
}

/// Write a vivo dual-file Live Photo pair without requiring a reference profile.
/// Emits `version: 2203` `MediaExtendInfo` trailers and optionally embeds the original
/// cover JPEG into MP4 `vivoMediaEStream` (`key = 65537, type = 1`).
pub fn write_vivo_pair_minimal(
    photo: &MotionPhoto<'_>,
    identifier: &str,
    options: &VivoWriteOptions,
    unmapped: UnmappedPolicy,
) -> Result<ExperimentalVivoPair> {
    photo.validate()?;
    if photo.still().mime != "image/jpeg" {
        return Err(invalid(
            "minimal vivo pair writer currently requires a JPEG still",
        ));
    }
    if options.video_fps == 0 {
        return Err(invalid("video_fps must be non-zero"));
    }
    let frame_index = match options.image_frame_index {
        Some(idx) => idx,
        None => match photo.presentation_time() {
            Some(t) if t.value >= 0 => {
                let ms = ((i128::from(t.value) * 1000) / i128::from(t.timescale))
                    .try_into()
                    .map_err(|_| Error::InvalidPresentation)?;
                ms_to_frame_index(ms, options.video_fps)?
            }
            _ => 0,
        },
    };

    let mut still_fields = Map::new();
    still_fields.insert("version".into(), json!(options.version));
    still_fields.insert("com.android.camera.livephoto".into(), json!(identifier));
    if let Some(src) = options.refocus_algo_source {
        still_fields.insert(
            "com.android.camera.joint.refocusAlgoSource".into(),
            json!(src),
        );
    }
    let still_footer = VivoFooter {
        fields: still_fields,
        identifier: identifier.into(),
        prefix: b"vivo".to_vec(),
        refocus_algo_source: options.refocus_algo_source,
        legacy_tail_only: false,
        start: 0,
    };

    let mut movie_fields = Map::new();
    movie_fields.insert("version".into(), json!(options.version));
    movie_fields.insert("com.android.camera.livephoto".into(), json!(identifier));
    movie_fields.insert("com.android.camera.imageTime".into(), json!(frame_index));
    if let Some(ms) = options.new_cover_time_ms {
        movie_fields.insert("com.vivo.gallery.livePhoto.newCoverTime".into(), json!(ms));
    }
    if let Some(src) = options.refocus_algo_source {
        movie_fields.insert(
            "com.android.camera.joint.refocusAlgoSource".into(),
            json!(src),
        );
    }
    let movie_footer = VivoFooter {
        fields: movie_fields,
        identifier: identifier.into(),
        prefix: b"vivoMediaExtInfovivo".to_vec(),
        refocus_algo_source: options.refocus_algo_source,
        legacy_tail_only: false,
        start: 0,
    };

    let ComposedPair {
        files,
        sidecars,
        dropped,
        cover_time,
    } = compose_vivo_pair(
        photo,
        &still_footer,
        &movie_footer,
        Some(options.video_fps),
        unmapped,
        |still| {
            if options.embed_original_cover {
                VivoExtendStream::encode_box(&[VivoExtendStreamEntry {
                    key: STREAM_KEY_ORIGINAL_COVER,
                    stream_type: 1,
                    data: still.to_vec(),
                }])
            } else {
                Ok(Vec::new())
            }
        },
    )?;
    Ok(ExperimentalVivoPair {
        files,
        report: json!({
            "schema_version": 2,
            "mode": "minimal_reference_free",
            "version": options.version,
            "target_consumer": "com.vivo.gallery 3.2.10.3 / 11.0.6.9 (static evidence; device run unverified)",
            "experimental": true,
            "source_time": crate::conversion::time_json(photo.presentation_time()),
            "image_frame_index": frame_index,
            "video_fps": options.video_fps,
            "resolved_cover_time": cover_time.map(|cover| json!({
                "time": crate::conversion::time_json(Some(cover.time)),
                "source": match cover.source {
                    VivoCoverTimeSource::NewCoverTimeMs => json!("new_cover_time_ms"),
                    VivoCoverTimeSource::IosVersionZero => json!("ios_version_zero"),
                    VivoCoverTimeSource::ImageTimeFrameIndex { frame_index, fps } =>
                        json!({"image_time_frame_index": {"frame_index": frame_index, "fps": fps}}),
                },
            })),
            "embed_original_cover": options.embed_original_cover,
            "encoded_movie_payloads_equal": true,
            "encoded_still_payloads_equal": true,
            "sidecars": sidecars.iter().map(|id| id.0).collect::<Vec<_>>(),
            "explicitly_dropped": dropped.iter().map(|id| id.0).collect::<Vec<_>>(),
        }),
    })
}

struct ComposedPair {
    files: Vec<OutputFile>,
    sidecars: Vec<crate::ResourceId>,
    dropped: Vec<crate::ResourceId>,
    cover_time: Option<VivoCoverTime>,
}

fn compose_vivo_pair(
    photo: &MotionPhoto<'_>,
    still_footer: &VivoFooter,
    movie_footer: &VivoFooter,
    fps_hint: Option<u32>,
    unmapped: UnmappedPolicy,
    stream_box: impl FnOnce(&[u8]) -> Result<Vec<u8>>,
) -> Result<ComposedPair> {
    let (source_still, items) = crate::jpeg_write::prepare_motion_still(photo.still_bytes()?)?;
    let body_end = still_media_end(source_still)?;
    let (raw_still, items) = if body_end == source_still.len() {
        (source_still, items)
    } else {
        crate::jpeg_write::prepare_motion_still(&source_still[..body_end])?
    };
    let clean_still = crate::jpeg_write::write_still_xmp(
        raw_still,
        &items,
        photo.asset().layout == crate::PhysicalLayout::PairedFiles,
    )?;
    let mut still = clean_still.clone();
    still.extend_from_slice(&still_footer.encode()?);

    let original = photo.motion_video_bytes()?;
    let mut movie = prepare_movie_for_append(original)?;
    movie.extend_from_slice(&stream_box(&clean_still)?);
    movie.extend_from_slice(
        &make_box(
            liblivephoto_format::FourCC::new(*b"uuid"),
            &movie_footer.encode()?,
        )
        .map_err(|_| Error::InvalidResource)?,
    );

    if crate::apple::media_payloads(original)? != crate::apple::media_payloads(&movie)? {
        return Err(Error::InvalidResource);
    }
    let parsed = parse_vivo_pair(&still, &movie, fps_hint)?;
    if crate::jpeg_write::encoded_payload(raw_still)?
        != crate::jpeg_write::encoded_payload(&still[..parsed.still_footer.start])?
    {
        return Err(Error::InvalidStill);
    }
    MotionPhoto::parse(
        Input::Parts {
            still: &still,
            movie: &movie,
            presentation: parsed.cover_time.as_ref().map(|c| c.time),
        },
        ParseOptions::compatible(),
    )?;

    let mut files = vec![
        OutputFile {
            role: ResourceRole::PrimaryStill,
            mime: "image/jpeg".into(),
            bytes: still,
            sidecar_for: None,
        },
        OutputFile {
            role: ResourceRole::PrimaryMotionVideo,
            mime: photo.motion_video().mime.clone(),
            bytes: movie,
            sidecar_for: None,
        },
    ];
    let (sidecars, dropped) = collect_unmapped_files(photo, unmapped, &mut files)?;
    Ok(ComposedPair {
        files,
        sidecars,
        dropped,
        cover_time: parsed.cover_time,
    })
}

/// Experimental defaults taken from a caller-supplied JPEG and MP4 vivo pair.
#[derive(Debug, Clone)]
pub struct VivoPairProfile {
    pub schema_version: u32,
    pub name: String,
    pub still_footer: VivoFooter,
    pub movie_footer: VivoFooter,
    /// Optional reference stream UUID. Clear this field to produce a pair with
    /// just the reference footers.
    pub stream_box: Option<Vec<u8>>,
}

impl VivoPairProfile {
    /// Read paired footers and the optional stream box from one reference pair.
    pub fn from_reference(name: String, still: &[u8], movie: &[u8]) -> Result<Self> {
        let reference = MotionPhoto::parse(
            Input::Parts {
                still,
                movie,
                presentation: None,
            },
            ParseOptions::compatible(),
        )?;
        if reference.still().mime != "image/jpeg" || name.trim().is_empty() {
            return Err(invalid("vivo reference requires a name and a JPEG still"));
        }
        let pair = parse_vivo_pair(still, movie, None)?;
        if pair.still_footer.prefix != b"vivo"
            || pair.movie_footer.prefix != b"vivoMediaExtInfovivo"
            || !liblivephoto_format::jpeg_image_end(still, 0)
                .is_ok_and(|end| end <= pair.still_footer.start)
        {
            return Err(invalid("invalid vivo reference footer placement"));
        }
        let boxes = parse_boxes(movie, 0..movie.len()).map_err(|_| Error::InvalidResource)?;
        if !boxes.last().is_some_and(|entry| {
            entry.kind.as_bytes() == b"uuid" && entry.data_start == pair.movie_footer.start
        }) {
            return Err(invalid("reference footer must occupy the terminal UUID"));
        }
        let mut streams = boxes.iter().filter(|entry| {
            entry.kind.as_bytes() == b"uuid"
                && movie[entry.data_start..entry.data_end].starts_with(BOX_UUID_EXT_STREAM)
        });
        let stream_box = streams
            .next()
            .map(|entry| movie[entry.box_range()].to_vec());
        if streams.next().is_some() {
            return Err(invalid("reference movie includes multiple stream UUIDs"));
        }
        if let Some(bytes) = stream_box.as_deref() {
            validate_reference_stream(bytes)?;
        }
        Ok(Self {
            schema_version: 1,
            name,
            still_footer: pair.still_footer,
            movie_footer: pair.movie_footer,
            stream_box,
        })
    }
}

fn validate_reference_stream(bytes: &[u8]) -> Result<()> {
    let entries = parse_boxes(bytes, 0..bytes.len()).map_err(|_| Error::InvalidResource)?;
    let [entry] = entries.as_slice() else {
        return Err(invalid("expected one reference stream UUID"));
    };
    if entry.kind.as_bytes() != b"uuid"
        || !bytes[entry.data_start..entry.data_end].starts_with(BOX_UUID_EXT_STREAM)
        || !VivoExtendStream::parse(bytes, bytes.len(), true)?
            .is_some_and(|stream| stream.boxed && stream.start == 0)
    {
        return Err(invalid("invalid reference stream UUID"));
    }
    Ok(())
}

/// Write a JPEG and MP4 vivo pair with the reference footers as defaults.
/// Preserve unknown source fields. Write the supplied identifier and frame index
/// to both footers. A stream box present in the profile is copied as opaque data.
pub fn write_vivo_pair(
    photo: &MotionPhoto<'_>,
    profile: &VivoPairProfile,
    identifier: &str,
    image_frame_index: u32,
    unmapped: UnmappedPolicy,
) -> Result<ExperimentalVivoPair> {
    photo.validate()?;
    if profile.schema_version != 1
        || profile.name.trim().is_empty()
        || photo.still().mime != "image/jpeg"
        || profile.still_footer.prefix != b"vivo"
        || profile.movie_footer.prefix != b"vivoMediaExtInfovivo"
    {
        return Err(invalid(
            "vivo writer requires a named version-1 profile and a JPEG still",
        ));
    }
    if let Some(bytes) = profile.stream_box.as_deref() {
        validate_reference_stream(bytes)?;
    }
    let rewrite = |reference: &VivoFooter, data: &[u8], boxed| -> Result<VivoFooter> {
        let (source, _, _) = extract_extend_data(data, boxed)?;
        let mut footer = reference.clone();
        if let Some(source) = source {
            footer.fields.extend(source.fields);
        }
        footer.legacy_tail_only = false;
        footer.identifier = identifier.into();
        footer
            .fields
            .entry("version")
            .or_insert_with(|| json!(DEFAULT_VERSION));
        footer
            .fields
            .insert("com.android.camera.livephoto".into(), json!(identifier));
        footer.fields.insert(
            "com.android.camera.imageTime".into(),
            json!(image_frame_index),
        );
        Ok(footer)
    };
    let still_footer = rewrite(&profile.still_footer, photo.still_bytes()?, false)?;
    let movie_footer = rewrite(&profile.movie_footer, photo.motion_video_bytes()?, true)?;
    let ComposedPair {
        files,
        sidecars,
        dropped,
        ..
    } = compose_vivo_pair(photo, &still_footer, &movie_footer, None, unmapped, |_| {
        Ok(profile.stream_box.clone().unwrap_or_default())
    })?;
    Ok(ExperimentalVivoPair {
        files,
        report: json!({
            "schema_version": 1,
            "profile": profile.name,
            "target_consumer": "unverified",
            "experimental": true,
            "source_time": crate::conversion::time_json(photo.presentation_time()),
            "caller_asserted_frame_index": image_frame_index,
            "time_mapping_verified": false,
            "encoded_movie_payloads_equal": true,
            "encoded_still_payloads_equal": true,
            "sidecars": sidecars.iter().map(|id| id.0).collect::<Vec<_>>(),
            "explicitly_dropped": dropped.iter().map(|id| id.0).collect::<Vec<_>>(),
        }),
    })
}

/// Options for writing a vivo single-file Android Motion Photo 1.0 JPEG
/// (`com.vivo.gallery` 11.0.6.9 `MotionPhotoMuxer` + `yu/a.java:a()` + `z60/n.java:c()` profile).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VivoSingleFileOptions {
    /// `VCamera:VMotionPhotoVersion` (default: `Some(1)`).
    pub motion_photo_version: Option<i64>,
    /// `VCamera:VMotionPhotoSource` (default: `Some(1)`).
    pub motion_photo_source: Option<i64>,
    /// `VCamera:VMediaKitVersion` (default: `Some("1.0.0.9")`).
    pub media_kit_version: Option<String>,
    /// If true, append a `uuid("vivoMediaExtInfo")` box to the embedded MP4
    /// (matching `yu/a.java:a()` and observed vivo single-file samples).
    pub append_video_ext_info: bool,
    /// If true (default) and `append_video_ext_info` is enabled, mirror vivo's
    /// `transferPicExtendData` (`z60/n.java:c()`): migrate any `MediaExtendStream`
    /// (e.g. `196609` HDR Gain Map) and `MediaExtendInfo` fields from the source still
    /// and movie into the embedded MP4's `uuid("vivoMediaEStream")` + `uuid("vivoMediaExtInfo")`
    /// boxes while stripping stale dual-file/rotation keys.
    pub transfer_still_extend_data: bool,
    /// 28-byte ASCII `com.android.camera.livephoto` flag written into the embedded MP4
    /// `uuid("vivoMediaExtInfo")` box (default: `SINGLE_FILE_GALLERY_ID`).
    pub livephoto_flag: String,
    /// `MediaExtendInfo` JSON `version` field (default: `DEFAULT_VERSION = 2203`).
    pub ext_info_version: u32,
}

impl Default for VivoSingleFileOptions {
    fn default() -> Self {
        Self {
            motion_photo_version: Some(1),
            motion_photo_source: Some(1),
            media_kit_version: Some(DEFAULT_MEDIA_KIT_VERSION.into()),
            append_video_ext_info: true,
            transfer_still_extend_data: true,
            livephoto_flag: SINGLE_FILE_GALLERY_ID.into(),
            ext_info_version: DEFAULT_VERSION,
        }
    }
}

const STALE_SINGLE_FILE_KEYS: &[&str] = &[
    "com.android.camera.imageTime",
    "com.vivo.gallery.livePhoto.iosVersion",
    "com.vivo.gallery.livePhoto.otherPhone.MotionRotationOffset",
    "com.vivo.gallery.livePhoto.otherPhone.MotionRotationCheck",
    "com.vivo.gallery.livePhoto.rotationOffset",
    "com.vivo.gallery.livePhoto.rotationCheck",
];

fn merge_extend_streams(
    still_streams: &[VivoExtendStreamEntry],
    movie_streams: &[VivoExtendStreamEntry],
) -> Vec<VivoExtendStreamEntry> {
    let mut merged = Vec::with_capacity(still_streams.len() + movie_streams.len());
    for entry in still_streams {
        if !movie_streams.iter().any(|m| m.key == entry.key) {
            merged.push(entry.clone());
        }
    }
    for entry in movie_streams {
        merged.push(entry.clone());
    }
    merged
}

/// Write a vivo-profile single-file Android Motion Photo 1.0 JPEG.
///
/// Mirrors `com.vivo.gallery` 11.0.6.9 (`a80/a.java`, `a80/c.java`, `yu/a.java:a()`, `z60/n.java:c()`):
/// - Strips the vivo trailer and keeps still resources such as an appended GainMap;
/// - Optionally migrates JPEG/MP4 `MediaExtendStream` (e.g. `196609` HDR Gain Map) and
///   `MediaExtendInfo` into the embedded MP4's `uuid("vivoMediaEStream")` + `uuid("vivoMediaExtInfo")`;
/// - Writes standard `Camera:MotionPhoto="1"`, `MotionPhotoVersion="1"`,
///   `MotionPhotoPresentationTimestampUs`, and `Container:Directory` (preserving any
///   still-owned auxiliary items such as `GainMap`, and syncing/stripping EXIF Tag 700 XMP);
/// - Adds `http://ns.vivo.com/photos/1.0/camera/` (`VCamera:VMotionPhotoVersion`,
///   `VCamera:VMotionPhotoSource`, `VCamera:VMediaKitVersion`).
pub fn write_vivo_single_file(
    photo: &MotionPhoto<'_>,
    options: &VivoSingleFileOptions,
    unmapped: UnmappedPolicy,
) -> Result<ExperimentalVivoPair> {
    photo.validate()?;
    if photo.still().mime != "image/jpeg" {
        return Err(invalid("vivo single-file writer requires a JPEG still"));
    }
    // Remove the previous embedded movie before reading still extension data.
    let (raw_still, items) = crate::jpeg_write::prepare_motion_still(photo.still_bytes()?)?;
    let original_movie = photo.motion_video_bytes()?;
    let (still_footer, still_streams, body_end) = extract_extend_data(raw_still, false)?;
    let (raw_still, items) = if body_end < raw_still.len() {
        crate::jpeg_write::prepare_motion_still(&raw_still[..body_end])?
    } else {
        (raw_still, items)
    };
    let (movie_footer, movie_streams, _) = extract_extend_data(original_movie, true)?;

    let effective_time = photo.presentation_time();

    let transferred_still_stream_keys: Vec<u32> =
        still_streams.iter().map(|entry| entry.key).collect();
    let mut merged_movie_stream_keys: Vec<u32> = Vec::new();

    let mut movie = if options.append_video_ext_info {
        let mut m = prepare_movie_for_append(original_movie)?;
        let mut fields = Map::new();
        if options.transfer_still_extend_data {
            let merged_streams = merge_extend_streams(&still_streams, &movie_streams);
            merged_movie_stream_keys = merged_streams.iter().map(|entry| entry.key).collect();
            if !merged_streams.is_empty() {
                m.extend_from_slice(&VivoExtendStream::encode_box(&merged_streams)?);
            }
            if let Some(ref sf) = still_footer {
                fields.extend(sf.fields.clone());
            }
            if let Some(ref mf) = movie_footer {
                fields.extend(mf.fields.clone());
            }
            for stale in STALE_SINGLE_FILE_KEYS {
                fields.remove(*stale);
            }
        }
        fields.insert("version".into(), json!(options.ext_info_version));
        fields.insert(
            "com.android.camera.livephoto".into(),
            json!(options.livephoto_flag),
        );
        let footer = VivoFooter {
            fields,
            identifier: options.livephoto_flag.clone(),
            prefix: b"vivoMediaExtInfovivo".to_vec(),
            refocus_algo_source: None,
            legacy_tail_only: false,
            start: 0,
        };
        m.extend_from_slice(
            &make_box(
                liblivephoto_format::FourCC::new(*b"uuid"),
                &footer.encode()?,
            )
            .map_err(|_| Error::InvalidResource)?,
        );
        m
    } else {
        original_movie.to_vec()
    };

    if crate::apple::media_payloads(original_movie)? != crate::apple::media_payloads(&movie)? {
        return Err(Error::InvalidResource);
    }

    let vivo_xmp = VivoXmpMetadata {
        motion_photo_version: options.motion_photo_version,
        motion_photo_source: options.motion_photo_source,
        media_kit_version: options.media_kit_version.clone(),
    };
    let description = crate::jpeg_write::android_jpeg_description(
        movie.len(),
        &photo.motion_video().mime,
        effective_time,
        &items,
        &vivo_xmp.xmp_attributes(),
    )?;
    let still = crate::jpeg_write::write_xmp(
        raw_still,
        &description,
        photo.asset().layout == crate::PhysicalLayout::PairedFiles,
    )?;
    if crate::jpeg_write::encoded_payload(raw_still)? != crate::jpeg_write::encoded_payload(&still)?
    {
        return Err(Error::InvalidStill);
    }

    let mut combined = Vec::with_capacity(still.len() + movie.len());
    combined.extend_from_slice(&still);
    combined.append(&mut movie);

    let reparsed = MotionPhoto::parse(Input::SingleFile(&combined), ParseOptions::strict())?;
    if reparsed.vivo_xmp()?.unwrap_or_default() != vivo_xmp {
        return Err(invalid("round-trip VCamera XMP mismatch"));
    }
    if reparsed.motion_video_bytes()? != &combined[still.len()..] {
        return Err(Error::InvalidResource);
    }
    crate::conversion::check_time(effective_time, reparsed.presentation_time())?;
    if options.append_video_ext_info {
        let mf = VivoFooter::parse(reparsed.motion_video_bytes()?)?;
        if mf.identifier != options.livephoto_flag {
            return Err(invalid("round-trip embedded MP4 vivoMediaExtInfo mismatch"));
        }
    }
    // The promoted writer guarantees the strict host layout: one JPEG, the
    // embedded movie ending at EOF, no undeclared tail bytes and no legacy
    // MicroVideo mix. Enforce it internally so callers and tests can rely on
    // the same report the Xiaomi target asserts.
    let invariants = reparsed.layout_invariants()?;
    if !invariants.is_canonical_single_file() {
        return Err(Error::UnsupportedLayout(
            "vivo single-file output is not a canonical single file",
        ));
    }
    if invariants.legacy_micro_video_fields {
        return Err(invalid(
            "vivo single-file output declares legacy MicroVideo fields",
        ));
    }

    let mut files = vec![OutputFile {
        role: ResourceRole::PrimaryStill,
        mime: "image/jpeg".into(),
        bytes: combined,
        sidecar_for: None,
    }];
    let (sidecars, dropped) = collect_unmapped_files(photo, unmapped, &mut files)?;
    Ok(ExperimentalVivoPair {
        files,
        report: json!({
            "schema_version": 2,
            "mode": "single_file_android_v1_vivo_profile",
            "target_consumer": "com.vivo.gallery 11.0.6.9 (static evidence + vivo S60 sample layout; device import unverified)",
            "experimental": true,
            "source_time": crate::conversion::time_json(photo.presentation_time()),
            "written_time": crate::conversion::time_json(effective_time),
            "vivo_xmp": {
                "motion_photo_version": vivo_xmp.motion_photo_version,
                "motion_photo_source": vivo_xmp.motion_photo_source,
                "media_kit_version": vivo_xmp.media_kit_version,
            },
            "append_video_ext_info": options.append_video_ext_info,
            "transfer_still_extend_data": options.transfer_still_extend_data,
            "transferred_still_stream_keys": transferred_still_stream_keys,
            "merged_movie_stream_keys": merged_movie_stream_keys,
            "livephoto_flag": options.livephoto_flag,
            "ext_info_version": options.ext_info_version,
            "encoded_movie_payloads_equal": true,
            "encoded_still_payloads_equal": true,
            "sidecars": sidecars.iter().map(|id| id.0).collect::<Vec<_>>(),
            "explicitly_dropped": dropped.iter().map(|id| id.0).collect::<Vec<_>>(),
        }),
    })
}
