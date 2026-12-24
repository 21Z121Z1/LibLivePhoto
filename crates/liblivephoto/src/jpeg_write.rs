//! Metadata splices retain JPEG scan bytes and remap MPF references.
use crate::model::MotionPhotoItem;
use crate::{
    ByteRange, MediaTime, MotionPhotoReadError as Error, Provenance, Resource, ResourceId,
    ResourceRole,
};
use quick_xml::{
    events::{BytesStart, Event},
    name::ResolveResult,
    reader::NsReader,
    Writer,
};
use std::ops::Range;
type Result<T> = std::result::Result<T, Error>;
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const ITEM: &str = "http://ns.google.com/photos/1.0/container/item/";
const CAMERA: &str = "http://ns.google.com/photos/1.0/camera/";
pub(crate) const VIVO_CAMERA: &str = "http://ns.vivo.com/photos/1.0/camera/";
pub(crate) const OPLUS_CAMERA: &str = "http://ns.oplus.com/photos/1.0/camera/";
const CONTAINER: &str = "http://ns.google.com/photos/1.0/container/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
fn motion_property(local: &str) -> bool {
    matches!(
        local,
        "MotionPhoto"
            | "MotionPhotoVersion"
            | "MotionPhotoPresentationTimestampUs"
            | "MicroVideo"
            | "MicroVideoVersion"
            | "MicroVideoOffset"
            | "MicroVideoPresentationTimestampUs"
    )
}

pub(crate) fn vivo_motion_property(local: &str) -> bool {
    matches!(
        local,
        "VMotionPhotoVersion" | "VMotionPhotoSource" | "VMediaKitVersion"
    )
}
pub(crate) fn oplus_motion_property(local: &str) -> bool {
    matches!(
        local,
        "OLivePhotoVersion"
            | "VideoLength"
            | "MotionPhotoPrimaryPresentationTimestampUs"
            | "MotionPhotoOwner"
            | "MotionPhotoVideoStart"
            | "MotionPhotoVideoEnd"
            | "MotionPhotoEnable"
            | "MotionPhotoSoundEnable"
            | "MotionPhotoEditorFlag"
    )
}

type JpegSegment = (u8, Range<usize>, Range<usize>);
fn segments(jpeg: &[u8]) -> Result<Vec<JpegSegment>> {
    if !jpeg.starts_with(&[255, 216]) {
        return Err(Error::InvalidStill);
    }
    let mut out = Vec::new();
    let mut pos = 2usize;
    while pos < jpeg.len() {
        let start = pos;
        if jpeg[pos] != 255 {
            return Err(Error::InvalidStill);
        }
        while jpeg.get(pos) == Some(&255) {
            pos += 1;
        }
        let marker = *jpeg.get(pos).ok_or(Error::InvalidStill)?;
        pos += 1;
        if marker == 218 || marker == 217 {
            break;
        }
        if marker == 1 || (208..=215).contains(&marker) {
            continue;
        }
        let len = usize::from(u16::from_be_bytes(
            jpeg.get(pos..pos + 2)
                .and_then(|v| v.try_into().ok())
                .ok_or(Error::InvalidStill)?,
        ));
        if len < 2 {
            return Err(Error::InvalidStill);
        }
        let end = pos
            .checked_add(len)
            .filter(|v| *v <= jpeg.len())
            .ok_or(Error::InvalidStill)?;
        if out.len() >= 4096 {
            return Err(Error::InvalidStill);
        }
        out.push((marker, start..end, pos + 2..end));
        pos = end;
    }
    Ok(out)
}
fn app1(payload: &[u8]) -> Result<Vec<u8>> {
    let len = u16::try_from(payload.len() + 2).map_err(|_| Error::InvalidStill)?;
    Ok([vec![255, 225], len.to_be_bytes().to_vec(), payload.to_vec()].concat())
}
fn is_ns(
    reader: &NsReader<&[u8]>,
    name: quick_xml::name::QName<'_>,
    uri: &str,
    local: &str,
) -> bool {
    let (ns, l) = reader.resolver().resolve_element(name);
    matches!(ns,ResolveResult::Bound(n) if n.as_ref()==uri) && l.as_ref() == local
}
fn is_motion_property(namespace: ResolveResult<'_>, local: &str, replace_private: bool) -> bool {
    let ResolveResult::Bound(namespace) = namespace else {
        return false;
    };
    match namespace.as_ref() {
        CAMERA => {
            motion_property(local)
                || (replace_private
                    && matches!(
                        local,
                        "MotionPhotoVideoTrimStartUs" | "MotionPhotoVideoTrimEndUs"
                    ))
        }
        crate::android::MEIZU_CAMERA => {
            replace_private
                && matches!(
                    local,
                    "LivePhoto" | "OriginPresentationTime" | "LiveCrop" | "LiveMute" | "LiveCover"
                )
        }
        VIVO_CAMERA => vivo_motion_property(local),
        OPLUS_CAMERA
        | "http://ns.oppo.com/photos/1.0/camera/"
        | "http://ns.oplus.com/photo/1.0/camera/"
        | "http://ns.oppo.com/photo/1.0/camera/" => oplus_motion_property(local),
        _ => false,
    }
}

fn retain_attributes(
    e: &BytesStart<'_>,
    reader: &NsReader<&[u8]>,
    replace_private: bool,
) -> Result<(BytesStart<'static>, bool)> {
    let mut out = e.to_owned();
    out.clear_attributes();
    let mut removed = false;
    for a in e.attributes() {
        let mut a = a.map_err(|_| Error::InvalidStill)?;
        let (ns, local) = reader.resolver().resolve_attribute(a.key);
        if is_motion_property(ns, local.as_ref(), replace_private) {
            removed = true;
        } else {
            if a.value.contains('"') {
                a.value = a.value.replace('"', "&quot;").into();
            }
            out.push_attribute(a);
        }
    }
    Ok((out, removed))
}

fn description_has_no_properties(e: &BytesStart<'_>, reader: &NsReader<&[u8]>) -> bool {
    is_ns(reader, e.name(), RDF, "Description")
        && e.attributes().all(|a| {
            let Ok(a) = a else { return false };
            let key = a.key.as_ref();
            let (ns, local) = reader.resolver().resolve_attribute(a.key);
            key == "xmlns"
                || key.starts_with("xmlns:")
                || (matches!(ns, ResolveResult::Bound(n) if n.as_ref() == RDF)
                    && local.as_ref() == "about"
                    && a.value.is_empty())
        })
}

pub(crate) fn rewrite_packet(
    packet: &[u8],
    description: &str,
    replace_private: bool,
) -> Result<Vec<u8>> {
    let text = std::str::from_utf8(packet).map_err(|_| Error::InvalidStill)?;
    let mut reader = NsReader::from_str(text);
    let mut writer = Writer::new(Vec::new());
    let mut depth = 0usize;
    let mut skip = 0usize;
    let mut inserted = false;
    let mut empty_description: Option<(usize, usize, usize, bool)> = None;
    loop {
        let e = reader.read_event().map_err(|_| Error::InvalidStill)?;
        match e {
            Event::Start(ref s) => {
                depth += 1;
                if depth > 128 {
                    return Err(Error::InvalidStill);
                }
                if skip > 0 {
                    skip += 1;
                    continue;
                }
                let (ns, local) = reader.resolver().resolve_element(s.name());
                if is_ns(&reader, s.name(), CONTAINER, "Directory")
                    || is_motion_property(ns, local.as_ref(), replace_private)
                {
                    if let Some((_, _, _, removed)) = &mut empty_description {
                        *removed = true;
                    }
                    skip = 1;
                    continue;
                }
                let (retained, removed) = retain_attributes(s, &reader, replace_private)?;
                let start = writer.get_ref().len();
                let candidate = empty_description.is_none()
                    && description_has_no_properties(&retained, &reader);
                writer.write_event(Event::Start(retained))?;
                if candidate {
                    empty_description = Some((depth, start, writer.get_ref().len(), removed));
                }
                if is_ns(&reader, s.name(), RDF, "RDF") {
                    if inserted {
                        return Err(Error::InvalidStill);
                    }
                    writer.get_mut().extend_from_slice(description.as_bytes());
                    inserted = true;
                }
            }
            Event::Empty(ref s) => {
                if skip > 0 {
                    continue;
                }
                let (ns, local) = reader.resolver().resolve_element(s.name());
                if is_ns(&reader, s.name(), CONTAINER, "Directory")
                    || is_motion_property(ns, local.as_ref(), replace_private)
                {
                    if let Some((_, _, _, removed)) = &mut empty_description {
                        *removed = true;
                    }
                    continue;
                }
                let (retained, removed) = retain_attributes(s, &reader, replace_private)?;
                if !removed || !description_has_no_properties(&retained, &reader) {
                    writer.write_event(Event::Empty(retained))?;
                }
            }
            Event::End(_) => {
                depth = depth.checked_sub(1).ok_or(Error::InvalidStill)?;
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                if let Some((description_depth, start, body, removed)) = empty_description {
                    if description_depth == depth + 1 {
                        empty_description = None;
                        if removed && writer.get_ref()[body..].iter().all(u8::is_ascii_whitespace) {
                            writer.get_mut().truncate(start);
                            continue;
                        }
                    }
                }
                writer.write_event(e)?;
            }
            Event::DocType(_) => return Err(Error::InvalidStill),
            Event::Eof => break,
            _ => {
                if skip == 0 {
                    writer.write_event(e)?;
                }
            }
        }
    }
    if !inserted || depth != 0 {
        return Err(Error::InvalidStill);
    }
    Ok(writer.into_inner())
}

fn be_or_le_u32(bytes: &[u8], offset: usize, le: bool) -> Result<u32> {
    let a = bytes
        .get(offset..offset + 4)
        .and_then(|v| v.try_into().ok())
        .ok_or(Error::InvalidStill)?;
    Ok(if le {
        u32::from_le_bytes(a)
    } else {
        u32::from_be_bytes(a)
    })
}
fn put_u32(bytes: &mut [u8], offset: usize, value: u32, le: bool) -> Result<()> {
    let target = bytes
        .get_mut(offset..offset + 4)
        .ok_or(Error::InvalidStill)?;
    target.copy_from_slice(&if le {
        value.to_le_bytes()
    } else {
        value.to_be_bytes()
    });
    Ok(())
}
fn map_position(pos: usize, change: &Range<usize>, new_len: usize) -> Result<usize> {
    if pos < change.start {
        Ok(pos)
    } else if pos >= change.end {
        pos.checked_sub(change.len())
            .and_then(|v| v.checked_add(new_len))
            .ok_or(Error::InvalidStill)
    } else {
        Err(Error::InvalidStill)
    }
}
fn splice(jpeg: &[u8], change: Range<usize>, bytes: &[u8]) -> Result<Vec<u8>> {
    let mut output = [
        jpeg[..change.start].to_vec(),
        bytes.to_vec(),
        jpeg[change.end..].to_vec(),
    ]
    .concat();
    for (marker, _, p) in segments(jpeg)? {
        if marker != 226 || !jpeg[p.clone()].starts_with(b"MPF\0") {
            continue;
        }
        let old_tiff = p.start + 4;
        let new_tiff = map_position(old_tiff, &change, bytes.len())?;
        let tiff = &jpeg[old_tiff..p.end];
        let le = match tiff.get(..4) {
            Some(b"II*\0") => true,
            Some(b"MM\0*") => false,
            _ => return Err(Error::InvalidStill),
        };
        let ifd = be_or_le_u32(tiff, 4, le)? as usize;
        let raw = tiff
            .get(ifd..ifd + 2)
            .and_then(|v| v.try_into().ok())
            .ok_or(Error::InvalidStill)?;
        let count = usize::from(if le {
            u16::from_le_bytes(raw)
        } else {
            u16::from_be_bytes(raw)
        });
        if count > 256 {
            return Err(Error::InvalidStill);
        }
        for n in 0..count {
            let entry = ifd + 2 + n * 12;
            let raw = tiff
                .get(entry..entry + 2)
                .and_then(|v| v.try_into().ok())
                .ok_or(Error::InvalidStill)?;
            let tag = if le {
                u16::from_le_bytes(raw)
            } else {
                u16::from_be_bytes(raw)
            };
            if tag != 0xb002 {
                continue;
            }
            let len = be_or_le_u32(tiff, entry + 4, le)? as usize;
            let start = be_or_le_u32(tiff, entry + 8, le)? as usize;
            if len == 0
                || !len.is_multiple_of(16)
                || len > 65536
                || start.checked_add(len).is_none_or(|end| end > tiff.len())
            {
                return Err(Error::InvalidStill);
            }
            for mp in (start..start + len).step_by(16) {
                let offset = be_or_le_u32(tiff, mp + 8, le)? as usize;
                if offset != 0 {
                    let absolute = old_tiff
                        .checked_add(offset)
                        .filter(|v| *v < jpeg.len())
                        .ok_or(Error::InvalidStill)?;
                    let mapped_absolute = map_position(absolute, &change, bytes.len())?;
                    let mapped = mapped_absolute
                        .checked_sub(new_tiff)
                        .ok_or(Error::InvalidStill)?;
                    put_u32(
                        &mut output,
                        new_tiff + mp + 8,
                        u32::try_from(mapped).map_err(|_| Error::InvalidStill)?,
                        le,
                    )?;
                    // Keep secondary directory size consistent with the physical
                    // secondary JPEG at its remapped SOI. Non-SOI positions are left
                    // untouched so validation rejects them instead of repairing data.
                    if let Some(tail) = output.get(mapped_absolute..) {
                        if let Ok(physical_len) = liblivephoto_format::jpeg_image_end(tail, 0) {
                            put_u32(
                                &mut output,
                                new_tiff + mp + 4,
                                u32::try_from(physical_len).map_err(|_| Error::InvalidStill)?,
                                le,
                            )?;
                        }
                    }
                } else {
                    if mp != start {
                        return Err(Error::InvalidStill);
                    }
                    // The source's primary size can be stale (ColorOS 16).
                    // Recompute from the actual JPEG EOI, not the old field.
                    let size = liblivephoto_format::jpeg_image_end(jpeg, 0)
                        .map_err(|_| Error::InvalidStill)?;
                    let end = map_position(size, &change, bytes.len())?;
                    put_u32(
                        &mut output,
                        new_tiff + mp + 4,
                        u32::try_from(end).map_err(|_| Error::InvalidStill)?,
                        le,
                    )?;
                }
            }
        }
    }
    Ok(output)
}

fn sync_exif_xmp(jpeg: Vec<u8>, raw_xmp: &[u8]) -> Result<Vec<u8>> {
    let found: Vec<_> = segments(&jpeg)?
        .into_iter()
        .filter(|(m, _, p)| *m == 225 && jpeg[p.clone()].starts_with(b"Exif\0\0"))
        .collect();
    if found.len() != 1 {
        return Ok(jpeg);
    }
    let (_, seg_range, payload_range) = &found[0];
    let tiff = &jpeg[payload_range.start + 6..payload_range.end];
    let Ok(Some(existing)) = liblivephoto_format::exif_xmp(tiff) else {
        return Ok(jpeg);
    };
    if existing == raw_xmp {
        return Ok(jpeg);
    }
    let updated_tiff = match liblivephoto_format::replace_exif_xmp(tiff, Some(raw_xmp)) {
        Ok(Some(synced)) if synced.len() + 6 <= 65533 => Some(synced),
        _ => match liblivephoto_format::replace_exif_xmp(tiff, None) {
            Ok(Some(stripped)) if stripped.len() + 6 <= 65533 => Some(stripped),
            _ => None,
        },
    };
    let Some(new_tiff) = updated_tiff else {
        return Ok(jpeg);
    };
    let payload = [b"Exif\0\0".as_slice(), new_tiff.as_slice()].concat();
    splice(&jpeg, seg_range.clone(), &app1(&payload)?)
}

pub(crate) fn write_xmp(jpeg: &[u8], description: &str, replace_private: bool) -> Result<Vec<u8>> {
    let segs = segments(jpeg)?;
    let found: Vec<_> = segs
        .iter()
        .filter(|(m, _, p)| *m == 225 && jpeg[p.clone()].starts_with(XMP))
        .collect();
    if found.len() > 1 {
        return Err(Error::InvalidStill);
    }
    let (change, raw_packet) = if let Some((_, s, p)) = found.first() {
        (
            s.clone(),
            rewrite_packet(
                &jpeg[p.start + XMP.len()..p.end],
                description,
                replace_private,
            )?,
        )
    } else {
        let insert_pos = segs
            .iter()
            .find(|(marker, _, _)| *marker != 224)
            .filter(|(marker, _, p)| *marker == 225 && jpeg[p.clone()].starts_with(b"Exif\0\0"))
            .map_or(2, |(_, segment, _)| segment.end);
        let packet = liblivephoto_format::jpeg_exif_tiff(jpeg)
            .map_err(|_| Error::InvalidStill)?
            .and_then(|tiff| liblivephoto_format::exif_xmp(&tiff).ok().flatten());
        let raw_packet = if let Some(packet) = packet {
            rewrite_packet(&packet, description, replace_private)?
        } else {
            format!("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{RDF}\">{description}</rdf:RDF></x:xmpmeta>").into_bytes()
        };
        (insert_pos..insert_pos, raw_packet)
    };
    let packet = app1(&[XMP, raw_packet.as_slice()].concat())?;
    let output = splice(jpeg, change, &packet)?;
    sync_exif_xmp(output, &raw_packet)
}

pub(crate) fn read_xmp(jpeg: &[u8]) -> Result<Option<&[u8]>> {
    let mut selected = None;
    for (m, _, p) in segments(jpeg)? {
        if m == 225 && jpeg[p.clone()].starts_with(XMP) {
            if selected.is_some() {
                return Err(Error::InvalidStill);
            }
            selected = Some(&jpeg[p.start + XMP.len()..p.end]);
        }
    }
    Ok(selected)
}

pub(crate) fn first_xmp(jpeg: &[u8]) -> Result<Option<&[u8]>> {
    Ok(segments(jpeg)?
        .into_iter()
        .find_map(|(marker, _, payload)| {
            (marker == 225)
                .then(|| jpeg[payload].strip_prefix(XMP))
                .flatten()
        }))
}

/// Read the still-side directory from the JPEG. A caller can supply a JPEG that
/// still has an old motion movie attached. Return bytes only through the declared
/// still auxiliary items (before the padding gap and motion payload).
pub(crate) fn prepare_motion_still(jpeg: &[u8]) -> Result<(&[u8], Vec<MotionPhotoItem>)> {
    let jpeg = crate::inspect_honor_metadata(jpeg)?
        .and_then(|metadata| metadata.video)
        .map_or(jpeg, |video| &jpeg[..video.lower_bound as usize]);
    let packet = read_xmp(jpeg)?.map(std::borrow::Cow::Borrowed).or_else(|| {
        let tiff = liblivephoto_format::jpeg_exif_tiff(jpeg).ok().flatten()?;
        liblivephoto_format::exif_xmp(&tiff)
            .ok()
            .flatten()
            .map(std::borrow::Cow::Owned)
    });
    let Some(packet) = packet else {
        return Ok((jpeg, Vec::new()));
    };
    let parsed = crate::android::parse_xmp_with_vendor(&packet)?;
    let mut items = parsed.items;
    let had_motion_item = items
        .last()
        .is_some_and(|item| item.semantic.eq_ignore_ascii_case("MotionPhoto"));
    if had_motion_item {
        items.pop();
    }
    let jpeg_end = liblivephoto_format::jpeg_image_end(jpeg, 0).map_err(|_| Error::InvalidStill)?;
    let mut padding = 0;
    if let Some(primary) = items.first() {
        if !primary.semantic.eq_ignore_ascii_case("Primary") || primary.length != 0 {
            return Err(Error::InvalidStill);
        }
        padding = usize::try_from(primary.padding).map_err(|_| Error::InvalidStill)?;
    }
    let mut unpadded_end = jpeg_end;
    for item in items.iter_mut().skip(1) {
        if item.semantic.eq_ignore_ascii_case("MotionPhoto") || item.padding != 0 {
            return Err(Error::InvalidStill);
        }
        let end = unpadded_end;
        let declared = end
            .checked_add(usize::try_from(item.length).map_err(|_| Error::InvalidStill)?)
            .filter(|&e| e <= jpeg.len());
        let next = match liblivephoto_format::jpeg_image_end(jpeg, end).ok() {
            Some(physical) if physical > end && declared.is_none_or(|d| d >= physical) => {
                // Oversize declared length includes non-JPEG slack after EOI; bound by
                // the physical JPEG and write an exact tight Item:Length in outputs.
                item.length = u64::try_from(physical - end).map_err(|_| Error::InvalidStill)?;
                physical
            }
            _ => declared.ok_or(Error::InvalidStill)?,
        };
        unpadded_end = next;
    }
    let padded_end = unpadded_end
        .checked_add(padding)
        .ok_or(Error::InvalidStill)?;
    let had_motion = had_motion_item
        || parsed.motion_photo_enabled
        || parsed.legacy_micro_video_offset.is_some()
        || parsed.meizu_live.is_some();
    let has_movie = |end| {
        had_motion
            && jpeg.get(end..).is_some_and(|tail| {
                crate::motion_video::standalone_bmff_length(tail).ok() == Some(tail.len())
            })
    };
    let mut boundary = padded_end;
    if padded_end != unpadded_end && (jpeg.len() == unpadded_end || has_movie(unpadded_end)) {
        boundary = unpadded_end;
        items[0].padding = 0;
    }
    if boundary > jpeg.len() {
        return Err(Error::InvalidStill);
    }
    Ok((
        if has_movie(boundary) {
            &jpeg[..boundary]
        } else {
            jpeg
        },
        items,
    ))
}

pub(crate) fn metadata_resources(jpeg: &[u8], start_id: usize) -> Result<Vec<Resource>> {
    let mut resources = Vec::new();
    for (m, _, p) in segments(jpeg)? {
        if !(224..=239).contains(&m) {
            continue;
        }
        let name = if m == 225 && jpeg[p.clone()].starts_with(b"Exif\0\0") {
            "JPEG EXIF".to_owned()
        } else if m == 225 && jpeg[p.clone()].starts_with(XMP) {
            "JPEG XMP".to_owned()
        } else if m == 226 && jpeg[p.clone()].starts_with(b"MPF\0") {
            "JPEG MPF".to_owned()
        } else {
            format!("JPEG APP{}", m - 224)
        };
        resources.push(Resource {
            id: ResourceId(start_id + resources.len()),
            role: ResourceRole::ContainerMetadata,
            mime: "application/octet-stream".into(),
            source_index: 0,
            extents: vec![ByteRange::new(p.start as u64, p.end as u64)?],
            parent: Some(ResourceId(0)),
            container_item_id: None,
            relationship: None,
            vendor_role: Some(name),
            provenance: Provenance::observed("JPEG application segment"),
        });
    }
    Ok(resources)
}

pub(crate) fn encoded_payload(jpeg: &[u8]) -> Result<Vec<u8>> {
    let end = liblivephoto_format::jpeg_image_end(jpeg, 0).map_err(|_| Error::InvalidStill)?;
    let headers = segments(jpeg)?;
    let mut bytes = Vec::new();
    let mut pos = 2;
    for (m, s, _) in headers {
        if !(224..=239).contains(&m) {
            bytes.extend_from_slice(&jpeg[s.clone()]);
        }
        pos = s.end;
    }
    bytes.extend_from_slice(&jpeg[pos..end]);
    bytes.extend_from_slice(&jpeg[end..]);
    Ok(bytes)
}

pub(crate) fn android_description(
    video_len: usize,
    mime: &str,
    video_mime: &str,
    time: Option<MediaTime>,
    items: &[(String, String, u64)],
    padding: u64,
) -> Result<String> {
    android_description_with_attributes(video_len, mime, video_mime, time, items, padding, "")
}

pub(crate) fn android_jpeg_description(
    video_len: usize,
    video_mime: &str,
    time: Option<MediaTime>,
    items: &[MotionPhotoItem],
    attributes: &str,
) -> Result<String> {
    let padding = items.first().map_or(0, |item| item.padding);
    let auxiliary: Vec<_> = items
        .iter()
        .skip(1)
        .map(|item| (item.mime.clone(), item.semantic.clone(), item.length))
        .collect();
    android_description_with_attributes(
        video_len,
        "image/jpeg",
        video_mime,
        time,
        &auxiliary,
        padding,
        attributes,
    )
}

fn android_description_with_attributes(
    video_len: usize,
    mime: &str,
    video_mime: &str,
    time: Option<MediaTime>,
    items: &[(String, String, u64)],
    padding: u64,
    attributes: &str,
) -> Result<String> {
    let us = time
        .map(|t| t.rescale_exact(1_000_000).ok_or(Error::InvalidPresentation))
        .transpose()?
        .map_or(-1, |t| t.value);
    let mut description = format!(
        r#"<rdf:Description xmlns:rdf="{RDF}" xmlns:GCamera="{CAMERA}" xmlns:Container="{CONTAINER}" xmlns:Item="{ITEM}" GCamera:MotionPhoto="1" GCamera:MotionPhotoVersion="1" GCamera:MotionPhotoPresentationTimestampUs="{us}"{attributes}>"#
    );
    append_directory(
        &mut description,
        mime,
        padding,
        items
            .iter()
            .map(|(mime, semantic, length)| (mime.as_str(), semantic.as_str(), *length))
            .chain(std::iter::once((
                video_mime,
                "MotionPhoto",
                video_len as u64,
            ))),
    );
    description.push_str("</rdf:Description>");
    Ok(description)
}

fn append_directory<'item>(
    description: &mut String,
    mime: &str,
    padding: u64,
    items: impl Iterator<Item = (&'item str, &'item str, u64)>,
) {
    let mime = quick_xml::escape::escape(mime);
    description.push_str(&format!(
        r#"<Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="{mime}" Item:Semantic="Primary" Item:Length="0" Item:Padding="{padding}"/></rdf:li>"#
    ));
    for (mime, semantic, length) in items {
        let mime = quick_xml::escape::escape(mime);
        let semantic = quick_xml::escape::escape(semantic);
        // Only a nonzero Primary Item:Padding collapses the RDF list into a single
        // nonzero padding scalar when secondary items omit Item:Padding (ExifTool
        // scalarizes a one-element list and aborts with exit 255). Zero-padding
        // directories keep the exact golden byte serialization.
        if padding != 0 {
            description.push_str(&format!(
                r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="{mime}" Item:Semantic="{semantic}" Item:Length="{length}" Item:Padding="0"/></rdf:li>"#
            ));
        } else {
            description.push_str(&format!(
                r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="{mime}" Item:Semantic="{semantic}" Item:Length="{length}"/></rdf:li>"#
            ));
        }
    }
    description.push_str("</rdf:Seq></Container:Directory>");
}

pub(crate) fn write_exif_user_comment(jpeg: &[u8], user_comment: &[u8]) -> Result<Vec<u8>> {
    let existing = liblivephoto_format::jpeg_exif_tiff(jpeg).map_err(|_| Error::InvalidStill)?;
    let tiff = liblivephoto_format::replace_exif_user_comment(existing.as_deref(), user_comment)
        .map_err(|_| Error::InvalidStill)?;
    if tiff.len() + 6 > 65533 {
        return Err(Error::ConversionBlocked(vec![
            "EXIF UserComment update exceeds the JPEG EXIF APP1 64 KiB limit".into(),
        ]));
    }
    let payload = [b"Exif\0\0".as_slice(), tiff.as_slice()].concat();
    let found: Vec<_> = segments(jpeg)?
        .into_iter()
        .filter(|(m, _, p)| *m == 225 && jpeg[p.clone()].starts_with(b"Exif\0\0"))
        .collect();
    if found.len() > 1 {
        return Err(Error::InvalidStill);
    }
    let insert_pos = segments(jpeg)?
        .iter()
        .take_while(|(marker, _, _)| *marker == 0xe0)
        .last()
        .map_or(2, |(_, segment, _)| segment.end);
    let change = found
        .first()
        .map_or(insert_pos..insert_pos, |(_, s, _)| s.clone());
    splice(jpeg, change, &app1(&payload)?)
}

pub(crate) fn order_oplus_metadata(jpeg: &[u8]) -> Result<Vec<u8>> {
    let mut output = jpeg.to_vec();
    for wanted in [0u8, 1] {
        let markers = segments(&output)?;
        let rank = |marker, payload: &Range<usize>| match marker {
            0xe1 if output[payload.clone()].starts_with(b"Exif\0\0") => Some(0),
            0xe1 if output[payload.clone()].starts_with(XMP) => Some(1),
            0xe2 if output[payload.clone()].starts_with(b"MPF\0") => Some(2),
            _ => None,
        };
        let from = markers.iter().find(|(m, _, p)| rank(*m, p) == Some(wanted));
        let to = markers
            .iter()
            .find(|(m, _, p)| rank(*m, p).is_some_and(|rank| rank > wanted));
        if let (Some((_, source, _)), Some((_, target, _))) = (from, to) {
            if target.start < source.start {
                let data = output[source.clone()].to_vec();
                output = splice(&output, source.clone(), &[])?;
                output = splice(&output, target.start..target.start, &data)?;
            }
        }
    }
    Ok(output)
}

pub(crate) fn ensure_mpf_segment(jpeg: &[u8]) -> Result<Vec<u8>> {
    let segs = segments(jpeg)?;
    if segs
        .iter()
        .any(|(m, _, p)| *m == 226 && jpeg[p.clone()].starts_with(b"MPF\0"))
    {
        return Ok(jpeg.to_vec());
    }
    const MPF_SEGMENT_LEN: usize = 74;
    let total_still_size = u32::try_from(
        liblivephoto_format::jpeg_image_end(jpeg, 0)
            .map_err(|_| Error::InvalidStill)?
            .checked_add(MPF_SEGMENT_LEN)
            .ok_or(Error::InputLimit)?,
    )
    .map_err(|_| Error::InputLimit)?;

    let mut mpf = Vec::with_capacity(MPF_SEGMENT_LEN);
    mpf.extend_from_slice(&[0xff, 0xe2]);
    mpf.extend_from_slice(&((MPF_SEGMENT_LEN - 2) as u16).to_be_bytes());
    mpf.extend_from_slice(b"MPF\0");
    mpf.extend_from_slice(b"MM\0*");
    mpf.extend_from_slice(&8u32.to_be_bytes());
    mpf.extend_from_slice(&3u16.to_be_bytes());
    mpf.extend_from_slice(&0xb000u16.to_be_bytes());
    mpf.extend_from_slice(&7u16.to_be_bytes());
    mpf.extend_from_slice(&4u32.to_be_bytes());
    mpf.extend_from_slice(b"0100");
    mpf.extend_from_slice(&0xb001u16.to_be_bytes());
    mpf.extend_from_slice(&4u16.to_be_bytes());
    mpf.extend_from_slice(&1u32.to_be_bytes());
    mpf.extend_from_slice(&1u32.to_be_bytes());
    mpf.extend_from_slice(&0xb002u16.to_be_bytes());
    mpf.extend_from_slice(&7u16.to_be_bytes());
    mpf.extend_from_slice(&16u32.to_be_bytes());
    mpf.extend_from_slice(&50u32.to_be_bytes());
    mpf.extend_from_slice(&0u32.to_be_bytes());
    mpf.extend_from_slice(&0x0003_0000u32.to_be_bytes());
    mpf.extend_from_slice(&total_still_size.to_be_bytes());
    mpf.extend_from_slice(&0u32.to_be_bytes());
    mpf.extend_from_slice(&0u32.to_be_bytes());
    debug_assert_eq!(mpf.len(), MPF_SEGMENT_LEN);

    let insert_pos = segs
        .iter()
        .rev()
        .find(|(m, _, _)| matches!(*m, 224..=226))
        .map_or(2, |(_, s, _)| s.end);
    let mut output = Vec::with_capacity(jpeg.len() + mpf.len());
    output.extend_from_slice(&jpeg[..insert_pos]);
    output.extend_from_slice(&mpf);
    output.extend_from_slice(&jpeg[insert_pos..]);
    Ok(output)
}

pub(crate) fn apple_still(
    jpeg: &[u8],
    identifier: &str,
    externalize_exif: bool,
) -> Result<Vec<u8>> {
    let mut tiff = crate::live_photo_still::build_live_photo_jpeg_exif(jpeg, identifier)?;
    if tiff.len() + 6 > 65533 {
        if !externalize_exif {
            return Err(Error::ConversionBlocked(vec!["Apple pairing exceeds the JPEG EXIF APP1 capacity; preserve original EXIF in a sidecar".into()]));
        }
        let original = liblivephoto_format::jpeg_exif_tiff(jpeg)
            .map_err(|_| Error::InvalidStill)?
            .ok_or(Error::InvalidStill)?;
        let le = original.starts_with(b"II");
        let ifd = be_or_le_u32(&original, 4, le)? as usize;
        let count_bytes = original
            .get(ifd..ifd + 2)
            .and_then(|b| b.try_into().ok())
            .ok_or(Error::InvalidStill)?;
        let count = if le {
            u16::from_le_bytes(count_bytes)
        } else {
            u16::from_be_bytes(count_bytes)
        };
        let mut orientation = None;
        for n in 0..usize::from(count) {
            let e = original
                .get(ifd + 2 + n * 12..ifd + 14 + n * 12)
                .ok_or(Error::InvalidStill)?;
            let word = |p: usize| {
                if le {
                    u16::from_le_bytes([e[p], e[p + 1]])
                } else {
                    u16::from_be_bytes([e[p], e[p + 1]])
                }
            };
            if word(0) == 0x0112 {
                if word(2) != 3 || be_or_le_u32(e, 4, le)? != 1 || orientation.is_some() {
                    return Err(Error::InvalidStill);
                }
                orientation = Some(word(8));
            }
        }
        let maker = crate::live_photo_still::build_apple_makernote(identifier)?;
        tiff = b"II*\0\x08\0\0\0".to_vec();
        let exif_offset = if orientation.is_some() { 38 } else { 26 };
        tiff.extend_from_slice(&(if orientation.is_some() { 2u16 } else { 1 }).to_le_bytes());
        let entries = orientation
            .map(|o| (0x0112u16, 3u16, 1u32, u32::from(o)))
            .into_iter()
            .chain(std::iter::once((0x8769, 4, 1, exif_offset)));
        for (tag, kind, count, value) in entries {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&kind.to_le_bytes());
            tiff.extend_from_slice(&count.to_le_bytes());
            tiff.extend_from_slice(&value.to_le_bytes());
        }
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x927cu16.to_le_bytes());
        tiff.extend_from_slice(&7u16.to_le_bytes());
        tiff.extend_from_slice(&(maker.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&(exif_offset + 18).to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&maker);
    }
    let payload = [b"Exif\0\0".as_slice(), tiff.as_slice()].concat();
    let found: Vec<_> = segments(jpeg)?
        .into_iter()
        .filter(|(m, _, p)| *m == 225 && jpeg[p.clone()].starts_with(b"Exif\0\0"))
        .collect();
    if found.len() > 1 {
        return Err(Error::InvalidStill);
    }
    let change = found.first().map(|(_, s, _)| s.clone()).unwrap_or(2..2);
    let output = splice(jpeg, change, &app1(&payload)?)?;
    let (_, items) = prepare_motion_still(jpeg)?;
    write_still_xmp(&output, &items, false)
}

pub(crate) fn write_still_xmp(
    jpeg: &[u8],
    items: &[MotionPhotoItem],
    replace_private: bool,
) -> Result<Vec<u8>> {
    let mut description = format!(
        r#"<rdf:Description xmlns:rdf="{RDF}" xmlns:GCamera="{CAMERA}" xmlns:Container="{CONTAINER}" xmlns:Item="{ITEM}" GCamera:MotionPhoto="0">"#
    );
    if let Some(primary) = items.first().filter(|_| items.len() > 1) {
        append_directory(
            &mut description,
            &primary.mime,
            primary.padding,
            items
                .iter()
                .skip(1)
                .map(|item| (item.mime.as_str(), item.semantic.as_str(), item.length)),
        );
    }
    description.push_str("</rdf:Description>");
    write_xmp(jpeg, &description, replace_private)
}

#[cfg(test)]
mod container_directory_tests {
    use super::append_directory;

    #[test]
    fn secondary_items_carry_explicit_zero_padding_for_exiftool_array_parsing() {
        let mut description = String::new();
        append_directory(
            &mut description,
            "image/jpeg",
            503_499,
            [
                ("image/jpeg", "GainMap", 79_632),
                ("video/mp4", "MotionPhoto", 4_153_569),
            ]
            .into_iter(),
        );
        assert_eq!(description.matches("<Container:Item ").count(), 3);
        assert_eq!(description.matches("Item:Padding=").count(), 3);
        assert_eq!(description.matches("Item:Padding=\"0\"").count(), 2);
        assert!(description.contains("Item:Padding=\"503499\""));

        let packet = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" GCamera:MotionPhoto="1">{description}</rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let parsed = crate::android::parse_xmp_with_vendor(packet.as_bytes()).unwrap();
        assert_eq!(parsed.items.len(), 3);
        assert_eq!(parsed.items[0].padding, 503_499);
        assert_eq!(parsed.items[1].padding, 0);
        assert_eq!(parsed.items[2].padding, 0);
        assert_eq!(parsed.items[1].length, 79_632);
        assert_eq!(parsed.items[2].length, 4_153_569);
    }

    #[test]
    fn zero_primary_padding_keeps_byte_locked_secondary_serialization() {
        let mut description = String::new();
        append_directory(
            &mut description,
            "image/jpeg",
            0,
            [("video/quicktime", "MotionPhoto", 14_043)].into_iter(),
        );
        assert_eq!(
            description,
            r#"<Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0" Item:Padding="0"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="video/quicktime" Item:Semantic="MotionPhoto" Item:Length="14043"/></rdf:li></rdf:Seq></Container:Directory>"#
        );
    }
}
