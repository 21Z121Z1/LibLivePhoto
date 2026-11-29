//! Bounded random-access indexing and streaming extraction of standard files.
//! The index validates directory and container boundaries, not movie sample tables.
use crate::{ByteRange, MediaTime, MotionPhotoReadError as Error};
use liblivephoto_format::isobmff::{parse_boxes, parse_meta_box};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};

type Result<T> = std::result::Result<T, Error>;

// A virtual immutable file for validating composed headers without copying mdat.
pub(crate) struct SliceChain<'a> {
    chunks: &'a [&'a [u8]],
    position: u64,
    length: u64,
}
impl<'a> SliceChain<'a> {
    pub(crate) fn new(chunks: &'a [&'a [u8]]) -> Self {
        Self {
            chunks,
            position: 0,
            length: chunks.iter().map(|c| c.len() as u64).sum(),
        }
    }
}
impl Read for SliceChain<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let mut skip = self.position;
        for chunk in self.chunks {
            if skip >= chunk.len() as u64 {
                skip -= chunk.len() as u64;
                continue;
            }
            let n = out.len().min(chunk.len() - skip as usize);
            out[..n].copy_from_slice(&chunk[skip as usize..skip as usize + n]);
            self.position += n as u64;
            return Ok(n);
        }
        Ok(0)
    }
}
impl Seek for SliceChain<'_> {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let pos = match from {
            SeekFrom::Start(p) => i128::from(p),
            SeekFrom::End(p) => i128::from(self.length) + i128::from(p),
            SeekFrom::Current(p) => i128::from(self.position) + i128::from(p),
        };
        self.position = u64::try_from(pos)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid seek"))?;
        Ok(self.position)
    }
}
#[derive(Debug)]
pub struct RangeReader<R> {
    reader: R,
    length: u64,
}
impl<R: Read + Seek> RangeReader<R> {
    pub fn new(mut reader: R) -> Result<Self> {
        let length = reader.seek(SeekFrom::End(0))?;
        Ok(Self { reader, length })
    }
    pub fn len(&self) -> u64 {
        self.length
    }
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }
    pub fn into_inner(self) -> R {
        self.reader
    }
    fn check(&self, r: ByteRange) -> Result<u64> {
        r.upper_bound
            .checked_sub(r.lower_bound)
            .filter(|_| r.upper_bound <= self.length)
            .ok_or(Error::InvalidResource)
    }
    pub fn read_range(&mut self, r: ByteRange, max_bytes: usize) -> Result<Vec<u8>> {
        let len = self.check(r)?;
        if len > max_bytes as u64 {
            return Err(Error::InputLimit);
        }
        self.reader.seek(SeekFrom::Start(r.lower_bound))?;
        let mut bytes = vec![0; usize::try_from(len).map_err(|_| Error::InputLimit)?];
        self.reader.read_exact(&mut bytes)?;
        Ok(bytes)
    }
    pub fn copy_range(&mut self, r: ByteRange, mut writer: impl Write) -> Result<u64> {
        let len = self.check(r)?;
        self.reader.seek(SeekFrom::Start(r.lower_bound))?;
        let copied = std::io::copy(&mut self.reader.by_ref().take(len), &mut writer)?;
        if copied != len {
            return Err(Error::InvalidResource);
        }
        Ok(copied)
    }
}
#[derive(Debug, Clone, Copy)]
pub struct IndexOptions {
    pub max_file_bytes: u64,
    pub max_metadata_bytes: usize,
    pub max_boxes: usize,
}
impl Default for IndexOptions {
    fn default() -> Self {
        Self {
            max_file_bytes: 16 * 1024 * 1024 * 1024,
            max_metadata_bytes: 16 * 1024 * 1024,
            max_boxes: 65536,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MotionPhotoIndex {
    #[serde(with = "crate::json::decimal_u64")]
    pub source_length: u64,
    pub still: ByteRange,
    pub movie: ByteRange,
    pub still_mime: String,
    pub movie_mime: String,
    pub presentation: Option<MediaTime>,
    /// Fixed value "directory_and_container_headers"; sample validation requires parse().
    pub validation_scope: String,
}
#[derive(Debug)]
struct Header {
    kind: [u8; 4],
    start: u64,
    data: u64,
    end: u64,
}
fn range(start: u64, end: u64) -> Result<ByteRange> {
    ByteRange::new(start, end).map_err(Error::from)
}
fn headers<R: Read + Seek>(
    r: &mut RangeReader<R>,
    extent: ByteRange,
    max: usize,
) -> Result<Vec<Header>> {
    r.check(extent)?;
    let mut pos = extent.lower_bound;
    let mut boxes = Vec::new();
    while pos < extent.upper_bound {
        if boxes.len() >= max || extent.upper_bound - pos < 8 {
            return Err(Error::InvalidResource);
        }
        let raw = r.read_range(range(pos, pos + 8)?, 8)?;
        let size = u32::from_be_bytes(raw[..4].try_into().unwrap());
        let (size, head) = if size == 1 {
            if extent.upper_bound - pos < 16 {
                return Err(Error::InvalidResource);
            }
            let large = r.read_range(range(pos + 8, pos + 16)?, 8)?;
            (u64::from_be_bytes(large.try_into().unwrap()), 16)
        } else if size == 0 {
            (extent.upper_bound - pos, 8)
        } else {
            (u64::from(size), 8)
        };
        let end = pos
            .checked_add(size)
            .filter(|end| *end <= extent.upper_bound && size >= head)
            .ok_or(Error::InvalidResource)?;
        boxes.push(Header {
            kind: raw[4..8].try_into().unwrap(),
            start: pos,
            data: pos + head,
            end,
        });
        pos = end;
    }
    Ok(boxes)
}

// BufRead scanning handles JPEG byte stuffing, restart markers and multiple scans.
// Only APP1 metadata is allocated; compressed pixels pass through a fixed buffer.
fn jpeg_xmp<R: Read + Seek>(
    r: &mut RangeReader<R>,
    options: IndexOptions,
) -> Result<(Vec<u8>, u64)> {
    r.reader.seek(SeekFrom::Start(0))?;
    let mut reader = BufReader::with_capacity(64 * 1024, r.reader.by_ref().take(r.length));
    fn byte(r: &mut impl Read) -> Result<u8> {
        let mut b = [0];
        r.read_exact(&mut b)?;
        Ok(b[0])
    }
    if byte(&mut reader)? != 255 || byte(&mut reader)? != 216 {
        return Err(Error::InvalidStill);
    }
    let mut pos = 2u64;
    let mut entropy = false;
    let mut xmp = None;
    let mut markers = 0usize;
    loop {
        if entropy {
            loop {
                let buf = reader.fill_buf()?;
                if buf.is_empty() {
                    return Err(Error::InvalidStill);
                }
                let n = buf.iter().position(|b| *b == 255).unwrap_or(buf.len());
                let found = n < buf.len();
                reader.consume(n);
                pos += n as u64;
                if found {
                    break;
                }
            }
        }
        if byte(&mut reader)? != 255 {
            return Err(Error::InvalidStill);
        }
        pos += 1;
        let mut m = byte(&mut reader)?;
        pos += 1;
        while m == 255 {
            m = byte(&mut reader)?;
            pos += 1;
        }
        if entropy && (m == 0 || (208..=215).contains(&m)) {
            continue;
        }
        entropy = false;
        markers += 1;
        if markers > options.max_boxes {
            return Err(Error::ScanLimit);
        }
        if m == 217 {
            return Ok((xmp.ok_or(Error::Unrecognized)?, pos));
        }
        if m == 0 || m == 216 {
            return Err(Error::InvalidStill);
        }
        if m == 1 || (208..=215).contains(&m) {
            continue;
        }
        let size = u16::from_be_bytes([byte(&mut reader)?, byte(&mut reader)?]);
        pos += 2;
        if size < 2 {
            return Err(Error::InvalidStill);
        }
        let len = usize::from(size) - 2;
        if len > options.max_metadata_bytes {
            return Err(Error::InputLimit);
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body)?;
        pos += len as u64;
        const PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
        if m == 225 && body.starts_with(PREFIX) {
            if xmp.is_some() {
                return Err(Error::InvalidStill);
            }
            xmp = Some(body[PREFIX.len()..].to_vec());
        }
        if m == 218 {
            entropy = true;
        }
    }
}
fn heif_xmp<R: Read + Seek>(
    r: &mut RangeReader<R>,
    top: &[Header],
    options: IndexOptions,
) -> Result<Vec<u8>> {
    let metas = top
        .iter()
        .filter(|b| b.kind == *b"meta")
        .collect::<Vec<_>>();
    if metas.len() != 1 {
        return Err(Error::InvalidStill);
    }
    let m = metas[0];
    let bytes = r.read_range(range(m.start, m.end)?, options.max_metadata_bytes)?;
    let bh = parse_boxes(&bytes, 0..bytes.len()).map_err(|_| Error::InvalidStill)?;
    let meta = parse_meta_box(&bytes, &bh[0]).map_err(|_| Error::InvalidStill)?;
    let item =
        crate::heif_io::primary_xmp(&bytes, &meta.iinf, meta.primary_item_id, meta.iref.as_ref())?
            .ok_or(Error::Unrecognized)?;
    let loc = meta
        .iloc
        .entries
        .iter()
        .find(|e| e.item_id == item.item_id)
        .ok_or(Error::InvalidStill)?;
    if loc.data_reference_index != 0 {
        return Err(Error::InvalidStill);
    }
    let base = match loc.construction_method {
        0 => 0,
        1 => m.start + meta.idat.as_ref().ok_or(Error::InvalidStill)?.data_start as u64,
        _ => return Err(Error::InvalidStill),
    };
    let mut out = Vec::new();
    for e in &loc.extents {
        let start = base
            .checked_add(
                loc.resolved_extent_offset(e)
                    .map_err(|_| Error::InvalidStill)?,
            )
            .ok_or(Error::InvalidStill)?;
        let end = start.checked_add(e.length).ok_or(Error::InvalidStill)?;
        if end
            > top
                .iter()
                .find(|b| b.kind == *b"mpvd")
                .map_or(r.len(), |b| b.start)
        {
            return Err(Error::InvalidStill);
        }
        let budget = options
            .max_metadata_bytes
            .min(4 * 1024 * 1024)
            .checked_sub(out.len())
            .ok_or(Error::InputLimit)?;
        out.extend_from_slice(&r.read_range(range(start, end)?, budget)?);
    }
    Ok(out)
}
impl MotionPhotoIndex {
    pub fn read<R: Read + Seek>(
        reader: &mut RangeReader<R>,
        options: IndexOptions,
    ) -> Result<Self> {
        let size = reader.len();
        if size > options.max_file_bytes {
            return Err(Error::InputLimit);
        }
        let prefix = reader.read_range(range(0, size.min(16))?, 16)?;
        let (packet, eoi, top) = if prefix.starts_with(&[255, 216]) {
            let (xmp, end) = jpeg_xmp(reader, options)?;
            (xmp, Some(end), Vec::new())
        } else if prefix.get(4..8) == Some(b"ftyp") {
            let top = headers(reader, range(0, size)?, options.max_boxes)?;
            let xmp = heif_xmp(reader, &top, options)?;
            (xmp, None, top)
        } else {
            return Err(Error::Unrecognized);
        };
        let mut x = crate::android::parse_xmp(&packet)?;
        if !x.motion_photo_enabled {
            return Err(Error::Unrecognized);
        }
        if x.items.is_empty() {
            let len = x
                .legacy_micro_video_offset
                .filter(|n| *n > 0)
                .ok_or(Error::Unrecognized)? as u64;
            x.items = vec![
                crate::model::MotionPhotoItem {
                    mime: "image/jpeg".into(),
                    semantic: "Primary".into(),
                    length: 0,
                    padding: 0,
                },
                crate::model::MotionPhotoItem {
                    mime: "video/mp4".into(),
                    semantic: "MotionPhoto".into(),
                    length: len,
                    padding: 0,
                },
            ];
        } else if x.version != Some(1) {
            return Err(Error::StrictViolation);
        }
        crate::android::validate_directory(&x.items)?;
        let (mut still, movie) = crate::android::derive_jpeg_style_ranges(&x.items, size)?;
        if let Some(end) = eoi {
            if x.items[0].mime != "image/jpeg" {
                return Err(Error::InvalidStill);
            }
            let declared_primary_end = size
                .checked_sub(
                    x.items
                        .iter()
                        .skip(1)
                        .try_fold(x.items[0].padding, |n, i| n.checked_add(i.length))
                        .ok_or(Error::InvalidResource)?,
                )
                .ok_or(Error::InvalidResource)?;
            // MPF gain maps or vendor bytes can follow the first JPEG EOI inside
            // the primary item. The directory still owns that complete extent.
            if end > declared_primary_end {
                return Err(Error::InvalidStill);
            }
        } else {
            if !matches!(x.items[0].mime.as_str(), "image/heic" | "image/avif") {
                return Err(Error::InvalidStill);
            }
            let mpvds = top
                .iter()
                .filter(|b| b.kind == *b"mpvd")
                .collect::<Vec<_>>();
            if mpvds.len() != 1 {
                return Err(Error::InvalidStill);
            }
            let mpvd = mpvds[0];
            if mpvd.data != movie.lower_bound
                || mpvd.end != movie.upper_bound
                || x.items[0].padding != mpvd.data - mpvd.start
                || x.items.len() != 2
            {
                return Err(Error::InvalidResource);
            }
            still.upper_bound = mpvd.start;
        }
        let video = headers(reader, movie, options.max_boxes)?;
        let ftyp = video
            .first()
            .filter(|b| b.kind == *b"ftyp" && b.end - b.data >= 8)
            .ok_or(Error::InvalidResource)?;
        if !video.iter().any(|b| b.kind == *b"moov") || !video.iter().any(|b| b.kind == *b"mdat") {
            return Err(Error::InvalidResource);
        }
        let brand = reader.read_range(range(ftyp.data, ftyp.data + 4)?, 4)?;
        let presentation = match x.presentation_timestamp_us {
            None | Some(-1) => None,
            Some(t) if t >= 0 => MediaTime::new(t, 1_000_000),
            _ => return Err(Error::InvalidPresentation),
        };
        Ok(Self {
            source_length: size,
            still,
            movie,
            still_mime: x.items[0].mime.clone(),
            movie_mime: if brand == b"qt  " {
                "video/quicktime"
            } else {
                "video/mp4"
            }
            .into(),
            presentation,
            validation_scope: "directory_and_container_headers".into(),
        })
    }
    pub fn extract_movie<R: Read + Seek>(
        &self,
        reader: &mut RangeReader<R>,
        writer: impl Write,
    ) -> Result<u64> {
        if reader.len() != self.source_length {
            return Err(Error::InvalidResource);
        }
        reader.copy_range(self.movie, writer)
    }
}
