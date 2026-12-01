//! Standalone ISO BMFF movie (MP4/MOV) structural metadata parsing.
//!
//! This module reports declared container facts only. It never decodes frames,
//! assigns product roles or rewrites bytes. Every box list is bounded and every
//! numeric conversion is checked, so malformed input returns a FormatError
//! instead of panicking, dividing by zero or overflowing.
//!
//! Fragmented movies (moof / mvex) are outside this contract and reported as
//! FormatError::Unsupported.

use std::io::{Read, Seek, SeekFrom};

use crate::cursor::{Cursor, Endian};
use crate::error::{FormatError, Result};
use crate::fourcc::FourCC;

use super::boxes::{parse_boxes, read_full_box_header};
use super::model::BoxHeader;

/// Upper bound for one embedded movie payload (256 MiB).
const MAX_MOVIE_BYTES: usize = 256 * 1024 * 1024;
/// Upper bound for one streaming `ftyp` payload (1 KiB). The major brand and
/// the compatible-brand list are tiny; anything larger is not a movie header.
const MAX_FTYP_BYTES: usize = 1024;
/// Upper bound for one top-level box list, matching the in-memory parser.
const MAX_TOP_LEVEL_BOXES: usize = 65536;
const MAX_TRACKS: usize = 256;
const MAX_EDITS: usize = 4096;
const MAX_SAMPLE_ENTRIES: usize = 256;
/// 1.0 in 16.16 fixed point: the tkhd matrix normalization.
const MATRIX_UNITY: i32 = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieDuration {
    pub value: i64,
    pub timescale: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MovieTrackKind {
    Video,
    Audio,
    Metadata,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieEdit {
    pub movie_duration: u64,
    pub media_time: i64,
    pub rate_integer: i16,
    pub rate_fraction: i16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieTrackInfo {
    pub track_id: u32,
    pub kind: MovieTrackKind,
    /// mdhd media timescale.
    pub timescale: u32,
    /// mdhd media duration, in timescale units.
    pub duration: i64,
    pub edits: Vec<MovieEdit>,
    /// Sum of elst segment durations divided by the movie timescale. None when
    /// the track has no edit list, the movie has no mvhd, or the movie
    /// timescale is zero.
    pub presentation_duration: Option<MovieDuration>,
    /// Coded sample-entry dimensions. The tkhd fixed-point fields are only used
    /// as a fallback when the video sample entry does not declare both axes.
    pub coded_width: Option<u16>,
    pub coded_height: Option<u16>,
    /// Raw tkhd matrix words in a, b, u, c, d, v, x, y, w order. The linear
    /// part is 16.16 fixed point and u, v, w are 2.30 fixed point. No
    /// floating-point conversion is performed.
    pub matrix: [i32; 9],
    /// stsd sample entry fourcc values in declaration order. Bytes that are not
    /// printable ASCII are escaped with a backslash-x hex sequence.
    pub sample_entries: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieInfo {
    pub size_bytes: u64,
    pub major_brand: Option<String>,
    pub minor_version: u32,
    pub compatible_brands: Vec<String>,
    /// True only when a top-level mdat exists and moov starts before it.
    pub moov_before_mdat: bool,
    pub movie_timescale: Option<u32>,
    pub movie_duration: Option<MovieDuration>,
    pub tracks: Vec<MovieTrackInfo>,
}

fn find<'a>(children: &'a [BoxHeader], kind: &[u8; 4]) -> Option<&'a BoxHeader> {
    children
        .iter()
        .find(|header| header.kind.as_bytes() == kind)
}

fn fourcc_text(bytes: &[u8]) -> Result<String> {
    let array: [u8; 4] = bytes
        .try_into()
        .map_err(|_| FormatError::invalid("fourcc", "expected exactly 4 bytes"))?;
    Ok(FourCC::new(array).to_string())
}

fn fragmented(kind: &[u8; 4]) -> FormatError {
    FormatError::Unsupported {
        context: "fragmented movie",
        value: u64::from(u32::from_be_bytes(*kind)),
    }
}

fn parse_ftyp_payload(payload: &[u8]) -> Result<(String, u32, Vec<String>)> {
    if payload.len() < 8 {
        return Err(FormatError::invalid(
            "ftyp",
            "payload is shorter than the 8-byte major brand and minor version",
        ));
    }
    let major_brand = fourcc_text(&payload[..4])?;
    let minor_version = u32::from_be_bytes(
        payload[4..8]
            .try_into()
            .map_err(|_| FormatError::invalid("ftyp", "minor version is truncated"))?,
    );
    let (brand_chunks, trailing) = payload[8..].as_chunks::<4>();
    if !trailing.is_empty() {
        return Err(FormatError::invalid(
            "ftyp",
            format!(
                "compatible brand bytes {} are not a multiple of 4",
                payload.len() - 8
            ),
        ));
    }
    let compatible_brands = brand_chunks
        .iter()
        .map(|chunk| FourCC::new(*chunk).to_string())
        .collect();
    Ok((major_brand, minor_version, compatible_brands))
}

fn parse_mvhd(data: &[u8], header: &BoxHeader) -> Result<(u32, MovieDuration)> {
    let mut cursor = Cursor::bounded(data, header.payload_range(), Endian::Big, "mvhd")?;
    let (version, _flags) = read_full_box_header(&mut cursor)?;
    let (timescale, duration) = match version {
        0 => {
            cursor.skip(8)?;
            let timescale = cursor.read_u32()?;
            let duration = u64::from(cursor.read_u32()?);
            (timescale, duration)
        }
        1 => {
            cursor.skip(16)?;
            let timescale = cursor.read_u32()?;
            let duration = cursor.read_u64()?;
            (timescale, duration)
        }
        other => {
            return Err(FormatError::Unsupported {
                context: "mvhd version",
                value: u64::from(other),
            })
        }
    };
    let value = i64::try_from(duration).map_err(|_| FormatError::overflow("mvhd duration"))?;
    Ok((timescale, MovieDuration { value, timescale }))
}

fn parse_mdhd(data: &[u8], header: &BoxHeader) -> Result<(u32, i64)> {
    let mut cursor = Cursor::bounded(data, header.payload_range(), Endian::Big, "mdhd")?;
    let (version, _flags) = read_full_box_header(&mut cursor)?;
    let (timescale, duration) = match version {
        0 => {
            cursor.skip(8)?;
            let timescale = cursor.read_u32()?;
            let duration = u64::from(cursor.read_u32()?);
            (timescale, duration)
        }
        1 => {
            cursor.skip(16)?;
            let timescale = cursor.read_u32()?;
            let duration = cursor.read_u64()?;
            (timescale, duration)
        }
        other => {
            return Err(FormatError::Unsupported {
                context: "mdhd version",
                value: u64::from(other),
            })
        }
    };
    let duration = i64::try_from(duration).map_err(|_| FormatError::overflow("mdhd duration"))?;
    Ok((timescale, duration))
}

fn parse_hdlr(data: &[u8], header: &BoxHeader) -> Result<MovieTrackKind> {
    let mut cursor = Cursor::bounded(data, header.payload_range(), Endian::Big, "hdlr")?;
    let (_version, _flags) = read_full_box_header(&mut cursor)?;
    let _pre_defined = cursor.read_u32()?;
    let handler: [u8; 4] = cursor
        .take(4)?
        .try_into()
        .map_err(|_| FormatError::invalid("hdlr", "handler type is truncated"))?;
    Ok(match &handler {
        b"vide" => MovieTrackKind::Video,
        b"soun" => MovieTrackKind::Audio,
        b"meta" | b"mdta" => MovieTrackKind::Metadata,
        _ => MovieTrackKind::Unknown,
    })
}

struct TkhdInfo {
    track_id: u32,
    matrix: [i32; 9],
    fixed_width: Option<u16>,
    fixed_height: Option<u16>,
}

fn fixed_16_16_dimension(raw: u32) -> Option<u16> {
    let whole = raw >> 16;
    if whole == 0 {
        return None;
    }
    u16::try_from(whole).ok()
}

fn parse_tkhd(data: &[u8], header: &BoxHeader) -> Result<TkhdInfo> {
    let mut cursor = Cursor::bounded(data, header.payload_range(), Endian::Big, "tkhd")?;
    let (version, _flags) = read_full_box_header(&mut cursor)?;
    let track_id = match version {
        0 => {
            cursor.skip(8)?;
            let track_id = cursor.read_u32()?;
            cursor.skip(4)?;
            let _duration = cursor.read_u32()?;
            track_id
        }
        1 => {
            cursor.skip(16)?;
            let track_id = cursor.read_u32()?;
            cursor.skip(4)?;
            let _duration = cursor.read_u64()?;
            track_id
        }
        other => {
            return Err(FormatError::Unsupported {
                context: "tkhd version",
                value: u64::from(other),
            })
        }
    };
    cursor.skip(8)?; // reserved
    cursor.skip(8)?; // layer, alternate group, volume, reserved
    let mut matrix = [0i32; 9];
    for value in &mut matrix {
        *value = cursor.read_u32()? as i32;
    }
    let width = cursor.read_u32()?;
    let height = cursor.read_u32()?;
    Ok(TkhdInfo {
        track_id,
        matrix,
        fixed_width: fixed_16_16_dimension(width),
        fixed_height: fixed_16_16_dimension(height),
    })
}

fn parse_elst(data: &[u8], header: &BoxHeader) -> Result<Vec<MovieEdit>> {
    let mut cursor = Cursor::bounded(data, header.payload_range(), Endian::Big, "elst")?;
    let (version, _flags) = read_full_box_header(&mut cursor)?;
    let entry_width = match version {
        0 => 12usize,
        1 => 20usize,
        other => {
            return Err(FormatError::Unsupported {
                context: "elst version",
                value: u64::from(other),
            })
        }
    };
    let count =
        usize::try_from(cursor.read_u32()?).map_err(|_| FormatError::overflow("elst count"))?;
    if count > MAX_EDITS {
        return Err(FormatError::invalid(
            "elst",
            format!("edit count {count} exceeds {}", MAX_EDITS),
        ));
    }
    if count > cursor.remaining() / entry_width {
        return Err(FormatError::invalid(
            "elst",
            format!("declares {count} edits beyond the box boundary"),
        ));
    }
    let mut edits = Vec::with_capacity(count);
    for _ in 0..count {
        let (movie_duration, media_time) = if entry_width == 12 {
            (
                u64::from(cursor.read_u32()?),
                i64::from(cursor.read_u32()? as i32),
            )
        } else {
            (cursor.read_u64()?, cursor.read_u64()? as i64)
        };
        let rate_integer = cursor.read_u16()? as i16;
        let rate_fraction = cursor.read_u16()? as i16;
        edits.push(MovieEdit {
            movie_duration,
            media_time,
            rate_integer,
            rate_fraction,
        });
    }
    Ok(edits)
}

struct StsdInfo {
    sample_entries: Vec<String>,
    video_dimensions: Option<(u16, u16)>,
}

fn parse_stsd(data: &[u8], header: &BoxHeader, track_kind: MovieTrackKind) -> Result<StsdInfo> {
    let mut cursor = Cursor::bounded(data, header.payload_range(), Endian::Big, "stsd")?;
    let (_version, _flags) = read_full_box_header(&mut cursor)?;
    let count =
        usize::try_from(cursor.read_u32()?).map_err(|_| FormatError::overflow("stsd count"))?;
    if count > MAX_SAMPLE_ENTRIES {
        return Err(FormatError::invalid(
            "stsd",
            format!("entry count {count} exceeds {}", MAX_SAMPLE_ENTRIES),
        ));
    }
    let entries = parse_boxes(data, cursor.position()..cursor.end())?;
    if entries.len() != count {
        return Err(FormatError::invalid(
            "stsd",
            format!("declared {count} sample entries, parsed {}", entries.len()),
        ));
    }
    let sample_entries = entries.iter().map(|entry| entry.kind.to_string()).collect();
    let video_dimensions = if track_kind == MovieTrackKind::Video {
        entries.first().and_then(|entry| {
            let payload = data.get(entry.payload_range())?;
            // VisualSampleEntry width/height follow the 78-byte sample entry
            // header at payload offsets 24 and 26.
            if payload.len() < 28 {
                return None;
            }
            let width = u16::from_be_bytes([payload[24], payload[25]]);
            let height = u16::from_be_bytes([payload[26], payload[27]]);
            (width != 0 && height != 0).then_some((width, height))
        })
    } else {
        None
    };
    Ok(StsdInfo {
        sample_entries,
        video_dimensions,
    })
}

fn presentation_duration(
    movie_timescale: Option<u32>,
    edits: &[MovieEdit],
) -> Result<Option<MovieDuration>> {
    let Some(timescale) = movie_timescale.filter(|scale| *scale != 0) else {
        return Ok(None);
    };
    let mut total = 0i128;
    for edit in edits {
        total = total
            .checked_add(i128::from(edit.movie_duration))
            .ok_or_else(|| FormatError::overflow("elst presentation duration"))?;
    }
    let value =
        i64::try_from(total).map_err(|_| FormatError::overflow("elst presentation duration"))?;
    Ok(Some(MovieDuration { value, timescale }))
}

fn parse_track(
    data: &[u8],
    trak: &BoxHeader,
    movie_timescale: Option<u32>,
) -> Result<MovieTrackInfo> {
    let children = parse_boxes(data, trak.payload_range())?;
    let tkhd_header = find(&children, b"tkhd")
        .ok_or_else(|| FormatError::invalid("trak", "tkhd box is missing"))?;
    let tkhd = parse_tkhd(data, tkhd_header)?;

    let mdia = find(&children, b"mdia")
        .ok_or_else(|| FormatError::invalid("trak", "mdia box is missing"))?;
    let mdia_children = parse_boxes(data, mdia.payload_range())?;
    let mdhd_header = find(&mdia_children, b"mdhd")
        .ok_or_else(|| FormatError::invalid("mdia", "mdhd box is missing"))?;
    let (timescale, duration) = parse_mdhd(data, mdhd_header)?;
    let kind = match find(&mdia_children, b"hdlr") {
        Some(hdlr) => parse_hdlr(data, hdlr)?,
        None => MovieTrackKind::Unknown,
    };

    let mut sample_entries = Vec::new();
    let mut entry_dimensions = None;
    if let Some(minf) = find(&mdia_children, b"minf") {
        let minf_children = parse_boxes(data, minf.payload_range())?;
        if let Some(stbl) = find(&minf_children, b"stbl") {
            let stbl_children = parse_boxes(data, stbl.payload_range())?;
            if let Some(stsd) = find(&stbl_children, b"stsd") {
                let info = parse_stsd(data, stsd, kind)?;
                sample_entries = info.sample_entries;
                entry_dimensions = info.video_dimensions;
            }
        }
    }

    let mut edits = Vec::new();
    let mut edit_list_present = false;
    if let Some(edts) = find(&children, b"edts") {
        let edts_children = parse_boxes(data, edts.payload_range())?;
        if let Some(elst) = find(&edts_children, b"elst") {
            edit_list_present = true;
            edits = parse_elst(data, elst)?;
        }
    }
    let presentation_duration = if edit_list_present {
        presentation_duration(movie_timescale, &edits)?
    } else {
        None
    };

    let (coded_width, coded_height) = if kind == MovieTrackKind::Video {
        match entry_dimensions {
            Some((width, height)) => (Some(width), Some(height)),
            None => (tkhd.fixed_width, tkhd.fixed_height),
        }
    } else {
        (None, None)
    };

    Ok(MovieTrackInfo {
        track_id: tkhd.track_id,
        kind,
        timescale,
        duration,
        edits,
        presentation_duration,
        coded_width,
        coded_height,
        matrix: tkhd.matrix,
        sample_entries,
    })
}

/// Parse declared movie structure from a complete, non-fragmented MP4/MOV stream.
///
/// The parser never decodes samples, never assigns product roles and never
/// rewrites input. Missing optional boxes stay None/empty; missing moov,
/// truncated boxes and unsupported header versions are errors.
pub fn parse_movie_info(data: &[u8]) -> Result<MovieInfo> {
    if data.len() > MAX_MOVIE_BYTES {
        return Err(FormatError::Unsupported {
            context: "movie input size",
            value: data.len() as u64,
        });
    }
    let top_level = parse_boxes(data, 0..data.len())?;
    if top_level
        .iter()
        .any(|header| header.kind.as_bytes() == b"moof")
    {
        return Err(fragmented(b"moof"));
    }
    let ftyp_payload = match find(&top_level, b"ftyp") {
        Some(ftyp) => Some(
            data.get(ftyp.payload_range())
                .ok_or_else(|| FormatError::invalid("ftyp", "payload is outside the input"))?,
        ),
        None => None,
    };
    let moov = find(&top_level, b"moov")
        .ok_or_else(|| FormatError::invalid("movie", "moov box is missing"))?;
    let moov_bytes = data
        .get(moov.box_range())
        .ok_or_else(|| FormatError::invalid("moov", "box is outside the input"))?;
    let mdat_start = find(&top_level, b"mdat").map(|mdat| mdat.box_start);
    let moov_before_mdat = mdat_start.is_some_and(|start| moov.box_start < start);
    parse_movie_info_parts(
        ftyp_payload,
        moov_bytes,
        data.len() as u64,
        moov_before_mdat,
    )
}

/// Parse declared movie structure by seeking through the top-level boxes.
///
/// The reader must be positioned at the first byte of the movie. Only the
/// `ftyp` payload (at most 1 KiB) and the `moov` box (at most `max_moov_bytes`)
/// are read; the payload of `mdat` and every other box is skipped with a seek,
/// so a multi-gigabyte movie costs a bounded amount of I/O. Top-level `moof`
/// and in-`moov` `mvex` boxes are reported as fragmented movies.
///
/// `MovieInfo::size_bytes` is the total length from the reader's start position
/// to its end, exactly like the in-memory parser reports the input length. A
/// caller that needs movie-relative sizes for a movie embedded in a larger file
/// should present a reader bounded to the movie range (the core crate's
/// streaming export does this with a range adapter).
pub fn parse_movie_info_reader<R: Read + Seek>(
    reader: &mut R,
    max_moov_bytes: usize,
) -> Result<MovieInfo> {
    let start = reader
        .stream_position()
        .map_err(|error| reader_io_error("movie reader position", error, 0, 0, 0))?;
    let end = reader
        .seek(SeekFrom::End(0))
        .map_err(|error| reader_io_error("movie reader length", error, start, 0, 0))?;
    if end < start {
        return Err(FormatError::invalid(
            "movie",
            "reader end precedes the movie start position",
        ));
    }
    let mut position = start;
    let mut box_count = 0usize;
    let mut ftyp_payload: Option<Vec<u8>> = None;
    let mut moov_bytes: Option<Vec<u8>> = None;
    let mut moov_start = 0u64;
    let mut mdat_start: Option<u64> = None;
    while position < end {
        box_count += 1;
        if box_count > MAX_TOP_LEVEL_BOXES {
            return Err(FormatError::invalid(
                "top-level ISOBMFF box list",
                format!("box count exceeds {}", MAX_TOP_LEVEL_BOXES),
            ));
        }
        let remaining = end - position;
        if remaining < 8 {
            return Err(FormatError::invalid(
                "top-level ISOBMFF box",
                "box header is truncated",
            ));
        }
        let mut header = [0u8; 8];
        read_exact_at(reader, position, &mut header, end)?;
        let size32 = u32::from_be_bytes(
            header[..4]
                .try_into()
                .map_err(|_| FormatError::invalid("top-level ISOBMFF box", "size is truncated"))?,
        );
        let kind: [u8; 4] = header[4..]
            .try_into()
            .map_err(|_| FormatError::invalid("top-level ISOBMFF box", "type is truncated"))?;
        let (size, header_size) = match size32 {
            // A zero size means the box extends to the end of the input,
            // matching the in-memory parser.
            0 => (remaining, 8u64),
            1 => {
                if remaining < 16 {
                    return Err(FormatError::invalid(
                        "top-level ISOBMFF box",
                        "largesize header is truncated",
                    ));
                }
                let mut largesize = [0u8; 8];
                read_exact_at(reader, position + 8, &mut largesize, end)?;
                let size = u64::from_be_bytes(largesize);
                if size < 16 {
                    return Err(FormatError::invalid(
                        "top-level ISOBMFF box",
                        format!("box declares size {size}, smaller than its 16-byte header"),
                    ));
                }
                (size, 16u64)
            }
            value => {
                let size = u64::from(value);
                if size < 8 {
                    return Err(FormatError::invalid(
                        "top-level ISOBMFF box",
                        format!("box declares size {size}, smaller than its 8-byte header"),
                    ));
                }
                (size, 8u64)
            }
        };
        let box_end = position
            .checked_add(size)
            .ok_or_else(|| FormatError::overflow("ISOBMFF box size"))?;
        if box_end > end {
            return Err(FormatError::invalid(
                "top-level ISOBMFF box",
                format!("box ends at {box_end}, the input ends at {end}"),
            ));
        }
        match &kind {
            b"ftyp" => {
                if ftyp_payload.is_some() {
                    return Err(FormatError::invalid("ftyp", "duplicate ftyp box"));
                }
                let payload_len = usize::try_from(size - header_size)
                    .map_err(|_| FormatError::overflow("ftyp payload size"))?;
                if payload_len > MAX_FTYP_BYTES {
                    return Err(FormatError::Unsupported {
                        context: "ftyp payload size",
                        value: payload_len as u64,
                    });
                }
                let mut payload = vec![0u8; payload_len];
                read_exact_at(reader, position + header_size, &mut payload, end)?;
                ftyp_payload = Some(payload);
            }
            b"moov" => {
                if moov_bytes.is_some() {
                    return Err(FormatError::invalid("moov", "duplicate moov box"));
                }
                if size > max_moov_bytes as u64 {
                    return Err(FormatError::Unsupported {
                        context: "moov box size",
                        value: size,
                    });
                }
                let moov_len =
                    usize::try_from(size).map_err(|_| FormatError::overflow("moov box size"))?;
                let mut buffer = vec![0u8; moov_len];
                read_exact_at(reader, position, &mut buffer, end)?;
                moov_start = position;
                moov_bytes = Some(buffer);
            }
            b"moof" => return Err(fragmented(b"moof")),
            b"mdat" => {
                mdat_start.get_or_insert(position);
            }
            _ => {}
        }
        position = box_end;
    }
    let moov_bytes =
        moov_bytes.ok_or_else(|| FormatError::invalid("movie", "moov box is missing"))?;
    let moov_before_mdat = mdat_start.is_some_and(|start| moov_start < start);
    parse_movie_info_parts(
        ftyp_payload.as_deref(),
        &moov_bytes,
        end - start,
        moov_before_mdat,
    )
}

/// Shared assembly step for both parsers. `moov` is the complete moov box
/// (header included) so every nested offset is relative to that buffer;
/// `size_bytes` is supplied by the caller's framing.
fn parse_movie_info_parts(
    ftyp_payload: Option<&[u8]>,
    moov: &[u8],
    size_bytes: u64,
    moov_before_mdat: bool,
) -> Result<MovieInfo> {
    let (major_brand, minor_version, compatible_brands) = match ftyp_payload {
        Some(payload) => {
            let (major, minor, brands) = parse_ftyp_payload(payload)?;
            (Some(major), minor, brands)
        }
        None => (None, 0, Vec::new()),
    };
    let top_level = parse_boxes(moov, 0..moov.len())?;
    let moov_header = top_level
        .first()
        .filter(|header| top_level.len() == 1 && header.kind.as_bytes() == b"moov")
        .ok_or_else(|| FormatError::invalid("moov", "buffer does not hold one moov box"))?;
    let moov_children = parse_boxes(moov, moov_header.payload_range())?;
    if find(&moov_children, b"mvex").is_some() {
        return Err(fragmented(b"mvex"));
    }
    let (movie_timescale, movie_duration) = match find(&moov_children, b"mvhd") {
        Some(mvhd) => {
            let (timescale, duration) = parse_mvhd(moov, mvhd)?;
            (Some(timescale), Some(duration))
        }
        None => (None, None),
    };
    let mut tracks = Vec::new();
    for header in &moov_children {
        if header.kind.as_bytes() != b"trak" {
            continue;
        }
        if tracks.len() >= MAX_TRACKS {
            return Err(FormatError::invalid(
                "movie",
                format!("track count exceeds {}", MAX_TRACKS),
            ));
        }
        tracks.push(parse_track(moov, header, movie_timescale)?);
    }
    Ok(MovieInfo {
        size_bytes,
        major_brand,
        minor_version,
        compatible_brands,
        moov_before_mdat,
        movie_timescale,
        movie_duration,
        tracks,
    })
}

fn read_exact_at<R: Read + Seek>(
    reader: &mut R,
    position: u64,
    buffer: &mut [u8],
    input_end: u64,
) -> Result<()> {
    reader
        .seek(SeekFrom::Start(position))
        .map_err(|error| reader_io_error("movie reader seek", error, position, 0, input_end))?;
    reader
        .read_exact(buffer)
        .map_err(|error| reader_io_error("movie reader", error, position, buffer.len(), input_end))
}

fn reader_io_error(
    context: &'static str,
    error: std::io::Error,
    offset: u64,
    needed: usize,
    end: u64,
) -> FormatError {
    if error.kind() == std::io::ErrorKind::UnexpectedEof {
        FormatError::UnexpectedEof {
            context,
            offset: usize::try_from(offset).unwrap_or(usize::MAX),
            needed,
            end: usize::try_from(end).unwrap_or(usize::MAX),
        }
    } else {
        FormatError::invalid(context, format!("I/O error: {error}"))
    }
}

/// Map a tkhd matrix to the clockwise display rotation it declares.
///
/// The ISO BMFF matrix is stored in a, b, u, c, d, v, x, y, w order, where the
/// 2x2 linear part [a b; c d] is 16.16 fixed point. The convention used here is
/// the clockwise rotation applied when displaying the coded frame:
/// (1,0,0,1) -> 0, (0,1,-1,0) -> 90, (-1,0,0,-1) -> 180, (0,-1,1,0) -> 270.
/// Translation (x, y) and the 2.30 u, v, w words do not affect the rotation.
/// Any other linear part, including scaling or mirroring, returns None rather
/// than inventing an angle.
pub fn rotation_degrees(matrix: [i32; 9]) -> Option<u16> {
    let [a, b, _u, c, d, _v, _x, _y, _w] = matrix;
    if a == MATRIX_UNITY && b == 0 && c == 0 && d == MATRIX_UNITY {
        Some(0)
    } else if a == 0 && b == MATRIX_UNITY && c == -MATRIX_UNITY && d == 0 {
        Some(90)
    } else if a == -MATRIX_UNITY && b == 0 && c == 0 && d == -MATRIX_UNITY {
        Some(180)
    } else if a == 0 && b == -MATRIX_UNITY && c == MATRIX_UNITY && d == 0 {
        Some(270)
    } else {
        None
    }
}

/// Swap coded dimensions for quarter-turn display rotations (90/270 degrees).
pub fn rotated_dimensions(width: u16, height: u16, rotation_deg: u16) -> (u16, u16) {
    match rotation_deg {
        90 | 270 => (height, width),
        _ => (width, height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = u32::try_from(payload.len() + 8).expect("synthetic box fits u32");
        let mut output = size.to_be_bytes().to_vec();
        output.extend_from_slice(kind);
        output.extend_from_slice(payload);
        output
    }

    fn full(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
        let mut body = vec![version];
        body.extend_from_slice(&flags.to_be_bytes()[1..]);
        body.extend_from_slice(payload);
        boxed(kind, &body)
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect()
    }

    fn longs(values: &[u64]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect()
    }

    fn identity_matrix() -> [i32; 9] {
        [MATRIX_UNITY, 0, 0, 0, MATRIX_UNITY, 0, 0, 0, 1_073_741_824]
    }

    fn ftyp() -> Vec<u8> {
        let mut payload = b"isom".to_vec();
        payload.extend_from_slice(&[0, 0, 0, 0]);
        payload.extend_from_slice(b"isomiso2");
        boxed(b"ftyp", &payload)
    }

    fn mdat() -> Vec<u8> {
        boxed(b"mdat", &[0u8; 8])
    }

    fn moov(children: &[Vec<u8>]) -> Vec<u8> {
        boxed(b"moov", &children.concat())
    }

    fn mvhd(version: u8, timescale: u32, duration: u64) -> Vec<u8> {
        let mut payload = Vec::new();
        if version == 0 {
            payload.extend_from_slice(&words(&[
                0,
                0,
                timescale,
                u32::try_from(duration).expect("v0 duration"),
            ]));
        } else {
            payload.extend_from_slice(&longs(&[0, 0]));
            payload.extend_from_slice(&words(&[timescale]));
            payload.extend_from_slice(&longs(&[duration]));
        }
        payload.extend_from_slice(&[0; 80]);
        full(b"mvhd", version, 0, &payload)
    }

    fn mdhd(version: u8, timescale: u32, duration: u64) -> Vec<u8> {
        let mut payload = Vec::new();
        if version == 0 {
            payload.extend_from_slice(&words(&[
                0,
                0,
                timescale,
                u32::try_from(duration).expect("v0 duration"),
            ]));
        } else {
            payload.extend_from_slice(&longs(&[0, 0]));
            payload.extend_from_slice(&words(&[timescale]));
            payload.extend_from_slice(&longs(&[duration]));
        }
        payload.extend_from_slice(&[0; 4]);
        full(b"mdhd", version, 0, &payload)
    }

    fn hdlr(handler: &[u8; 4]) -> Vec<u8> {
        let mut payload = words(&[0]);
        payload.extend_from_slice(handler);
        payload.extend_from_slice(&[0; 12]);
        payload.extend_from_slice(b"Handler");
        payload.push(0);
        full(b"hdlr", 0, 0, &payload)
    }

    fn tkhd(
        version: u8,
        track_id: u32,
        duration: u64,
        matrix: [i32; 9],
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        let mut payload = Vec::new();
        if version == 0 {
            payload.extend_from_slice(&words(&[
                0,
                0,
                track_id,
                0,
                u32::try_from(duration).expect("v0 duration"),
            ]));
        } else {
            payload.extend_from_slice(&longs(&[0, 0]));
            payload.extend_from_slice(&words(&[track_id, 0]));
            payload.extend_from_slice(&longs(&[duration]));
        }
        payload.extend_from_slice(&[0; 16]);
        for value in matrix {
            payload.extend_from_slice(&value.to_be_bytes());
        }
        payload.extend_from_slice(&width.to_be_bytes());
        payload.extend_from_slice(&height.to_be_bytes());
        full(b"tkhd", version, 3, &payload)
    }

    fn elst(version: u8, edits: &[(u64, i64, i16, i16)]) -> Vec<u8> {
        let mut payload = words(&[u32::try_from(edits.len()).expect("edit count")]);
        for (duration, media_time, rate_integer, rate_fraction) in edits {
            if version == 0 {
                payload.extend_from_slice(
                    &u32::try_from(*duration)
                        .expect("v0 edit duration")
                        .to_be_bytes(),
                );
                payload.extend_from_slice(
                    &i32::try_from(*media_time)
                        .expect("v0 media time")
                        .to_be_bytes(),
                );
            } else {
                payload.extend_from_slice(&duration.to_be_bytes());
                payload.extend_from_slice(&media_time.to_be_bytes());
            }
            payload.extend_from_slice(&rate_integer.to_be_bytes());
            payload.extend_from_slice(&rate_fraction.to_be_bytes());
        }
        full(b"elst", version, 0, &payload)
    }

    fn stsd(entries: &[Vec<u8>]) -> Vec<u8> {
        let mut payload = words(&[u32::try_from(entries.len()).expect("entry count")]);
        for entry in entries {
            payload.extend_from_slice(entry);
        }
        full(b"stsd", 0, 0, &payload)
    }

    fn video_entry(kind: &[u8; 4], width: u16, height: u16) -> Vec<u8> {
        let mut payload = vec![0u8; 78];
        payload[24..26].copy_from_slice(&width.to_be_bytes());
        payload[26..28].copy_from_slice(&height.to_be_bytes());
        boxed(kind, &payload)
    }

    fn audio_entry(kind: &[u8; 4]) -> Vec<u8> {
        boxed(kind, &[0u8; 28])
    }

    struct TrackFixture {
        tkhd: Vec<u8>,
        mdhd: Vec<u8>,
        hdlr: Vec<u8>,
        stsd: Option<Vec<u8>>,
        elst: Option<Vec<u8>>,
    }

    fn trak(fixture: TrackFixture) -> Vec<u8> {
        let mut mdia = vec![fixture.mdhd, fixture.hdlr];
        if let Some(stsd) = fixture.stsd {
            mdia.push(boxed(b"minf", &boxed(b"stbl", &stsd)));
        }
        let mut children = vec![fixture.tkhd];
        if let Some(elst) = fixture.elst {
            children.push(boxed(b"edts", &elst));
        }
        children.push(boxed(b"mdia", &mdia.concat()));
        boxed(b"trak", &children.concat())
    }

    fn video_track(
        id: u32,
        matrix: [i32; 9],
        tkhd_width: u32,
        tkhd_height: u32,
        entry_width: u16,
        entry_height: u16,
        elst: Option<Vec<u8>>,
    ) -> Vec<u8> {
        trak(TrackFixture {
            tkhd: tkhd(0, id, 3000, matrix, tkhd_width, tkhd_height),
            mdhd: mdhd(0, 16384, 49152),
            hdlr: hdlr(b"vide"),
            stsd: Some(stsd(&[video_entry(b"avc1", entry_width, entry_height)])),
            elst,
        })
    }

    fn audio_track(id: u32) -> Vec<u8> {
        trak(TrackFixture {
            tkhd: tkhd(0, id, 3000, identity_matrix(), 0, 0),
            mdhd: mdhd(0, 44100, 132300),
            hdlr: hdlr(b"soun"),
            stsd: Some(stsd(&[audio_entry(b"mp4a")])),
            elst: None,
        })
    }

    #[test]
    fn reports_brands_and_moov_position() {
        let movie_before = [
            ftyp(),
            moov(&[
                mvhd(0, 1000, 3000),
                video_track(1, identity_matrix(), 720 << 16, 480 << 16, 720, 480, None),
            ]),
            mdat(),
        ]
        .concat();
        let info = parse_movie_info(&movie_before).unwrap();
        assert_eq!(info.size_bytes, movie_before.len() as u64);
        assert_eq!(info.major_brand.as_deref(), Some("isom"));
        assert_eq!(info.minor_version, 0);
        assert_eq!(info.compatible_brands, ["isom", "iso2"]);
        assert!(info.moov_before_mdat);
        assert_eq!(info.movie_timescale, Some(1000));
        assert_eq!(
            info.movie_duration,
            Some(MovieDuration {
                value: 3000,
                timescale: 1000
            })
        );

        let movie_after = [
            ftyp(),
            mdat(),
            moov(&[
                mvhd(0, 1000, 3000),
                video_track(1, identity_matrix(), 720 << 16, 480 << 16, 720, 480, None),
            ]),
        ]
        .concat();
        assert!(!parse_movie_info(&movie_after).unwrap().moov_before_mdat);

        let without_mdat = [
            ftyp(),
            moov(&[
                mvhd(0, 1000, 3000),
                video_track(1, identity_matrix(), 720 << 16, 480 << 16, 720, 480, None),
            ]),
        ]
        .concat();
        assert!(!parse_movie_info(&without_mdat).unwrap().moov_before_mdat);
    }

    #[test]
    fn parses_video_and_audio_tracks() {
        let movie = [
            ftyp(),
            moov(&[
                mvhd(0, 1000, 3000),
                video_track(1, identity_matrix(), 720 << 16, 480 << 16, 1920, 1080, None),
                audio_track(2),
            ]),
            mdat(),
        ]
        .concat();
        let info = parse_movie_info(&movie).unwrap();
        assert_eq!(info.tracks.len(), 2);

        let video = &info.tracks[0];
        assert_eq!(video.track_id, 1);
        assert_eq!(video.kind, MovieTrackKind::Video);
        assert_eq!(video.timescale, 16384);
        assert_eq!(video.duration, 49152);
        assert_eq!(
            (video.coded_width, video.coded_height),
            (Some(1920), Some(1080))
        );
        assert_eq!(video.sample_entries, ["avc1"]);
        assert_eq!(video.matrix, identity_matrix());
        assert!(video.edits.is_empty());
        assert_eq!(video.presentation_duration, None);

        let audio = &info.tracks[1];
        assert_eq!(audio.track_id, 2);
        assert_eq!(audio.kind, MovieTrackKind::Audio);
        assert_eq!(audio.timescale, 44100);
        assert_eq!(audio.duration, 132300);
        assert_eq!(audio.sample_entries, ["mp4a"]);
        assert_eq!((audio.coded_width, audio.coded_height), (None, None));
    }

    #[test]
    fn maps_orthogonal_matrices_to_clockwise_display_rotation() {
        assert_eq!(rotation_degrees(identity_matrix()), Some(0));
        assert_eq!(
            rotation_degrees([0, MATRIX_UNITY, 0, -MATRIX_UNITY, 0, 0, 0, 0, 1_073_741_824]),
            Some(90)
        );
        assert_eq!(
            rotation_degrees([
                -MATRIX_UNITY,
                0,
                0,
                0,
                -MATRIX_UNITY,
                0,
                0,
                0,
                1_073_741_824
            ]),
            Some(180)
        );
        assert_eq!(
            rotation_degrees([0, -MATRIX_UNITY, 0, MATRIX_UNITY, 0, 0, 0, 0, 1_073_741_824]),
            Some(270)
        );
        // Scaling, mirroring and shears are not display rotations.
        assert_eq!(
            rotation_degrees([131_072, 0, 0, 0, 131_072, 0, 0, 0, 1_073_741_824]),
            None
        );
        assert_eq!(
            rotation_degrees([-MATRIX_UNITY, 0, 0, 0, MATRIX_UNITY, 0, 0, 0, 1_073_741_824]),
            None
        );
        assert_eq!(
            rotation_degrees([
                MATRIX_UNITY,
                MATRIX_UNITY,
                0,
                0,
                MATRIX_UNITY,
                0,
                0,
                0,
                1_073_741_824
            ]),
            None
        );
        assert_eq!(rotated_dimensions(1920, 1080, 0), (1920, 1080));
        assert_eq!(rotated_dimensions(1920, 1080, 90), (1080, 1920));
        assert_eq!(rotated_dimensions(1920, 1080, 180), (1920, 1080));
        assert_eq!(rotated_dimensions(1920, 1080, 270), (1080, 1920));
    }

    #[test]
    fn elst_edits_define_presentation_duration() {
        let movie = [
            ftyp(),
            moov(&[
                mvhd(0, 1000, 3000),
                video_track(
                    1,
                    identity_matrix(),
                    720 << 16,
                    480 << 16,
                    720,
                    480,
                    Some(elst(0, &[(3000, 2048, 1, 0)])),
                ),
            ]),
            mdat(),
        ]
        .concat();
        let info = parse_movie_info(&movie).unwrap();
        let video = &info.tracks[0];
        assert_eq!(
            video.edits,
            [MovieEdit {
                movie_duration: 3000,
                media_time: 2048,
                rate_integer: 1,
                rate_fraction: 0,
            }]
        );
        assert_eq!(
            video.presentation_duration,
            Some(MovieDuration {
                value: 3000,
                timescale: 1000
            })
        );

        let movie_v1 = [
            ftyp(),
            moov(&[
                mvhd(1, 600, 1800),
                video_track(
                    1,
                    identity_matrix(),
                    720 << 16,
                    480 << 16,
                    720,
                    480,
                    Some(elst(1, &[(1200, 0, 1, 0), (600, -1, 1, 0)])),
                ),
            ]),
            mdat(),
        ]
        .concat();
        let info = parse_movie_info(&movie_v1).unwrap();
        assert_eq!(info.tracks[0].edits.len(), 2);
        assert_eq!(info.tracks[0].edits[1].media_time, -1);
        assert_eq!(
            info.tracks[0].presentation_duration,
            Some(MovieDuration {
                value: 1800,
                timescale: 600
            })
        );
    }

    #[test]
    fn version_one_headers_use_wide_fields() {
        let track = trak(TrackFixture {
            tkhd: tkhd(
                1,
                7,
                12_000_000_000,
                identity_matrix(),
                720 << 16,
                480 << 16,
            ),
            mdhd: mdhd(1, 16384, 49_152_000_000),
            hdlr: hdlr(b"vide"),
            stsd: Some(stsd(&[video_entry(b"avc1", 720, 480)])),
            elst: None,
        });
        let movie = [
            ftyp(),
            moov(&[mvhd(1, 90_000, 12_000_000_000), track]),
            mdat(),
        ]
        .concat();
        let info = parse_movie_info(&movie).unwrap();
        assert_eq!(info.movie_timescale, Some(90_000));
        assert_eq!(
            info.movie_duration,
            Some(MovieDuration {
                value: 12_000_000_000,
                timescale: 90_000
            })
        );
        assert_eq!(info.tracks[0].track_id, 7);
        assert_eq!(info.tracks[0].timescale, 16384);
        assert_eq!(info.tracks[0].duration, 49_152_000_000);
    }

    #[test]
    fn zero_timescales_do_not_divide_or_hide_rotation() {
        let track = trak(TrackFixture {
            tkhd: tkhd(
                0,
                1,
                0,
                [0, MATRIX_UNITY, 0, -MATRIX_UNITY, 0, 0, 0, 0, 1_073_741_824],
                720 << 16,
                480 << 16,
            ),
            mdhd: mdhd(0, 0, 0),
            hdlr: hdlr(b"vide"),
            stsd: Some(stsd(&[video_entry(b"avc1", 720, 480)])),
            elst: Some(elst(0, &[(0, -1, 1, 0)])),
        });
        let movie = [ftyp(), moov(&[mvhd(0, 0, 0), track]), mdat()].concat();
        let info = parse_movie_info(&movie).unwrap();
        assert_eq!(info.movie_timescale, Some(0));
        assert_eq!(
            info.movie_duration,
            Some(MovieDuration {
                value: 0,
                timescale: 0
            })
        );
        assert_eq!(info.tracks[0].timescale, 0);
        assert_eq!(info.tracks[0].presentation_duration, None);
        assert_eq!(rotation_degrees(info.tracks[0].matrix), Some(90));
    }

    #[test]
    fn missing_mvhd_leaves_movie_duration_unknown() {
        let movie = [
            ftyp(),
            moov(&[video_track(
                1,
                identity_matrix(),
                720 << 16,
                480 << 16,
                720,
                480,
                Some(elst(0, &[(3000, 0, 1, 0)])),
            )]),
            mdat(),
        ]
        .concat();
        let info = parse_movie_info(&movie).unwrap();
        assert_eq!(info.movie_timescale, None);
        assert_eq!(info.movie_duration, None);
        assert_eq!(info.tracks[0].presentation_duration, None);
    }

    #[test]
    fn coded_dimensions_prefer_the_sample_entry_and_fall_back_to_tkhd() {
        let entry_wins = [
            ftyp(),
            moov(&[
                mvhd(0, 1000, 3000),
                video_track(1, identity_matrix(), 720 << 16, 480 << 16, 1920, 1080, None),
            ]),
            mdat(),
        ]
        .concat();
        let info = parse_movie_info(&entry_wins).unwrap();
        assert_eq!(
            (info.tracks[0].coded_width, info.tracks[0].coded_height),
            (Some(1920), Some(1080))
        );

        let fallback = [
            ftyp(),
            moov(&[
                mvhd(0, 1000, 3000),
                video_track(1, identity_matrix(), 720 << 16, 480 << 16, 0, 0, None),
            ]),
            mdat(),
        ]
        .concat();
        let info = parse_movie_info(&fallback).unwrap();
        assert_eq!(
            (info.tracks[0].coded_width, info.tracks[0].coded_height),
            (Some(720), Some(480))
        );
    }

    #[test]
    fn non_printable_sample_entry_fourcc_is_escaped() {
        let entry = video_entry(&[0xa9, b'T', b'O', b'O'], 720, 480);
        let track = trak(TrackFixture {
            tkhd: tkhd(0, 1, 3000, identity_matrix(), 720 << 16, 480 << 16),
            mdhd: mdhd(0, 16384, 49152),
            hdlr: hdlr(b"vide"),
            stsd: Some(stsd(&[entry])),
            elst: None,
        });
        let movie = [ftyp(), moov(&[mvhd(0, 1000, 3000), track]), mdat()].concat();
        let info = parse_movie_info(&movie).unwrap();
        assert_eq!(info.tracks[0].sample_entries, ["\\xa9TOO"]);
    }

    #[test]
    fn truncated_or_overrun_boxes_are_rejected() {
        let movie = [ftyp(), moov(&[mvhd(0, 1000, 3000)]), mdat()].concat();
        assert!(parse_movie_info(&[]).is_err());
        assert!(parse_movie_info(&movie[..10]).is_err());
        assert!(parse_movie_info(&movie[..movie.len() - 1]).is_err());

        // A box size smaller than its own header.
        let mut short_header = movie.clone();
        short_header[..4].copy_from_slice(&4u32.to_be_bytes());
        assert!(parse_movie_info(&short_header).is_err());

        // A box that ends past the bounded input.
        let mut overrun = movie.clone();
        overrun[..4].copy_from_slice(&(movie.len() as u32 + 8).to_be_bytes());
        assert!(parse_movie_info(&overrun).is_err());

        // A zero largesize is invalid even when enough bytes exist.
        let mut zero_largesize = Vec::new();
        zero_largesize.extend_from_slice(&1u32.to_be_bytes());
        zero_largesize.extend_from_slice(b"ftyp");
        zero_largesize.extend_from_slice(&0u64.to_be_bytes());
        zero_largesize.extend_from_slice(&[0u8; 8]);
        assert!(parse_movie_info(&zero_largesize).is_err());

        // moov is required for movie metadata.
        let without_moov = [ftyp(), mdat()].concat();
        assert!(parse_movie_info(&without_moov).is_err());
    }

    #[test]
    fn fragmented_movies_are_unsupported() {
        let moof_movie = [
            ftyp(),
            moov(&[mvhd(0, 1000, 0)]),
            boxed(b"moof", b"fragment"),
        ]
        .concat();
        assert!(matches!(
            parse_movie_info(&moof_movie),
            Err(FormatError::Unsupported { .. })
        ));

        let mvex_movie = [
            ftyp(),
            moov(&[mvhd(0, 1000, 0), boxed(b"mvex", b"data")]),
            mdat(),
        ]
        .concat();
        assert!(matches!(
            parse_movie_info(&mvex_movie),
            Err(FormatError::Unsupported { .. })
        ));
    }

    #[test]
    fn track_and_edit_counts_are_bounded() {
        let mut children = vec![mvhd(0, 1000, 0)];
        for id in 1..=257u32 {
            children.push(audio_track(id));
        }
        let too_many_tracks = [ftyp(), moov(&children), mdat()].concat();
        assert!(parse_movie_info(&too_many_tracks).is_err());

        let edits = vec![(1u64, 0i64, 1i16, 0i16); MAX_EDITS + 1];
        let too_many_edits = [
            ftyp(),
            moov(&[
                mvhd(0, 1000, 0),
                video_track(
                    1,
                    identity_matrix(),
                    720 << 16,
                    480 << 16,
                    720,
                    480,
                    Some(elst(1, &edits)),
                ),
            ]),
            mdat(),
        ]
        .concat();
        assert!(parse_movie_info(&too_many_edits).is_err());
    }

    struct CountingReader<R> {
        inner: R,
        bytes_read: u64,
    }

    impl<R: Read> Read for CountingReader<R> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let read = self.inner.read(buffer)?;
            self.bytes_read += read as u64;
            Ok(read)
        }
    }

    impl<R: Seek> Seek for CountingReader<R> {
        fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(position)
        }
    }

    fn streamed_info(data: &[u8]) -> (MovieInfo, u64) {
        let mut reader = CountingReader {
            inner: std::io::Cursor::new(data),
            bytes_read: 0,
        };
        let info =
            parse_movie_info_reader(&mut reader, 64 * 1024 * 1024).expect("reader movie parses");
        (info, reader.bytes_read)
    }

    fn basic_movie() -> Vec<u8> {
        [
            ftyp(),
            moov(&[
                mvhd(0, 1000, 3000),
                video_track(1, identity_matrix(), 720 << 16, 480 << 16, 1920, 1080, None),
            ]),
        ]
        .concat()
    }

    #[test]
    fn reader_version_matches_the_memory_version() {
        let ftyp_box = ftyp();
        let moov_box = moov(&[
            mvhd(0, 1000, 3000),
            video_track(1, identity_matrix(), 720 << 16, 480 << 16, 1920, 1080, None),
        ]);
        let movie = [ftyp_box.clone(), moov_box.clone(), mdat()].concat();
        let memory = parse_movie_info(&movie).unwrap();
        let (streamed, bytes_read) = streamed_info(&movie);
        assert_eq!(streamed, memory);
        assert_eq!(streamed.size_bytes, movie.len() as u64);
        // ftyp and moov are read in full; the moov header is scanned once and
        // then read again as part of the complete box, and mdat contributes
        // only its 8-byte header.
        assert_eq!(
            bytes_read,
            (ftyp_box.len() + moov_box.len() + 16) as u64,
            "only ftyp, moov and box headers may be read: ftyp {} moov {} movie {}",
            ftyp_box.len(),
            moov_box.len(),
            movie.len()
        );

        // moov after mdat: the reader sees the same order.
        let after = [ftyp(), mdat(), moov(&[mvhd(0, 1000, 3000)])].concat();
        let (streamed, _) = streamed_info(&after);
        assert_eq!(streamed, parse_movie_info(&after).unwrap());
        assert!(!streamed.moov_before_mdat);
    }

    #[test]
    fn reader_version_skips_large_mdat_payloads_and_honors_the_start_position() {
        let movie = [basic_movie(), boxed(b"mdat", &vec![0x5a; 4 * 1024 * 1024])].concat();
        let (streamed, bytes_read) = streamed_info(&movie);
        assert_eq!(streamed, parse_movie_info(&movie).unwrap());
        assert!(
            bytes_read < 64 * 1024,
            "reader must not read the {}-byte input payload",
            movie.len()
        );

        // A reader positioned at the movie start reports movie-relative sizes.
        let movie = basic_movie();
        let memory = parse_movie_info(&movie).unwrap();
        let mut prefixed = vec![0xa5u8; 13];
        prefixed.extend_from_slice(&movie);
        let mut cursor = std::io::Cursor::new(prefixed);
        cursor.seek(SeekFrom::Start(13)).unwrap();
        let streamed = parse_movie_info_reader(&mut cursor, 64 * 1024 * 1024).unwrap();
        assert_eq!(streamed, memory);
    }

    #[test]
    fn reader_version_handles_a_zero_sized_last_box() {
        let mut size_zero_moov = moov(&[mvhd(0, 1000, 3000)]);
        size_zero_moov[..4].copy_from_slice(&0u32.to_be_bytes());
        let movie = [ftyp(), size_zero_moov].concat();
        let (streamed, _) = streamed_info(&movie);
        assert_eq!(streamed, parse_movie_info(&movie).unwrap());
        assert_eq!(streamed.size_bytes, movie.len() as u64);
    }

    #[test]
    fn reader_version_rejects_malformed_movies() {
        let movie = [ftyp(), moov(&[mvhd(0, 1000, 3000)]), mdat()].concat();
        for cut in [0usize, 4, 10, movie.len() - 1] {
            assert!(
                parse_movie_info_reader(&mut std::io::Cursor::new(&movie[..cut]), 1 << 20).is_err(),
                "cut {cut}"
            );
        }
        let without_moov = [ftyp(), mdat()].concat();
        assert!(
            parse_movie_info_reader(&mut std::io::Cursor::new(&without_moov), 1 << 20).is_err()
        );

        let mut short_box = movie.clone();
        short_box[..4].copy_from_slice(&4u32.to_be_bytes());
        assert!(parse_movie_info_reader(&mut std::io::Cursor::new(&short_box), 1 << 20).is_err());

        let mut overrun = movie.clone();
        overrun[..4].copy_from_slice(&(movie.len() as u32 + 8).to_be_bytes());
        assert!(parse_movie_info_reader(&mut std::io::Cursor::new(&overrun), 1 << 20).is_err());

        let mut zero_largesize = Vec::new();
        zero_largesize.extend_from_slice(&1u32.to_be_bytes());
        zero_largesize.extend_from_slice(b"ftyp");
        zero_largesize.extend_from_slice(&0u64.to_be_bytes());
        zero_largesize.extend_from_slice(&[0u8; 8]);
        assert!(
            parse_movie_info_reader(&mut std::io::Cursor::new(&zero_largesize), 1 << 20).is_err()
        );

        let duplicate = [ftyp(), moov(&[mvhd(0, 1000, 0)]), moov(&[mvhd(0, 1000, 0)])].concat();
        assert!(parse_movie_info_reader(&mut std::io::Cursor::new(&duplicate), 1 << 20).is_err());

        let moof_movie = [
            ftyp(),
            moov(&[mvhd(0, 1000, 0)]),
            boxed(b"moof", b"fragment"),
        ]
        .concat();
        assert!(matches!(
            parse_movie_info_reader(&mut std::io::Cursor::new(&moof_movie), 1 << 20),
            Err(FormatError::Unsupported { .. })
        ));

        let mvex_movie = [
            ftyp(),
            moov(&[mvhd(0, 1000, 0), boxed(b"mvex", b"data")]),
            mdat(),
        ]
        .concat();
        assert!(matches!(
            parse_movie_info_reader(&mut std::io::Cursor::new(&mvex_movie), 1 << 20),
            Err(FormatError::Unsupported { .. })
        ));

        // One more top-level box than the deterministic box-count bound.
        let mut many_boxes = ftyp();
        for _ in 0..MAX_TOP_LEVEL_BOXES {
            many_boxes.extend_from_slice(&8u32.to_be_bytes());
            many_boxes.extend_from_slice(b"free");
        }
        assert!(parse_movie_info_reader(&mut std::io::Cursor::new(&many_boxes), 1 << 20).is_err());
    }

    #[test]
    fn reader_version_bounds_ftyp_and_moov_buffers() {
        let big_ftyp = boxed(b"ftyp", &vec![0u8; MAX_FTYP_BYTES + 1]);
        let movie = [big_ftyp, moov(&[mvhd(0, 1000, 0)]), mdat()].concat();
        assert!(matches!(
            parse_movie_info_reader(&mut std::io::Cursor::new(&movie), 1 << 20),
            Err(FormatError::Unsupported { .. })
        ));

        let movie = [ftyp(), moov(&[mvhd(0, 1000, 3000)]), mdat()].concat();
        assert!(matches!(
            parse_movie_info_reader(&mut std::io::Cursor::new(&movie), 16),
            Err(FormatError::Unsupported { .. })
        ));
    }
}
