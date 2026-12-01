//! Host-facing embedded-video summary derived from declared container facts.
//!
//! The summary reports only values declared by the still and movie containers.
//! It never decodes frames, rewrites bytes or applies host thresholds; callers
//! decide which values are acceptable. Malformed still metadata degrades to
//! unknown display dimensions and never hides a valid video summary.

use liblivephoto_format::isobmff::{
    parse_boxes, parse_irot_quarter_turns, parse_ispe_dimensions, parse_meta_box, parse_movie_info,
    rotated_dimensions, rotation_degrees, MovieInfo, MovieTrackInfo, MovieTrackKind,
};
use liblivephoto_format::{jpeg_exif_tiff, FourCC};
use serde_json::{json, Value};

use crate::facade::{MotionPhoto, MotionPhotoReadError};
use crate::MediaTime;

/// Declared facts about the motion video embedded in a parsed asset.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddedVideoSummary {
    /// Display duration in whole milliseconds. Unknown or non-representable
    /// values stay None.
    pub duration_ms: Option<i64>,
    /// Video-track presentation duration: the elst sum divided by the movie
    /// timescale when an edit list exists, otherwise mdhd duration over its
    /// media timescale.
    pub duration: Option<MediaTime>,
    /// Coded sample-entry width, before the tkhd matrix is applied.
    pub width: u16,
    pub height: u16,
    /// Clockwise display rotation declared by the tkhd matrix; 0 when the
    /// matrix is not one of the four orthogonal rotations.
    pub rotation_deg: u16,
    /// Width and height after applying rotation_deg.
    pub display_width: u16,
    pub display_height: u16,
    /// First video sample entry fourcc, when a video track exists.
    pub video_codec: Option<String>,
    /// First sample entry fourcc of the first audio track, when one exists.
    pub audio_codec: Option<String>,
    pub major_brand: Option<String>,
    pub compatible_brands: Vec<String>,
    /// True only when the movie places moov before mdat.
    pub moov_before_mdat: bool,
    /// Complete embedded movie payload length in bytes.
    pub size_bytes: u64,
    /// Still display dimensions after EXIF orientation (JPEG) or ispe plus
    /// irot (HEIF/AVIF). None when the still container cannot be read.
    pub still_display_dimensions: Option<(u32, u32)>,
    /// Absolute difference between still and video display aspect ratios.
    /// Diagnostic only; no threshold is applied. None when either side is
    /// unknown or zero.
    pub aspect_ratio_diff: Option<f64>,
}

impl MotionPhoto<'_> {
    /// Summarize the embedded motion video. Video extraction errors propagate;
    /// malformed still metadata only clears still_display_dimensions.
    pub fn embedded_video_summary(&self) -> Result<EmbeddedVideoSummary, MotionPhotoReadError> {
        let movie = self.motion_video_bytes()?;
        let still = self
            .still_bytes()
            .ok()
            .map(|bytes| (bytes, self.still().mime.as_str()));
        summarize_movie(movie, still)
    }
}

impl EmbeddedVideoSummary {
    /// JSON projection for hosts and diagnostics. Values are declared container
    /// facts, not acceptance decisions.
    pub fn json(&self) -> Value {
        json!({
            "schemaVersion": 1,
            "durationMs": self.duration_ms,
            "duration": self.duration.map(|duration| json!({
                "value": duration.value.to_string(),
                "timescale": duration.timescale,
            })),
            "width": self.width,
            "height": self.height,
            "rotationDegrees": self.rotation_deg,
            "displayWidth": self.display_width,
            "displayHeight": self.display_height,
            "videoCodec": self.video_codec.as_deref(),
            "audioCodec": self.audio_codec.as_deref(),
            "majorBrand": self.major_brand.as_deref(),
            "compatibleBrands": self.compatible_brands,
            "moovBeforeMdat": self.moov_before_mdat,
            "sizeBytes": self.size_bytes.to_string(),
            "stillDisplayDimensions": self.still_display_dimensions.map(|(width, height)| json!({
                "width": width,
                "height": height,
            })),
            "aspectRatioDiff": self.aspect_ratio_diff,
        })
    }
}

fn movie_read_error(error: liblivephoto_format::FormatError) -> MotionPhotoReadError {
    match error {
        liblivephoto_format::FormatError::Unsupported { .. } => {
            MotionPhotoReadError::UnsupportedLayout("embedded movie layout")
        }
        _ => MotionPhotoReadError::InvalidResource,
    }
}

fn track_duration(track: &MovieTrackInfo) -> Option<MediaTime> {
    match track.presentation_duration {
        Some(duration) => MediaTime::new(duration.value, duration.timescale),
        None => MediaTime::new(track.duration, track.timescale),
    }
}

fn duration_millis(duration: MediaTime) -> Option<i64> {
    if duration.value < 0 || duration.timescale == 0 {
        return None;
    }
    let scaled = i128::from(duration.value).checked_mul(1000)?;
    let scale = i128::from(duration.timescale);
    let rounded = scaled.checked_add(scale / 2)?.checked_div(scale)?;
    i64::try_from(rounded).ok()
}

fn summarize_movie(
    movie: &[u8],
    still: Option<(&[u8], &str)>,
) -> Result<EmbeddedVideoSummary, MotionPhotoReadError> {
    let info = parse_movie_info(movie).map_err(movie_read_error)?;
    Ok(summarize_movie_info(&info, still))
}

/// Summarize an already parsed [`MovieInfo`].
///
/// This is the shared core of the in-memory and streaming summaries, so both
/// report identical declared facts for the same movie bytes. `still` supplies
/// the still container bytes and MIME only for still display dimensions; a
/// missing or malformed still clears that field and never fails the summary.
pub(crate) fn summarize_movie_info(
    info: &MovieInfo,
    still: Option<(&[u8], &str)>,
) -> EmbeddedVideoSummary {
    let video = info
        .tracks
        .iter()
        .find(|track| track.kind == MovieTrackKind::Video);
    let audio = info
        .tracks
        .iter()
        .find(|track| track.kind == MovieTrackKind::Audio);

    let width = video.and_then(|track| track.coded_width).unwrap_or(0);
    let height = video.and_then(|track| track.coded_height).unwrap_or(0);
    let rotation_deg = video
        .and_then(|track| rotation_degrees(track.matrix))
        .unwrap_or(0);
    let (display_width, display_height) = rotated_dimensions(width, height, rotation_deg);
    let duration = video.and_then(track_duration);
    let duration_ms = duration.and_then(duration_millis);
    let video_codec = video
        .and_then(|track| track.sample_entries.first())
        .cloned();
    let audio_codec = audio
        .and_then(|track| track.sample_entries.first())
        .cloned();
    let still_display_dimensions =
        still.and_then(|(bytes, mime)| still_display_dimensions(bytes, mime));
    let aspect_ratio_diff = match (still_display_dimensions, display_width, display_height) {
        (Some((still_width, still_height)), display_width, display_height)
            if display_width != 0
                && display_height != 0
                && still_width != 0
                && still_height != 0 =>
        {
            let still_ratio = f64::from(still_width) / f64::from(still_height);
            let video_ratio = f64::from(display_width) / f64::from(display_height);
            Some((still_ratio - video_ratio).abs())
        }
        _ => None,
    };

    EmbeddedVideoSummary {
        duration_ms,
        duration,
        width,
        height,
        rotation_deg,
        display_width,
        display_height,
        video_codec,
        audio_codec,
        major_brand: info.major_brand.clone(),
        compatible_brands: info.compatible_brands.clone(),
        moov_before_mdat: info.moov_before_mdat,
        size_bytes: info.size_bytes,
        still_display_dimensions,
        aspect_ratio_diff,
    }
}

/// JPEG start-of-frame markers that carry frame dimensions. Markers 0xc4 (DHT),
/// 0xc8 (JPG) and 0xcc (DAC) are deliberately excluded.
const JPEG_SOF_MARKERS: [u8; 13] = [
    0xc0, 0xc1, 0xc2, 0xc3, 0xc5, 0xc6, 0xc7, 0xc9, 0xca, 0xcb, 0xcd, 0xce, 0xcf,
];

fn jpeg_sof_dimensions(jpeg: &[u8]) -> Option<(u16, u16)> {
    if jpeg.len() < 4 || jpeg[0] != 0xff || jpeg[1] != 0xd8 {
        return None;
    }
    let mut cursor = 2usize;
    while cursor < jpeg.len() {
        if jpeg.get(cursor) != Some(&0xff) {
            return None;
        }
        while jpeg.get(cursor) == Some(&0xff) {
            cursor = cursor.checked_add(1)?;
        }
        let marker = *jpeg.get(cursor)?;
        cursor = cursor.checked_add(1)?;
        if marker == 0xd8 || marker == 0xd9 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let length_bytes = jpeg.get(cursor..cursor.checked_add(2)?)?;
        let segment_length = usize::from(u16::from_be_bytes([length_bytes[0], length_bytes[1]]));
        if segment_length < 2 {
            return None;
        }
        let segment_end = cursor.checked_add(segment_length)?;
        if segment_end > jpeg.len() {
            return None;
        }
        if JPEG_SOF_MARKERS.contains(&marker) {
            let payload = jpeg.get(cursor.checked_add(2)?..segment_end)?;
            if payload.len() < 5 {
                return None;
            }
            let height = u16::from_be_bytes([payload[1], payload[2]]);
            let width = u16::from_be_bytes([payload[3], payload[4]]);
            if width == 0 || height == 0 {
                return None;
            }
            return Some((width, height));
        }
        cursor = segment_end;
    }
    None
}

fn jpeg_display_dimensions(jpeg: &[u8]) -> Option<(u32, u32)> {
    let (width, height) = jpeg_sof_dimensions(jpeg)?;
    let swap = jpeg_exif_tiff(jpeg)
        .ok()
        .flatten()
        .and_then(|tiff| {
            liblivephoto_format::exif::read_tiff_orientation_value(&tiff)
                .ok()
                .flatten()
        })
        .is_some_and(|orientation| (5..=8).contains(&orientation));
    if swap {
        Some((u32::from(height), u32::from(width)))
    } else {
        Some((u32::from(width), u32::from(height)))
    }
}

fn heif_display_dimensions(heif: &[u8]) -> Option<(u32, u32)> {
    let top_level = parse_boxes(heif, 0..heif.len()).ok()?;
    let meta = top_level
        .iter()
        .find(|header| header.kind.as_bytes() == b"meta")?;
    let parsed = parse_meta_box(heif, meta).ok()?;
    let mut dimensions: Option<(u32, u32)> = None;
    let mut quarter_turns = 0u8;
    for entry in parsed
        .ipma
        .entries
        .iter()
        .filter(|entry| entry.item_id == parsed.primary_item_id)
    {
        for association in &entry.associations {
            if association.property_index == 0 {
                continue;
            }
            let property = parsed
                .properties
                .iter()
                .find(|property| property.index == u32::from(association.property_index))?;
            if property.kind == FourCC::new(*b"ispe") {
                let header = parse_boxes(heif, property.box_range.clone())
                    .ok()?
                    .into_iter()
                    .next()?;
                dimensions = Some(parse_ispe_dimensions(heif, &header).ok()?);
            } else if property.kind == FourCC::new(*b"irot") {
                let header = parse_boxes(heif, property.box_range.clone())
                    .ok()?
                    .into_iter()
                    .next()?;
                quarter_turns = parse_irot_quarter_turns(heif, &header).ok()?;
            }
        }
    }
    let (width, height) = dimensions?;
    if width == 0 || height == 0 {
        return None;
    }
    if quarter_turns % 2 == 1 {
        Some((height, width))
    } else {
        Some((width, height))
    }
}

fn still_display_dimensions(still: &[u8], mime: &str) -> Option<(u32, u32)> {
    if mime == "image/jpeg" {
        jpeg_display_dimensions(still)
    } else if crate::heif::is_heif_mime(mime) {
        heif_display_dimensions(still)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facade::{Input, ParseOptions};
    use liblivephoto_format::isobmff::{make_box, make_full_box};

    fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        make_box(FourCC::new(*kind), payload).expect("synthetic box")
    }

    fn full(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
        make_full_box(FourCC::new(*kind), version, flags, payload).expect("synthetic full box")
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect()
    }

    fn identity_matrix() -> [i32; 9] {
        [65_536, 0, 0, 0, 65_536, 0, 0, 0, 1_073_741_824]
    }

    fn rotate_90_matrix() -> [i32; 9] {
        [0, 65_536, 0, -65_536, 0, 0, 0, 0, 1_073_741_824]
    }

    fn ftyp() -> Vec<u8> {
        let mut payload = b"isom".to_vec();
        payload.extend_from_slice(&[0, 0, 0, 0]);
        payload.extend_from_slice(b"isomiso2avc1mp41");
        boxed(b"ftyp", &payload)
    }

    fn mdat() -> Vec<u8> {
        boxed(b"mdat", &[0u8; 8])
    }

    fn moov(children: &[Vec<u8>]) -> Vec<u8> {
        boxed(b"moov", &children.concat())
    }

    fn mvhd(timescale: u32, duration: u32) -> Vec<u8> {
        let mut payload = words(&[0, 0, timescale, duration]);
        payload.extend_from_slice(&[0; 80]);
        full(b"mvhd", 0, 0, &payload)
    }

    fn mdhd(timescale: u32, duration: u32) -> Vec<u8> {
        let mut payload = words(&[0, 0, timescale, duration]);
        payload.extend_from_slice(&[0; 4]);
        full(b"mdhd", 0, 0, &payload)
    }

    fn hdlr(handler: &[u8; 4]) -> Vec<u8> {
        let mut payload = words(&[0]);
        payload.extend_from_slice(handler);
        payload.extend_from_slice(&[0; 12]);
        payload.extend_from_slice(b"Handler");
        payload.push(0);
        full(b"hdlr", 0, 0, &payload)
    }

    fn tkhd(track_id: u32, duration: u32, matrix: [i32; 9], width: u16, height: u16) -> Vec<u8> {
        let mut payload = words(&[0, 0, track_id, 0, duration]);
        payload.extend_from_slice(&[0; 16]);
        for value in matrix {
            payload.extend_from_slice(&value.to_be_bytes());
        }
        payload.extend_from_slice(&(u32::from(width) << 16).to_be_bytes());
        payload.extend_from_slice(&(u32::from(height) << 16).to_be_bytes());
        full(b"tkhd", 0, 3, &payload)
    }

    fn stsd(entries: &[Vec<u8>]) -> Vec<u8> {
        let mut payload = words(&[u32::try_from(entries.len()).expect("entry count")]);
        for entry in entries {
            payload.extend_from_slice(entry);
        }
        full(b"stsd", 0, 0, &payload)
    }

    fn video_entry(width: u16, height: u16) -> Vec<u8> {
        let mut payload = vec![0u8; 78];
        payload[24..26].copy_from_slice(&width.to_be_bytes());
        payload[26..28].copy_from_slice(&height.to_be_bytes());
        boxed(b"avc1", &payload)
    }

    fn audio_entry() -> Vec<u8> {
        boxed(b"mp4a", &[0u8; 28])
    }

    fn trak(tkhd: Vec<u8>, mdhd: Vec<u8>, hdlr: Vec<u8>, stsd: Vec<u8>) -> Vec<u8> {
        let mdia = [mdhd, hdlr, boxed(b"minf", &boxed(b"stbl", &stsd))].concat();
        boxed(b"trak", &[tkhd, boxed(b"mdia", &mdia)].concat())
    }

    fn video_track(
        id: u32,
        matrix: [i32; 9],
        width: u16,
        height: u16,
        timescale: u32,
        duration: u32,
    ) -> Vec<u8> {
        trak(
            tkhd(id, duration, matrix, width, height),
            mdhd(timescale, duration),
            hdlr(b"vide"),
            stsd(&[video_entry(width, height)]),
        )
    }

    fn audio_track(id: u32) -> Vec<u8> {
        trak(
            tkhd(id, 3000, identity_matrix(), 0, 0),
            mdhd(44_100, 132_300),
            hdlr(b"soun"),
            stsd(&[audio_entry()]),
        )
    }

    fn synthetic_movie(movie_timescale: u32, tracks: &[Vec<u8>]) -> Vec<u8> {
        let mut moov_children = vec![mvhd(movie_timescale, 3000)];
        moov_children.extend_from_slice(tracks);
        [ftyp(), moov(&moov_children), mdat()].concat()
    }

    fn jpeg_with_dimensions(width: u16, height: u16, orientation: Option<u16>) -> Vec<u8> {
        let mut jpeg = vec![0xff, 0xd8];
        if let Some(orientation) = orientation {
            let mut tiff = Vec::new();
            tiff.extend_from_slice(b"II");
            tiff.extend_from_slice(&42u16.to_le_bytes());
            tiff.extend_from_slice(&8u32.to_le_bytes());
            tiff.extend_from_slice(&1u16.to_le_bytes());
            tiff.extend_from_slice(&0x0112u16.to_le_bytes());
            tiff.extend_from_slice(&3u16.to_le_bytes());
            tiff.extend_from_slice(&1u32.to_le_bytes());
            tiff.extend_from_slice(&orientation.to_le_bytes());
            tiff.extend_from_slice(&[0, 0]);
            tiff.extend_from_slice(&0u32.to_le_bytes());
            let mut payload = b"Exif".to_vec();
            payload.extend_from_slice(&[0, 0]);
            payload.extend_from_slice(&tiff);
            jpeg.extend_from_slice(&[0xff, 0xe1]);
            jpeg.extend_from_slice(
                &u16::try_from(payload.len() + 2)
                    .expect("APP1 length")
                    .to_be_bytes(),
            );
            jpeg.extend_from_slice(&payload);
        }
        jpeg.extend_from_slice(&[0xff, 0xc0]);
        jpeg.extend_from_slice(&11u16.to_be_bytes());
        jpeg.push(8);
        jpeg.extend_from_slice(&height.to_be_bytes());
        jpeg.extend_from_slice(&width.to_be_bytes());
        jpeg.push(1);
        jpeg.extend_from_slice(&[1, 0x11, 0]);
        jpeg.extend_from_slice(&[0xff, 0xd9]);
        jpeg
    }

    #[test]
    fn real_demo_movie_and_jpeg_still_are_summarized() {
        let still: &[u8] = include_bytes!("../tests/data/web/public/demo/cover.jpg");
        let movie: &[u8] = include_bytes!("../tests/data/web/public/demo/motion.mp4");
        let photo = MotionPhoto::parse(
            Input::Parts {
                still,
                movie,
                presentation: None,
            },
            ParseOptions::compatible(),
        )
        .unwrap();
        let summary = photo.embedded_video_summary().unwrap();
        assert_eq!(
            summary.duration,
            Some(MediaTime {
                value: 3000,
                timescale: 1000
            })
        );
        assert_eq!(summary.duration_ms, Some(3000));
        assert_eq!((summary.width, summary.height), (720, 480));
        assert_eq!(summary.rotation_deg, 0);
        assert_eq!((summary.display_width, summary.display_height), (720, 480));
        assert_eq!(summary.video_codec.as_deref(), Some("avc1"));
        assert_eq!(summary.audio_codec, None);
        assert_eq!(summary.major_brand.as_deref(), Some("isom"));
        assert_eq!(summary.compatible_brands, ["isom", "iso2", "avc1", "mp41"]);
        assert!(summary.moov_before_mdat);
        assert_eq!(summary.size_bytes, movie.len() as u64);
        assert_eq!(summary.still_display_dimensions, Some((720, 480)));
        assert_eq!(summary.aspect_ratio_diff, Some(0.0));
    }

    #[test]
    fn real_heic_still_dimensions_come_from_ispe() {
        let still: &[u8] = include_bytes!("../tests/data/web/public/acceptance/still.heic");
        let movie: &[u8] = include_bytes!("../tests/data/web/public/demo/motion.mp4");
        let photo = MotionPhoto::parse(
            Input::Parts {
                still,
                movie,
                presentation: None,
            },
            ParseOptions::compatible(),
        )
        .unwrap();
        let summary = photo.embedded_video_summary().unwrap();
        assert_eq!(summary.still_display_dimensions, Some((720, 480)));
        assert_eq!(summary.duration_ms, Some(3000));
    }

    #[test]
    fn rotation_swaps_coded_and_display_dimensions() {
        let movie = synthetic_movie(
            1000,
            &[video_track(1, rotate_90_matrix(), 1920, 1080, 1000, 3000)],
        );
        let summary = summarize_movie(&movie, None).unwrap();
        assert_eq!(summary.rotation_deg, 90);
        assert_eq!((summary.width, summary.height), (1920, 1080));
        assert_eq!(
            (summary.display_width, summary.display_height),
            (1080, 1920)
        );
        assert_eq!(summary.duration_ms, Some(3000));
        assert_eq!(summary.aspect_ratio_diff, None);
    }

    #[test]
    fn audio_codec_comes_from_the_first_audio_track() {
        let with_audio = synthetic_movie(
            1000,
            &[
                video_track(1, identity_matrix(), 720, 480, 1000, 3000),
                audio_track(2),
            ],
        );
        let summary = summarize_movie(&with_audio, None).unwrap();
        assert_eq!(summary.video_codec.as_deref(), Some("avc1"));
        assert_eq!(summary.audio_codec.as_deref(), Some("mp4a"));

        let video_only = synthetic_movie(
            1000,
            &[video_track(1, identity_matrix(), 720, 480, 1000, 3000)],
        );
        assert_eq!(
            summarize_movie(&video_only, None).unwrap().audio_codec,
            None
        );
    }

    #[test]
    fn zero_timescale_leaves_durations_unknown() {
        let movie = synthetic_movie(0, &[video_track(1, identity_matrix(), 720, 480, 0, 0)]);
        let summary = summarize_movie(&movie, None).unwrap();
        assert_eq!(summary.duration, None);
        assert_eq!(summary.duration_ms, None);
        assert_eq!((summary.display_width, summary.display_height), (720, 480));
    }

    #[test]
    fn jpeg_sof_and_exif_orientation_decide_still_display_dimensions() {
        let movie = synthetic_movie(
            1000,
            &[video_track(1, identity_matrix(), 4000, 3000, 1000, 3000)],
        );
        let landscape = jpeg_with_dimensions(4000, 3000, None);
        let summary = summarize_movie(&movie, Some((&landscape, "image/jpeg"))).unwrap();
        assert_eq!(summary.still_display_dimensions, Some((4000, 3000)));

        let rotated = jpeg_with_dimensions(4000, 3000, Some(6));
        let summary = summarize_movie(&movie, Some((&rotated, "image/jpeg"))).unwrap();
        assert_eq!(summary.still_display_dimensions, Some((3000, 4000)));
        let expected = (0.75f64 - 4000.0 / 3000.0).abs();
        assert!((summary.aspect_ratio_diff.unwrap() - expected).abs() < 1e-12);
    }

    #[test]
    fn truncated_movie_returns_an_error_instead_of_panicking() {
        let movie = synthetic_movie(
            1000,
            &[video_track(1, identity_matrix(), 720, 480, 1000, 3000)],
        );
        for cut in [0usize, 4, 8, 12, movie.len() - 1] {
            assert!(summarize_movie(&movie[..cut], None).is_err(), "cut {cut}");
        }
        let mut overrun = movie.clone();
        overrun[..4].copy_from_slice(&(movie.len() as u32 + 4).to_be_bytes());
        assert!(summarize_movie(&overrun, None).is_err());
    }

    #[test]
    fn fragmented_movies_map_to_unsupported_layout_and_malformed_ones_to_invalid_resource() {
        let mut fragmented = synthetic_movie(
            1000,
            &[video_track(1, identity_matrix(), 720, 480, 1000, 3000)],
        );
        fragmented.extend_from_slice(&boxed(b"moof", b"fragment"));
        assert!(matches!(
            summarize_movie(&fragmented, None),
            Err(MotionPhotoReadError::UnsupportedLayout(_))
        ));

        let malformed = synthetic_movie(
            1000,
            &[video_track(1, identity_matrix(), 720, 480, 1000, 3000)],
        );
        assert!(matches!(
            summarize_movie(&malformed[..malformed.len() - 1], None),
            Err(MotionPhotoReadError::InvalidResource)
        ));
    }

    #[test]
    fn json_projection_exposes_declared_summary_fields() {
        let still: &[u8] = include_bytes!("../tests/data/web/public/demo/cover.jpg");
        let movie: &[u8] = include_bytes!("../tests/data/web/public/demo/motion.mp4");
        let photo = MotionPhoto::parse(
            Input::Parts {
                still,
                movie,
                presentation: None,
            },
            ParseOptions::compatible(),
        )
        .unwrap();
        let value = photo.embedded_video_summary().unwrap().json();
        assert_eq!(value["schemaVersion"], 1);
        assert_eq!(value["durationMs"], 3000);
        assert_eq!(value["duration"]["value"], "3000");
        assert_eq!(value["duration"]["timescale"], 1000);
        assert_eq!(value["videoCodec"], "avc1");
        assert_eq!(value["audioCodec"], Value::Null);
        assert_eq!(value["majorBrand"], "isom");
        assert_eq!(value["moovBeforeMdat"], true);
        assert_eq!(value["sizeBytes"], "19670");
        assert_eq!(value["stillDisplayDimensions"]["width"], 720);
        assert_eq!(value["stillDisplayDimensions"]["height"], 480);
        assert_eq!(value["aspectRatioDiff"], 0.0);
    }
}
