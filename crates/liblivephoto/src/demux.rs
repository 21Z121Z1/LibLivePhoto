//! First-class demux and still-only extraction.
//!
//! A parsed asset already exposes resource ranges. Demux turns them back into
//! standalone byte strings: the still is rewritten so that no single-file
//! consumer recognizes it as a motion asset, and the movie is copied verbatim.
//! Encoded image and movie payloads are never re-encoded.

use liblivephoto_format::{
    isobmff::scan_top_level_boxes, jpeg_image_end, jpeg_segments::jpeg_metadata_segments,
};

use crate::{
    heif_io, jpeg_write, model::MotionPhotoItem, AssetFormat, Input, MediaTime, MotionPhoto,
    MotionPhotoReadError, ParseOptions, PhysicalLayout, VendorDialect,
};

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const GCAMERA: &str = "http://ns.google.com/photos/1.0/camera/";
const CONTAINER: &str = "http://ns.google.com/photos/1.0/container/";
const ITEM: &str = "http://ns.google.com/photos/1.0/container/item/";
const MPF_ENTRY_TAG: u16 = 0xb002;

type ReadResult<T> = std::result::Result<T, MotionPhotoReadError>;

/// A motion asset separated into independently consumable resources.
///
/// The still never declares a motion item. The movie is the exact primary
/// motion resource, and the presentation time is the parsed asset time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemuxedMotionPhoto {
    pub still: Vec<u8>,
    pub still_mime: String,
    pub video: Option<Vec<u8>>,
    pub video_mime: Option<String>,
    pub presentation_time: Option<MediaTime>,
}

impl MotionPhoto<'_> {
    /// Separate the primary still and motion movie without re-encoding either.
    pub fn demux(&self) -> ReadResult<DemuxedMotionPhoto> {
        let still = self.strip_to_still()?;
        Ok(DemuxedMotionPhoto {
            still,
            still_mime: self.still().mime.clone(),
            video: Some(self.motion_video_bytes()?.to_vec()),
            video_mime: Some(self.motion_video().mime.clone()),
            presentation_time: self.presentation_time(),
        })
    }

    /// Return only the still image, rewritten so that no single-file consumer
    /// recognizes it as a motion asset. Repeated calls return identical bytes.
    pub fn strip_to_still(&self) -> ReadResult<Vec<u8>> {
        let asset = self.asset();
        if asset.layout == PhysicalLayout::PairedFiles {
            if asset.format != AssetFormat::AppleLivePhoto {
                return Err(MotionPhotoReadError::UnsupportedLayout(
                    "demux of a caller-declared pair",
                ));
            }
            let still = self.still_bytes()?.to_vec();
            ensure_not_motion(&still)?;
            return Ok(still);
        }
        if asset.layout != PhysicalLayout::AppendedResources
            && asset.layout != PhysicalLayout::BmffVideoBox
        {
            return Err(MotionPhotoReadError::UnsupportedLayout(
                "unsupported physical layout",
            ));
        }
        if asset.dialect == VendorDialect::SamsungSef && asset.still.mime != "image/jpeg" {
            return Err(MotionPhotoReadError::UnsupportedLayout("Samsung SEF strip"));
        }
        if asset.still.mime == "image/jpeg" {
            strip_jpeg(self)
        } else if crate::heif::is_heif_mime(&asset.still.mime) {
            strip_heif(self)
        } else {
            Err(MotionPhotoReadError::UnsupportedLayout(
                "unsupported still container",
            ))
        }
    }
}

/// Reject a rewritten still that a consumer would still recognize as motion.
pub(crate) fn ensure_not_motion(still: &[u8]) -> ReadResult<()> {
    match MotionPhoto::parse(Input::SingleFile(still), ParseOptions::compatible()) {
        Err(MotionPhotoReadError::Unrecognized) => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(MotionPhotoReadError::UnsupportedLayout(
            "stripped still is still recognized as a motion asset",
        )),
    }
}
fn strip_jpeg(photo: &MotionPhoto<'_>) -> ReadResult<Vec<u8>> {
    let data = photo.still_bytes()?;
    let (body, items) = jpeg_write::prepare_motion_still(data)?;
    strip_jpeg_bytes(body, &items)
}

/// Byte-level JPEG still rewrite shared with the streaming export path.
///
/// `still` is the still container image with no motion payload attached and
/// `items` is its XMP `Container:Directory` in declaration order. The encoded
/// image is kept verbatim; only the still's own metadata and the auxiliary
/// images that directly follow EOI survive, exactly as
/// [`MotionPhoto::strip_to_still`] does for a parsed asset.
/// Slice the contiguous non-motion still extent: primary image plus declared
/// non-motion XMP auxiliary items and MPF-referenced secondary images, excluding
/// XMP `Item:Padding` filler before the motion video (which real vendor files can
/// fill with SEF records or a second video).
pub(crate) fn non_motion_still_bytes<'a>(
    still: &'a [u8],
    items: &[MotionPhotoItem],
) -> ReadResult<&'a [u8]> {
    let eoi = jpeg_image_end(still, 0).map_err(|_| MotionPhotoReadError::InvalidStill)?;
    let mut keep_end = eoi;
    let mut cursor = eoi;
    for item in items.iter().skip(1) {
        if item.semantic.eq_ignore_ascii_case("MotionPhoto") {
            continue;
        }
        let length =
            usize::try_from(item.length).map_err(|_| MotionPhotoReadError::InvalidStill)?;
        let declared_end = cursor.checked_add(length);
        // Prefer exact declared lengths. Only an oversize declared length that
        // extends past a complete JPEG's EOI falls back to physical EOI; an
        // undersize declared length that truncates JPEG data still fails closed.
        let next = match liblivephoto_format::jpeg_image_end(still, cursor).ok() {
            Some(physical) if physical > cursor && declared_end.is_none_or(|d| d >= physical) => {
                physical
            }
            _ => declared_end
                .filter(|end| *end <= still.len())
                .ok_or(MotionPhotoReadError::InvalidStill)?,
        };
        cursor = next;
        keep_end = keep_end.max(cursor);
    }
    if let Some(referenced_end) = mpf_referenced_end(still)? {
        keep_end = keep_end.max(referenced_end.min(still.len()));
    }
    still
        .get(..keep_end)
        .ok_or(MotionPhotoReadError::InvalidStill)
}

/// Retain the still and its declared/MPF auxiliary items, plus `Item:Padding` only when the
/// trailing padding bytes are genuine all-zero fill that fits exactly after `base_end`.
///
/// Non-zero bytes inside an XMP `Item:Padding` gap (such as Samsung's 503,499-byte gap containing
/// SEF records and an undeclared second HEVC video) must never be smuggled into a still.
pub(crate) fn still_with_clean_padding<'a>(
    still: &'a [u8],
    items: &[MotionPhotoItem],
) -> ReadResult<(&'a [u8], u64)> {
    let base = non_motion_still_bytes(still, items)?;
    let base_end = base.len();
    let padding = items
        .first()
        .map(|item| usize::try_from(item.padding).map_err(|_| MotionPhotoReadError::InvalidStill))
        .transpose()?
        .unwrap_or(0);
    if padding > 0 {
        if let Some(tail) = still.get(base_end..) {
            if tail.len() == padding && tail.iter().all(|byte| *byte == 0) {
                let retained =
                    u64::try_from(padding).map_err(|_| MotionPhotoReadError::InvalidStill)?;
                return Ok((&still[..base_end + padding], retained));
            }
        }
    }
    Ok((base, 0))
}

pub(crate) fn strip_jpeg_bytes(still: &[u8], items: &[MotionPhotoItem]) -> ReadResult<Vec<u8>> {
    let (still, retained_padding) = still_with_clean_padding(still, items)?;
    let description = still_description(items, retained_padding);
    let output = jpeg_write::write_xmp(still, &description, true)?;
    // An OPPO OLive source marks itself as motion in EXIF UserComment bit 23,
    // which survives the XMP rewrite. Clear only that bit so ProXDR/HDR routing
    // bits and every other byte of the comment stay intact.
    let output = clear_olive_tagflag(&output)?;
    crate::hdr::verify_jpeg_hdr_preserved(still, &output)?;
    jpeg_image_end(&output, 0).map_err(|_| MotionPhotoReadError::InvalidStill)?;
    ensure_not_motion(&output)?;
    Ok(output)
}

/// Clear the OPlus OLive bit 23 from EXIF `UserComment` when it is present.
///
/// A missing EXIF block, missing `UserComment`, or a comment without an OPlus
/// tagflag returns the input unchanged, so ordinary vendors' stills keep their
/// bytes. The rewrite goes through the MPF-aware metadata splice.
fn clear_olive_tagflag(jpeg: &[u8]) -> ReadResult<Vec<u8>> {
    let Some(tiff) = liblivephoto_format::jpeg_exif_tiff(jpeg).ok().flatten() else {
        return Ok(jpeg.to_vec());
    };
    let Some(raw) = liblivephoto_format::exif_user_comment(&tiff).ok().flatten() else {
        return Ok(jpeg.to_vec());
    };
    let Some(cleared) = crate::oplus_writer::clear_olive_tagflag(&raw) else {
        return Ok(jpeg.to_vec());
    };
    jpeg_write::write_exif_user_comment(jpeg, &cleared)
}

fn strip_heif(photo: &MotionPhoto<'_>) -> ReadResult<Vec<u8>> {
    let data = photo.still_bytes()?;
    strip_heif_bytes(data)
}

/// Byte-level HEIF/AVIF still rewrite shared with the streaming export path.
pub(crate) fn strip_heif_bytes(still: &[u8]) -> ReadResult<Vec<u8>> {
    let description = format!(r#"<rdf:Description xmlns:rdf="{RDF}" xmlns:GCamera="{GCAMERA}"/>"#);
    let output = heif_io::replace_xmp(still, &description)?;
    let scan = scan_top_level_boxes(&output).map_err(|_| MotionPhotoReadError::InvalidStill)?;
    if scan
        .boxes
        .iter()
        .any(|header| header.kind.as_bytes() == b"mpvd")
    {
        return Err(MotionPhotoReadError::UnsupportedLayout(
            "stripped HEIF still retains a top-level mpvd",
        ));
    }
    ensure_not_motion(&output)?;
    Ok(output)
}

/// New XMP for a stripped still: no MotionPhoto/MicroVideo property, no
/// MotionPhoto directory item, and no private vendor live-photo fields.
fn still_description(items: &[MotionPhotoItem], padding: u64) -> String {
    let auxiliary: Vec<&MotionPhotoItem> = items
        .iter()
        .skip(1)
        .filter(|item| !item.semantic.eq_ignore_ascii_case("MotionPhoto"))
        .collect();
    if auxiliary.is_empty() {
        return format!(r#"<rdf:Description xmlns:rdf="{RDF}" xmlns:GCamera="{GCAMERA}"/>"#);
    }
    let primary_mime = items
        .first()
        .map(|item| item.mime.as_str())
        .unwrap_or("image/jpeg");
    let primary_mime = quick_xml::escape::escape(primary_mime);
    let mut description = format!(
        r#"<rdf:Description xmlns:rdf="{RDF}" xmlns:GCamera="{GCAMERA}" xmlns:Container="{CONTAINER}" xmlns:Item="{ITEM}">"#
    );
    description.push_str(&format!(
        r#"<Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="{primary_mime}" Item:Semantic="Primary" Item:Length="0" Item:Padding="{padding}"/></rdf:li>"#
    ));
    for item in auxiliary {
        let mime = quick_xml::escape::escape(&item.mime);
        let semantic = quick_xml::escape::escape(&item.semantic);
        description.push_str(&format!(
            r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="{mime}" Item:Semantic="{semantic}" Item:Length="{}" Item:Padding="0"/></rdf:li>"#,
            item.length
        ));
    }
    description.push_str("</rdf:Seq></Container:Directory></rdf:Description>");
    description
}
/// Largest absolute end offset referenced by an MPF multi-picture directory.
/// The first individual image offset is zero and its size is an absolute end.
fn mpf_referenced_end(jpeg: &[u8]) -> ReadResult<Option<usize>> {
    let segments = jpeg_metadata_segments(jpeg).map_err(|_| MotionPhotoReadError::InvalidStill)?;
    let mut end: Option<usize> = None;
    let mut seen = false;
    for segment in segments {
        if segment.marker != 0xe2 {
            continue;
        }
        let payload = &jpeg[segment.payload.clone()];
        let Some(tiff) = payload.strip_prefix(b"MPF\0") else {
            continue;
        };
        if seen {
            return Err(MotionPhotoReadError::InvalidStill);
        }
        seen = true;
        let tiff_start = segment.payload.start + 4;
        if let Some(referenced) = mpf_tiff_end(tiff, tiff_start, jpeg)? {
            end = Some(end.map_or(referenced, |current| current.max(referenced)));
        }
    }
    Ok(end)
}

fn mpf_tiff_end(tiff: &[u8], tiff_start: usize, jpeg: &[u8]) -> ReadResult<Option<usize>> {
    let le = match tiff.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return Err(MotionPhotoReadError::InvalidStill),
    };
    let ifd =
        usize::try_from(read_u32(tiff, 4, le)?).map_err(|_| MotionPhotoReadError::InvalidStill)?;
    let count = usize::from(read_u16(tiff, ifd, le)?);
    if count > 256 {
        return Err(MotionPhotoReadError::InvalidStill);
    }
    let mut end: Option<usize> = None;
    for index in 0..count {
        let entry = ifd
            .checked_add(2 + index * 12)
            .ok_or(MotionPhotoReadError::InvalidStill)?;
        if read_u16(tiff, entry, le)? != MPF_ENTRY_TAG {
            continue;
        }
        let length = usize::try_from(read_u32(tiff, entry + 4, le)?)
            .map_err(|_| MotionPhotoReadError::InvalidStill)?;
        let start = usize::try_from(read_u32(tiff, entry + 8, le)?)
            .map_err(|_| MotionPhotoReadError::InvalidStill)?;
        if length == 0 || !length.is_multiple_of(16) || length > 65536 {
            return Err(MotionPhotoReadError::InvalidStill);
        }
        let entries_end = start
            .checked_add(length)
            .filter(|end| *end <= tiff.len())
            .ok_or(MotionPhotoReadError::InvalidStill)?;
        for entry_start in (start..entries_end).step_by(16) {
            let size = u64::from(read_u32(tiff, entry_start + 4, le)?);
            let offset = u64::from(read_u32(tiff, entry_start + 8, le)?);
            let declared_absolute = if offset == 0 {
                size
            } else {
                (tiff_start as u64)
                    .checked_add(offset)
                    .and_then(|value| value.checked_add(size))
                    .ok_or(MotionPhotoReadError::InvalidStill)?
            };
            let physical_start = if offset == 0 {
                Some(0usize)
            } else {
                usize::try_from((tiff_start as u64).saturating_add(offset)).ok()
            };
            let absolute = physical_start
                .and_then(|s| liblivephoto_format::jpeg_image_end(jpeg, s).ok())
                .map_or(declared_absolute, |end| end as u64);
            let absolute =
                usize::try_from(absolute).map_err(|_| MotionPhotoReadError::InvalidStill)?;
            if absolute != 0 {
                end = Some(end.map_or(absolute, |current| current.max(absolute)));
            }
        }
    }
    Ok(end)
}

fn read_u16(data: &[u8], offset: usize, le: bool) -> ReadResult<u16> {
    let raw = data
        .get(offset..offset + 2)
        .and_then(|value| value.try_into().ok())
        .ok_or(MotionPhotoReadError::InvalidStill)?;
    Ok(if le {
        u16::from_le_bytes(raw)
    } else {
        u16::from_be_bytes(raw)
    })
}

fn read_u32(data: &[u8], offset: usize, le: bool) -> ReadResult<u32> {
    let raw = data
        .get(offset..offset + 4)
        .and_then(|value| value.try_into().ok())
        .ok_or(MotionPhotoReadError::InvalidStill)?;
    Ok(if le {
        u32::from_le_bytes(raw)
    } else {
        u32::from_be_bytes(raw)
    })
}
