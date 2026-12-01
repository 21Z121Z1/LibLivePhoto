//! Experimental OPlus / ColorOS single-file JPEG Live Photo writer.
//!
//! Format layout is grounded in real ColorOS device samples (OPPO Find X8 Ultra,
//! OPPO Find X9 / Find X9 Ultra ColorOS 16, OnePlus 16, and ColorOS-converted
//! QuickTime Live Photo JPEGs), Android Motion Photo 1.0, CIPA DC-007 MPF,
//! and EXIF 2.32.
use crate::{
    MediaTime, MotionPhoto, MotionPhotoReadError as Error, OutputFile, ParseOptions, ResourceRole,
    UnmappedPolicy,
};
use serde_json::{json, Value};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct OplusXmpMetadata {
    pub olive_photo_version: Option<i64>,
    pub video_length: Option<u64>,
    pub primary_presentation_timestamp_us: Option<i64>,
    pub motion_photo_owner: Option<String>,
    pub video_start_us: Option<i64>,
    pub video_end_us: Option<i64>,
    pub motion_photo_enable: Option<bool>,
    pub motion_photo_sound_enable: Option<bool>,
    pub motion_photo_editor_flag: Option<i32>,
}

impl OplusXmpMetadata {
    fn xmp_attributes(&self) -> String {
        let namespace = crate::jpeg_write::OPLUS_CAMERA;
        let mut attributes = format!(r#" xmlns:OpCamera="{namespace}""#);
        let fields = [
            (
                "OLivePhotoVersion",
                self.olive_photo_version.map(|v| v.to_string()),
            ),
            ("VideoLength", self.video_length.map(|v| v.to_string())),
            (
                "MotionPhotoPrimaryPresentationTimestampUs",
                self.primary_presentation_timestamp_us
                    .map(|v| v.to_string()),
            ),
            ("MotionPhotoOwner", self.motion_photo_owner.clone()),
            (
                "MotionPhotoVideoStart",
                self.video_start_us.map(|v| v.to_string()),
            ),
            (
                "MotionPhotoVideoEnd",
                self.video_end_us.map(|v| v.to_string()),
            ),
            (
                "MotionPhotoEnable",
                self.motion_photo_enable.map(|v| v.to_string()),
            ),
            (
                "MotionPhotoSoundEnable",
                self.motion_photo_sound_enable.map(|v| v.to_string()),
            ),
            (
                "MotionPhotoEditorFlag",
                self.motion_photo_editor_flag.map(|v| v.to_string()),
            ),
        ];
        for (name, value) in fields {
            if let Some(value) = value {
                let value = quick_xml::escape::escape(&value);
                attributes.push_str(&format!(r#" OpCamera:{name}="{value}""#));
            }
        }
        attributes
    }
}

type Result<T> = std::result::Result<T, Error>;

/// Bit 23 (`8388608`) in OPlus EXIF `UserComment` decimal tagflags marks an OLive Motion Photo.
pub const OPLUS_TAGFLAG_OLIVE: u64 = 0x0080_0000;
/// Bit 29 (`536870912`) in OPlus EXIF `UserComment` tagflags marks OPlus UltraHDR routing.
pub const OPLUS_TAGFLAG_ULTRA_HDR: u64 = 0x2000_0000;
/// Bit 21 (`2097152`) in OPlus EXIF `UserComment` tagflags marks ISO UltraHDR routing.
pub const OPLUS_TAGFLAG_ISO_ULTRA_HDR: u64 = 0x0020_0000;
/// Bit 18 (`262144`) in OPlus EXIF `UserComment` tagflags marks Local HDR routing.
pub const OPLUS_TAGFLAG_LOCAL_HDR: u64 = 0x0004_0000;
/// Default `OpCamera:OLivePhotoVersion` observed across ColorOS 15/16 JPEG Live Photos.
pub const DEFAULT_OLIVE_PHOTO_VERSION: i64 = 2;
/// Default `OpCamera:MotionPhotoOwner` value observed on ColorOS device samples.
pub const DEFAULT_MOTION_PHOTO_OWNER: &str = "oplus";
/// Default EXIF 8-byte ASCII character-code prefix for `UserComment` (`0x9286`).
const EXIF_ASCII_PREFIX: &[u8; 8] = b"ASCII\0\0\0";
/// RDF namespace used when a synthesized XMP packet has nowhere to inherit one.
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// Maximum XMP packet length accepted inside a JPEG APP1 segment by the OPPO
/// OLive writer.
///
/// The Gallery SDK writer (`OLIVE.JpegOLiveWriter`, `ki/a.c()` in the
/// ColorOS 17024084 APK) refuses to build an APP1 XMP segment whose packet is
/// larger than 65502 bytes and fails the whole write. The limit keeps the
/// complete APP1 marker segment inside the 65535-byte JPEG ceiling; this
/// writer returns a `ConversionBlocked` error instead of truncating the XMP.
pub const MAX_APP1_XMP_PACKET_LEN: usize = 65_502;

/// Known OPlus EXIF `UserComment` tagflag prefixes, ordered longest-first.
pub const OPLUS_TAGFLAG_PREFIXES: &[&str] =
    &["ASCIIOplus_", "ASCIIoppo_", "Oplus_", "oplus_", "oppo_"];

fn invalid(message: &'static str) -> Error {
    Error::MetadataMismatch(message)
}

/// Parsed OPlus EXIF `UserComment` tagflags token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OplusTagFlags {
    /// True when the raw EXIF `UserComment` began with the 8-byte `ASCII\0\0\0` header.
    pub has_exif_ascii_header: bool,
    /// Matched prefix (e.g. `"oplus_"`, `"Oplus_"`, `"ASCIIOplus_"`).
    pub prefix: String,
    /// Original decimal digit width (preserved when zero-padded).
    pub digit_count: usize,
    /// Parsed 64-bit bitmask value.
    pub flags: u64,
    /// Byte range of `<prefix><digits>` within the raw `UserComment` slice.
    pub token_start: usize,
    pub token_end: usize,
}

impl OplusTagFlags {
    /// Returns true if bit 23 (`OPLUS_TAGFLAG_OLIVE`) is set.
    pub fn has_olive_flag(&self) -> bool {
        (self.flags & OPLUS_TAGFLAG_OLIVE) != 0
    }
}

/// Parse an OPlus decimal tagflag token from raw EXIF `UserComment` bytes.
///
/// Accepts both standard EXIF `ASCII\0\0\0`-prefixed values and bare ASCII bytes
/// (with or without trailing NULs) as observed across ColorOS camera and transfer outputs.
pub fn parse_oplus_tagflags(raw: &[u8]) -> Option<OplusTagFlags> {
    let has_exif_ascii_header = raw.starts_with(EXIF_ASCII_PREFIX);
    let search_start = if has_exif_ascii_header {
        EXIF_ASCII_PREFIX.len()
    } else {
        0
    };
    let body = raw.get(search_start..)?;

    for &prefix in OPLUS_TAGFLAG_PREFIXES {
        let needle = prefix.as_bytes();
        let Some(rel) = body.windows(needle.len()).position(|w| w == needle) else {
            continue;
        };
        let digits_start = rel + needle.len();
        let digits_len = body[digits_start..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits_len == 0 {
            continue;
        }
        let digit_str = std::str::from_utf8(&body[digits_start..digits_start + digits_len]).ok()?;
        let flags = digit_str.parse::<u64>().ok()?;
        return Some(OplusTagFlags {
            has_exif_ascii_header,
            prefix: prefix.to_owned(),
            digit_count: digits_len,
            flags,
            token_start: search_start + rel,
            token_end: search_start + digits_start + digits_len,
        });
    }
    None
}

/// Format an OPlus `UserComment` with `OPLUS_TAGFLAG_OLIVE` (`bit 23`) set.
///
/// When `raw` already contains an OPlus tagflag token, preserves all existing bits,
/// the original prefix, surrounding bytes, and zero-padding width while setting bit 23.
/// Otherwise returns a standard EXIF `ASCII\0\0\0oplus_8388608` payload.
pub fn merge_olive_tagflag(raw: Option<&[u8]>) -> Vec<u8> {
    if let Some(existing) = raw {
        if let Some(parsed) = parse_oplus_tagflags(existing) {
            return rewrite_oplus_tagflags(existing, &parsed, parsed.flags | OPLUS_TAGFLAG_OLIVE);
        }
    }

    let mut out = EXIF_ASCII_PREFIX.to_vec();
    out.extend_from_slice(format!("oplus_{OPLUS_TAGFLAG_OLIVE}").as_bytes());
    out
}

/// Clear bit 23 (`OPLUS_TAGFLAG_OLIVE`) from an OPlus decimal tagflag token.
///
/// Returns `None` when `raw` has no OPlus tagflag token or bit 23 is already
/// clear, so callers can leave the `UserComment` untouched. Existing bits, the
/// original prefix, zero padding and surrounding bytes are preserved.
pub(crate) fn clear_olive_tagflag(raw: &[u8]) -> Option<Vec<u8>> {
    let parsed = parse_oplus_tagflags(raw)?;
    if !parsed.has_olive_flag() {
        return None;
    }
    Some(rewrite_oplus_tagflags(
        raw,
        &parsed,
        parsed.flags & !OPLUS_TAGFLAG_OLIVE,
    ))
}

/// Rewrite the parsed decimal token in place with `flags`, keeping the prefix
/// and zero-padding width of the original token.
fn rewrite_oplus_tagflags(existing: &[u8], parsed: &OplusTagFlags, flags: u64) -> Vec<u8> {
    let digits = flags.to_string();
    let pad = parsed.digit_count.saturating_sub(digits.len());
    let mut replacement = String::with_capacity(parsed.prefix.len() + pad + digits.len());
    replacement.push_str(&parsed.prefix);
    for _ in 0..pad {
        replacement.push('0');
    }
    replacement.push_str(&digits);

    let mut out = Vec::with_capacity(
        existing.len() - (parsed.token_end - parsed.token_start) + replacement.len(),
    );
    out.extend_from_slice(&existing[..parsed.token_start]);
    out.extend_from_slice(replacement.as_bytes());
    out.extend_from_slice(&existing[parsed.token_end..]);
    out
}

/// Controls how `write_oplus_jpeg` updates EXIF `UserComment` (`0x9286`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OplusUserCommentPolicy {
    /// Bitwise-OR `OPLUS_TAGFLAG_OLIVE` into an existing OPlus tagflag, or write
    /// `ASCII\0\0\0oplus_8388608` when absent or non-OPlus.
    #[default]
    MergeOrSet,
    /// Only patch EXIF `UserComment` when an OPlus tagflag already exists; leave
    /// missing or non-OPlus comments untouched.
    MergeExistingOnly,
    /// Do not modify EXIF `UserComment`.
    Skip,
}

/// Options for writing an experimental OPlus / ColorOS single-file JPEG Live Photo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OplusJpegOptions {
    /// `OpCamera:OLivePhotoVersion` (default: `2`).
    pub olive_photo_version: i64,
    /// `OpCamera:MotionPhotoOwner` (default: `Some("oplus")`).
    pub motion_photo_owner: Option<String>,
    /// Optional `OpCamera:MotionPhotoVideoStart` (microseconds).
    pub video_start_us: Option<i64>,
    /// Optional `OpCamera:MotionPhotoVideoEnd` (microseconds).
    pub video_end_us: Option<i64>,
    /// Optional `OpCamera:MotionPhotoEnable`.
    pub motion_photo_enable: Option<bool>,
    /// Optional `OpCamera:MotionPhotoSoundEnable`.
    pub motion_photo_sound_enable: Option<bool>,
    /// Optional `OpCamera:MotionPhotoEditorFlag`.
    pub motion_photo_editor_flag: Option<i32>,
    /// Policy for updating EXIF `UserComment` (`0x9286`).
    pub user_comment: OplusUserCommentPolicy,
    /// Ensure a compliant Big-Endian MPF v0100 segment exists (creating a 1-entry
    /// still-only MPF when absent; preserving existing multi-image/GainMap MPF).
    pub ensure_mpf: bool,
    /// Order EXIF, XMP, and MPF in that sequence while remapping MPF offsets.
    pub ensure_xmp_before_mpf: bool,
}

impl Default for OplusJpegOptions {
    fn default() -> Self {
        Self {
            olive_photo_version: DEFAULT_OLIVE_PHOTO_VERSION,
            motion_photo_owner: Some(DEFAULT_MOTION_PHOTO_OWNER.into()),
            video_start_us: None,
            video_end_us: None,
            motion_photo_enable: None,
            motion_photo_sound_enable: None,
            motion_photo_editor_flag: None,
            user_comment: OplusUserCommentPolicy::MergeOrSet,
            ensure_mpf: true,
            ensure_xmp_before_mpf: true,
        }
    }
}

#[derive(Debug)]
pub struct ExperimentalOplusJpeg {
    pub files: Vec<OutputFile>,
    pub report: Value,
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
            "oplus experiment requires an explicit policy for independent auxiliary resources"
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

/// Predicted XMP packet the JPEG writer will install for `description`.
///
/// Mirrors `crate::jpeg_write::write_xmp`: an existing APP1 XMP packet is
/// rewritten, otherwise the EXIF Tag 700 packet is rewritten, otherwise a new
/// packet is wrapped around the description. Used only to enforce
/// [`MAX_APP1_XMP_PACKET_LEN`] before any byte is spliced.
fn predicted_xmp_packet_len(
    jpeg: &[u8],
    description: &str,
    replace_private: bool,
) -> Result<usize> {
    if let Some(packet) = crate::jpeg_write::read_xmp(jpeg)? {
        return Ok(crate::jpeg_write::rewrite_packet(packet, description, replace_private)?.len());
    }
    let tag700 = liblivephoto_format::jpeg_exif_tiff(jpeg)
        .map_err(|_| Error::InvalidStill)?
        .and_then(|tiff| liblivephoto_format::exif_xmp(&tiff).ok().flatten());
    match tag700 {
        Some(packet) => {
            Ok(crate::jpeg_write::rewrite_packet(&packet, description, replace_private)?.len())
        }
        None => {
            let wrapper = format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}">{description}</rdf:RDF></x:xmpmeta>"#
            );
            Ok(wrapper.len())
        }
    }
}

/// Fail with an explicit `ConversionBlocked` when the XMP packet would exceed
/// the OPPO OLive APP1 ceiling. The XMP is never silently truncated.
fn ensure_xmp_packet_fits(jpeg: &[u8], description: &str, replace_private: bool) -> Result<()> {
    let length = predicted_xmp_packet_len(jpeg, description, replace_private)?;
    if length > MAX_APP1_XMP_PACKET_LEN {
        return Err(Error::ConversionBlocked(vec![format!(
            "APP1 XMP packet is {length} bytes; the OPPO OLive profile accepts at most {MAX_APP1_XMP_PACKET_LEN} bytes and will not truncate it"
        )]));
    }
    Ok(())
}

/// Write an experimental OPlus / ColorOS single-file Motion Photo 1.0 JPEG.
///
/// Operations are performed on the still JPEG before appending the unchanged
/// `video/mp4` or `video/quicktime` movie payload:
/// - Preserves existing still-owned auxiliary items (such as `GainMap`) and `hdrgm:*` XMP;
/// - Writes standard Motion Photo 1.0 XMP alongside `http://ns.oplus.com/photos/1.0/camera/`
///   (`OpCamera:OLivePhotoVersion`, `OpCamera:VideoLength`,
///   `OpCamera:MotionPhotoPrimaryPresentationTimestampUs`, `OpCamera:MotionPhotoOwner`,
///   and optional trim/control attributes), syncing or stripping EXIF Tag 700 XMP;
/// - Optionally merges bit 23 (`OPLUS_TAGFLAG_OLIVE = 0x800000`) into EXIF `UserComment`
///   without clobbering existing ProXDR/HDR tagflag bits;
/// - Optionally enforces `APP1(XMP)` before `APP2(MPF)` and synthesizes a minimal 1-entry
///   Big-Endian MPF v0100 (excluding the appended video) when the source JPEG lacks MPF.
pub fn write_oplus_jpeg(
    photo: &MotionPhoto<'_>,
    options: &OplusJpegOptions,
    unmapped: UnmappedPolicy,
) -> Result<ExperimentalOplusJpeg> {
    photo.validate()?;
    if photo.still().mime != "image/jpeg" {
        return Err(invalid("oplus JPEG writer requires a JPEG still"));
    }

    let (raw_still, items) = crate::jpeg_write::prepare_motion_still(photo.still_bytes()?)?;
    let movie = photo.motion_video_bytes()?;

    let effective_time = photo.presentation_time();
    let presentation_us = effective_time
        .map(|t: MediaTime| t.rescale_exact(1_000_000).ok_or(Error::InvalidPresentation))
        .transpose()?
        .map(|t| t.value);

    let mut still = raw_still.to_vec();

    // 1. Update EXIF UserComment (0x9286) before appending movie so MPF offsets stay exact.
    let existing_uc = liblivephoto_format::jpeg_exif_tiff(&still)
        .ok()
        .flatten()
        .and_then(|tiff| liblivephoto_format::exif_user_comment(&tiff).ok().flatten());
    let user_comment_written = match options.user_comment {
        OplusUserCommentPolicy::Skip => None,
        OplusUserCommentPolicy::MergeExistingOnly => {
            if let Some(ref raw_uc) = existing_uc {
                if parse_oplus_tagflags(raw_uc).is_some() {
                    let merged = merge_olive_tagflag(Some(raw_uc));
                    still = crate::jpeg_write::write_exif_user_comment(&still, &merged)?;
                    Some(String::from_utf8_lossy(&merged).into_owned())
                } else {
                    None
                }
            } else {
                None
            }
        }
        OplusUserCommentPolicy::MergeOrSet => {
            let merged = merge_olive_tagflag(existing_uc.as_deref());
            still = crate::jpeg_write::write_exif_user_comment(&still, &merged)?;
            Some(String::from_utf8_lossy(&merged).into_owned())
        }
    };

    // Only reuse edit controls when the source itself associates the still and
    // movie. A caller-supplied JPEG can refer to an earlier, superseded movie.
    let controls = if photo.asset().layout == crate::PhysicalLayout::AppendedResources {
        crate::jpeg_write::read_xmp(raw_still)?
            .map(crate::android::parse_xmp_with_vendor)
            .transpose()?
            .map(|xmp| xmp.oplus_controls)
            .unwrap_or_default()
    } else {
        OplusXmpMetadata::default()
    };
    let oplus_xmp = OplusXmpMetadata {
        olive_photo_version: Some(options.olive_photo_version),
        video_length: Some(u64::try_from(movie.len()).map_err(|_| Error::InputLimit)?),
        primary_presentation_timestamp_us: controls
            .primary_presentation_timestamp_us
            .or(presentation_us),
        motion_photo_owner: options.motion_photo_owner.clone(),
        video_start_us: options.video_start_us.or(controls.video_start_us),
        video_end_us: options.video_end_us.or(controls.video_end_us),
        motion_photo_enable: options.motion_photo_enable.or(controls.motion_photo_enable),
        motion_photo_sound_enable: options
            .motion_photo_sound_enable
            .or(controls.motion_photo_sound_enable),
        motion_photo_editor_flag: options
            .motion_photo_editor_flag
            .or(controls.motion_photo_editor_flag),
    };

    let description = crate::jpeg_write::android_jpeg_description(
        movie.len(),
        &photo.motion_video().mime,
        effective_time,
        &items,
        &oplus_xmp.xmp_attributes(),
    )?;
    let replace_private = photo.asset().layout == crate::PhysicalLayout::PairedFiles;
    ensure_xmp_packet_fits(&still, &description, replace_private)?;
    still = crate::jpeg_write::write_xmp(&still, &description, replace_private)?;

    // 3. Enforce XMP before MPF and synthesize a 1-entry still-only MPF when absent.
    if options.ensure_xmp_before_mpf {
        still = crate::jpeg_write::order_oplus_metadata(&still)?;
    }
    if options.ensure_mpf {
        still = crate::jpeg_write::ensure_mpf_segment(&still)?;
    }

    crate::hdr::verify_jpeg_hdr_preserved(raw_still, &still)?;
    if crate::jpeg_write::encoded_payload(raw_still)? != crate::jpeg_write::encoded_payload(&still)?
    {
        return Err(Error::InvalidStill);
    }

    // 4. Append original movie bytes verbatim and validate round-trip.
    let mut combined = Vec::with_capacity(still.len() + movie.len());
    combined.extend_from_slice(&still);
    combined.extend_from_slice(movie);

    let reparsed = MotionPhoto::parse(crate::Input::SingleFile(&combined), ParseOptions::strict())?;
    if reparsed.motion_video_bytes()? != movie {
        return Err(Error::InvalidResource);
    }
    crate::conversion::check_time(effective_time, reparsed.presentation_time())?;

    let mut files = vec![OutputFile {
        role: ResourceRole::PrimaryStill,
        mime: "image/jpeg".into(),
        bytes: combined,
        sidecar_for: None,
    }];
    let (sidecars, dropped) = collect_unmapped_files(photo, unmapped, &mut files)?;
    Ok(ExperimentalOplusJpeg {
        files,
        report: json!({
            "schema_version": 1,
            "mode": "single_file_android_v1_oplus_profile",
            "target_consumer": "unverified",
            "experimental": true,
            "source_time": crate::conversion::time_json(photo.presentation_time()),
            "written_time": crate::conversion::time_json(effective_time),
            "oplus_xmp": {
                "olive_photo_version": oplus_xmp.olive_photo_version,
                "video_length": oplus_xmp.video_length,
                "primary_presentation_timestamp_us": oplus_xmp.primary_presentation_timestamp_us,
                "motion_photo_owner": oplus_xmp.motion_photo_owner,
                "video_start_us": oplus_xmp.video_start_us,
                "video_end_us": oplus_xmp.video_end_us,
                "motion_photo_enable": oplus_xmp.motion_photo_enable,
                "motion_photo_sound_enable": oplus_xmp.motion_photo_sound_enable,
                "motion_photo_editor_flag": oplus_xmp.motion_photo_editor_flag,
            },
            "user_comment_policy": match options.user_comment {
                OplusUserCommentPolicy::MergeOrSet => "merge_or_set",
                OplusUserCommentPolicy::MergeExistingOnly => "merge_existing_only",
                OplusUserCommentPolicy::Skip => "skip",
            },
            "user_comment_written": user_comment_written,
            "ensure_mpf": options.ensure_mpf,
            "ensure_xmp_before_mpf": options.ensure_xmp_before_mpf,
            "encoded_movie_payloads_equal": true,
            "encoded_still_payloads_equal": true,
            "sidecars": sidecars.iter().map(|id| id.0).collect::<Vec<_>>(),
            "explicitly_dropped": dropped.iter().map(|id| id.0).collect::<Vec<_>>(),
        }),
    })
}
