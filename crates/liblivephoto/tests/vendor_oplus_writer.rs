//! OPlus / ColorOS single-file JPEG writer contracts.
//!
//! These tests drive the public writer and re-read its output with an
//! independent JPEG/MPF parser (no crate MPF code). They cover the synthesized
//! 74-byte Big-Endian MPF v0100, existing GainMap MPF remapping, canonical
//! single-file layout, GCamera/OpCamera metadata, EXIF UserComment bit 23
//! merging and the 65502-byte APP1 XMP ceiling, plus the demux bit 23 cleanup.
mod common;

use liblivephoto::oplus_writer::{
    merge_olive_tagflag, parse_oplus_tagflags, write_oplus_jpeg, OplusJpegOptions,
    OplusUserCommentPolicy, MAX_APP1_XMP_PACKET_LEN, OPLUS_TAGFLAG_ISO_ULTRA_HDR,
    OPLUS_TAGFLAG_LOCAL_HDR, OPLUS_TAGFLAG_OLIVE, OPLUS_TAGFLAG_ULTRA_HDR,
};
use liblivephoto::{
    Input, MotionPhoto, MotionPhotoReadError, ParseOptions, UnmappedPolicy, XmpDocument,
};
use liblivephoto_format::jpeg_segments::{jpeg_image_end, jpeg_metadata_segments};

const ADOBE: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const OP_CAMERA: &str = "http://ns.oplus.com/photos/1.0/camera/";
const GCAMERA: &str = "http://ns.google.com/photos/1.0/camera/";
const GAINMAP: &[u8] = b"\xff\xd8\xff\xfe\x00\x0aGAINMAP!\xff\xd9";
const TIME_US: i64 = 812_500;

/// Marker, marker-segment range and payload range of every JPEG metadata segment.
type Segment = (u8, std::ops::Range<usize>, std::ops::Range<usize>);

fn segments(jpeg: &[u8]) -> Vec<Segment> {
    jpeg_metadata_segments(jpeg)
        .expect("JPEG metadata segments")
        .into_iter()
        .map(|segment| (segment.marker, segment.range, segment.payload))
        .collect()
}

fn app(marker: u8, payload: &[u8]) -> Vec<u8> {
    let length = u16::try_from(payload.len() + 2).expect("APP segment length");
    [&[0xff, marker][..], &length.to_be_bytes(), payload].concat()
}

fn xmp_packet(jpeg: &[u8]) -> &[u8] {
    for (marker, _, payload) in segments(jpeg) {
        if marker == 0xe1 {
            if let Some(packet) = jpeg[payload].strip_prefix(ADOBE) {
                return packet;
            }
        }
    }
    panic!("JPEG has no standard XMP APP1 packet");
}

fn segment_range(jpeg: &[u8], predicate: impl Fn(u8, &[u8]) -> bool) -> std::ops::Range<usize> {
    for (marker, range, payload) in segments(jpeg) {
        if predicate(marker, &jpeg[payload]) {
            return range;
        }
    }
    panic!("expected JPEG metadata segment is absent");
}

/// Independently parsed MPF APP2 segment.
struct MpfSegment {
    range: std::ops::Range<usize>,
    tiff_base: usize,
    version: Vec<u8>,
    number_of_images: u32,
    table_length: usize,
    table_offset: usize,
    /// Individual image attribute, size and data offset per MP Entry.
    entries: Vec<(u32, u32, u32)>,
}

impl MpfSegment {
    /// Absolute start of one individual image.
    fn image_start(&self, index: usize) -> usize {
        let (_, _, offset) = self.entries[index];
        if offset == 0 {
            0
        } else {
            self.tiff_base + offset as usize
        }
    }

    fn image_end(&self, index: usize) -> usize {
        self.image_start(index) + self.entries[index].1 as usize
    }
}

fn mpf_segment(jpeg: &[u8]) -> Option<MpfSegment> {
    let (_, range, payload) = segments(jpeg).into_iter().find(|(marker, _, payload)| {
        *marker == 0xe2 && jpeg[payload.clone()].starts_with(b"MPF\0")
    })?;
    let tiff_base = payload.start + 4;
    let tiff = &jpeg[tiff_base..payload.end];
    let little_endian = match tiff.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        other => panic!("invalid MPF TIFF identifier {other:?}"),
    };
    let u16_at = |offset: usize| -> u16 {
        let bytes: [u8; 2] = tiff[offset..offset + 2].try_into().unwrap();
        if little_endian {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        }
    };
    let u32_at = |offset: usize| -> u32 {
        let bytes: [u8; 4] = tiff[offset..offset + 4].try_into().unwrap();
        if little_endian {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    };

    let ifd = u32_at(4) as usize;
    let count = usize::from(u16_at(ifd));
    let mut version = None;
    let mut number_of_images = None;
    let mut table = None;
    for index in 0..count {
        let entry = ifd + 2 + index * 12;
        let tag = u16_at(entry);
        let kind = u16_at(entry + 2);
        let value_count = u32_at(entry + 4) as usize;
        match tag {
            0xb000 => {
                assert_eq!(kind, 7);
                assert_eq!(value_count, 4);
                version = Some(tiff[entry + 8..entry + 12].to_vec());
            }
            0xb001 => {
                assert_eq!(kind, 4);
                assert_eq!(value_count, 1);
                number_of_images = Some(u32_at(entry + 8));
            }
            0xb002 => {
                assert_eq!(kind, 7);
                assert_eq!(value_count % 16, 0);
                table = Some((value_count, u32_at(entry + 8) as usize));
            }
            _ => {}
        }
    }
    let (table_length, table_offset) = table.expect("MPF MP Entry table (0xB002)");
    let entries = (0..table_length / 16)
        .map(|index| {
            let at = table_offset + index * 16;
            (u32_at(at), u32_at(at + 4), u32_at(at + 8))
        })
        .collect();
    Some(MpfSegment {
        range,
        tiff_base,
        version: version.expect("MPF version (0xB000)"),
        number_of_images: number_of_images.expect("MPF NumberOfImages (0xB001)"),
        table_length,
        table_offset,
        entries,
    })
}

fn write(photo: &MotionPhoto<'_>, options: &OplusJpegOptions) -> Vec<u8> {
    let mut written =
        write_oplus_jpeg(photo, options, UnmappedPolicy::Reject).expect("OPlus writer");
    assert_eq!(written.files.len(), 1, "single-file output");
    written.files.remove(0).bytes
}

fn parse(bytes: &[u8], options: ParseOptions) -> MotionPhoto<'_> {
    MotionPhoto::parse(Input::SingleFile(bytes), options).expect("motion photo parse")
}

fn source_without_mpf(movie: &[u8]) -> Vec<u8> {
    [
        common::jpeg(&common::xmp(movie.len(), TIME_US, "")),
        movie.to_vec(),
    ]
    .concat()
}

fn user_comment(jpeg: &[u8]) -> Option<Vec<u8>> {
    let tiff = liblivephoto_format::jpeg_exif_tiff(jpeg).ok().flatten()?;
    liblivephoto_format::exif_user_comment(&tiff).ok().flatten()
}

fn exif_user_comment_source(movie: &[u8], raw: &[u8]) -> Vec<u8> {
    let tiff = liblivephoto_format::replace_exif_user_comment(None, raw).expect("EXIF TIFF");
    let exif = app(0xe1, &[b"Exif\0\0".as_slice(), tiff.as_slice()].concat());
    let jpeg = common::jpeg(&common::xmp(movie.len(), TIME_US, ""));
    let still = [jpeg[..2].to_vec(), exif, jpeg[2..].to_vec()].concat();
    [still, movie.to_vec()].concat()
}

fn assert_known_marker_order(jpeg: &[u8]) {
    let known: Vec<&str> = segments(jpeg)
        .into_iter()
        .filter_map(|(marker, _, payload)| match marker {
            0xe1 if jpeg[payload.start..payload.end].starts_with(b"Exif\0\0") => Some("EXIF"),
            0xe1 if jpeg[payload.start..payload.end].starts_with(ADOBE) => Some("XMP"),
            0xe2 if jpeg[payload.start..payload.end].starts_with(b"MPF\0") => Some("MPF"),
            _ => None,
        })
        .collect();
    assert_eq!(known, ["EXIF", "XMP", "MPF"]);
}

#[test]
fn synthesized_mpf_is_74_bytes_big_endian_and_layout_is_canonical() {
    let movie = common::movie(1000, 1);
    let input = source_without_mpf(&movie);
    assert!(mpf_segment(&input).is_none(), "source has no MPF segment");
    let source = parse(&input, ParseOptions::strict());
    let output = write(&source, &OplusJpegOptions::default());
    assert!(output.ends_with(&movie), "movie is appended verbatim");

    let reparsed = parse(&output, ParseOptions::strict());
    let still = reparsed.still_bytes().expect("still bytes");
    assert_eq!(
        reparsed.motion_video_bytes().expect("movie bytes"),
        movie.as_slice()
    );
    let still_end = jpeg_image_end(still, 0).expect("still EOI");
    assert_eq!(still_end, still.len(), "still is exactly one JPEG image");
    assert_known_marker_order(still);

    // Synthesized Big-Endian MPF v0100 with one 16-byte MP Entry.
    let mpf = mpf_segment(still).expect("synthesized MPF");
    assert_eq!(mpf.range.len(), 74, "MPF marker segment is 74 bytes");
    assert_eq!(
        u16::from_be_bytes([still[mpf.range.start + 2], still[mpf.range.start + 3]]),
        72,
        "MPF length field excludes the marker"
    );
    assert_eq!(mpf.version, b"0100");
    assert_eq!(mpf.number_of_images, 1);
    assert_eq!(mpf.table_length, 16);
    assert_eq!(mpf.table_offset, 50);
    assert_eq!(mpf.entries.len(), 1);
    assert_eq!(mpf.entries[0].0, 0x0003_0000, "Baseline MP Primary Image");
    assert_eq!(
        mpf.entries[0].1,
        still.len() as u32,
        "entry covers primary image bytes"
    );
    assert_eq!(mpf.entries[0].2, 0, "entry 0 offset zero");
    // 0xB002 points at the main image: offset zero means the file SOI, and the
    // declared size ends exactly at the still EOI.
    assert_eq!(mpf.image_start(0), 0);
    assert_eq!(&still[..2], &[0xff, 0xd8]);
    assert_eq!(mpf.image_end(0), still_end);

    // APP1(XMP) precedes APP2(MPF), both precede the appended movie.
    let xmp = segment_range(still, |marker, payload| {
        marker == 0xe1 && payload.starts_with(ADOBE)
    });
    assert!(xmp.end <= mpf.range.start);
    assert!(mpf.range.end <= still.len());

    let layout = reparsed.layout_invariants().expect("layout invariants");
    assert!(layout.single_file);
    assert_eq!(layout.video_start, still.len() as u64);
    assert_eq!(layout.video_end, output.len() as u64);
    assert_eq!(layout.trailing_undeclared_bytes, 0);
    assert!(layout.auxiliary_before_video);
    assert!(layout.mpf_before_video);
    assert!(!layout.legacy_micro_video_fields);
    assert!(!layout.mixed_motion_generations);
    assert_eq!(layout.motion_item_length_matches, Some(true));
    assert!(layout.is_canonical_single_file(), "{layout:?}");

    // Google + OPPO OLive metadata, no legacy MicroVideo generation.
    let packet = xmp_packet(still);
    let text = std::str::from_utf8(packet).expect("UTF-8 XMP");
    assert!(
        text.contains(&format!(r#"xmlns:GCamera="{GCAMERA}""#)),
        "{text}"
    );
    assert!(
        text.contains(&format!(r#"xmlns:OpCamera="{OP_CAMERA}""#)),
        "{text}"
    );
    assert!(text.contains(r#"OpCamera:OLivePhotoVersion="2""#), "{text}");
    assert!(
        text.contains(&format!(r#"OpCamera:VideoLength="{}""#, movie.len())),
        "{text}"
    );
    assert!(
        text.contains(r#"OpCamera:MotionPhotoPrimaryPresentationTimestampUs="812500""#),
        "{text}"
    );
    assert!(
        text.contains(r#"OpCamera:MotionPhotoOwner="oplus""#),
        "{text}"
    );
    assert!(!text.contains("MicroVideo"), "{text}");

    let document = XmpDocument::parse(packet).expect("XMP document");
    let fields = document.fields();
    assert_eq!(fields.camera_values.get("MotionPhoto"), Some(&1));
    assert_eq!(fields.camera_values.get("MotionPhotoVersion"), Some(&1));
    assert_eq!(
        fields
            .camera_values
            .get("MotionPhotoPresentationTimestampUs"),
        Some(&TIME_US)
    );
    assert!(!fields
        .camera_values
        .keys()
        .any(|key| key.contains("MicroVideo")));
    let directory = &fields.directory;
    assert_eq!(directory.len(), 2);
    assert_eq!(directory[0].semantic, "Primary");
    assert_eq!(directory[0].length, 0);
    assert_eq!(directory[1].mime, "video/mp4");
    assert_eq!(directory[1].semantic, "MotionPhoto");
    assert_eq!(directory[1].length, movie.len() as u64);
    let still_images = directory
        .iter()
        .filter(|item| !item.semantic.eq_ignore_ascii_case("MotionPhoto"))
        .count();
    assert_eq!(still_images, mpf.number_of_images as usize);
}

/// Android Ultra HDR still with an appended gain map, a two-entry MPF
/// directory and a trailing Motion Photo movie.
fn synthetic_gainmap_source(movie: &[u8]) -> Vec<u8> {
    let gainmap_item = format!(
        r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="GainMap" Item:Length="{}" Item:Padding="0"/></rdf:li>"#,
        GAINMAP.len()
    );
    let xmp = common::xmp(movie.len(), TIME_US, &gainmap_item).replace(
        "Camera:MotionPhoto=\"1\"",
        "xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\" hdrgm:Version=\"1.0\" Camera:MotionPhoto=\"1\"",
    );
    let xmp_segment = app(0xe1, &[ADOBE, xmp.as_bytes()].concat());
    let build_mpf = |primary_len: u32, gainmap_rel_offset: u32| {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"MM\0*\0\0\0\x08");
        tiff.extend_from_slice(&3_u16.to_be_bytes());
        tiff.extend_from_slice(&[0xb0, 0x00, 0, 7, 0, 0, 0, 4]);
        tiff.extend_from_slice(b"0100");
        tiff.extend_from_slice(&[0xb0, 0x01, 0, 4, 0, 0, 0, 1, 0, 0, 0, 2]);
        tiff.extend_from_slice(&[0xb0, 0x02, 0, 7, 0, 0, 0, 32, 0, 0, 0, 50]);
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        // Primary image: offset zero, size is the absolute end.
        tiff.extend_from_slice(&0x0003_0000_u32.to_be_bytes());
        tiff.extend_from_slice(&primary_len.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        // Gain map.
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        tiff.extend_from_slice(&(GAINMAP.len() as u32).to_be_bytes());
        tiff.extend_from_slice(&gainmap_rel_offset.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        app(0xe2, &[b"MPF\0".as_slice(), tiff.as_slice()].concat())
    };
    let provisional_mpf = build_mpf(0, 0);
    let mpf_tiff_base = 2 + xmp_segment.len() + 4 + 4;
    let primary_len = 2 + xmp_segment.len() + provisional_mpf.len() + 2;
    let gainmap_rel_offset = (primary_len - mpf_tiff_base) as u32;
    let mpf_segment = build_mpf(primary_len as u32, gainmap_rel_offset);
    let still = [
        b"\xff\xd8".as_slice(),
        xmp_segment.as_slice(),
        mpf_segment.as_slice(),
        b"\xff\xd9",
        GAINMAP,
    ]
    .concat();
    [still.as_slice(), movie].concat()
}

#[test]
fn existing_gainmap_mpf_is_remapped_and_stays_before_the_movie() {
    let movie = common::movie(1000, 1);
    let input = synthetic_gainmap_source(&movie);
    let source = parse(&input, ParseOptions::compatible());
    let source_still = source.still_bytes().expect("source still");
    let source_mpf = mpf_segment(source_still).expect("source MPF");
    assert_eq!(source_mpf.entries.len(), 2);

    let output = write(&source, &OplusJpegOptions::default());
    assert!(output.ends_with(&movie));
    let reparsed = parse(&output, ParseOptions::strict());
    let still = reparsed.still_bytes().expect("still bytes");
    let still_end = jpeg_image_end(still, 0).expect("still EOI");
    assert_known_marker_order(still);

    let mpf = mpf_segment(still).expect("remapped MPF");
    assert_eq!(mpf.version, b"0100");
    assert_eq!(mpf.number_of_images, 2);
    assert_eq!(mpf.table_length, 32);
    assert_eq!(mpf.entries.len(), 2);
    // Entry order is preserved: primary first, gain map second.
    assert_eq!(mpf.entries[0].0, 0x0003_0000);
    assert_eq!(mpf.entries[0].2, 0, "primary keeps offset zero");
    assert_ne!(mpf.entries[1].2, 0, "gain map has a relative offset");
    assert_eq!(mpf.image_start(0), 0);
    assert_eq!(mpf.entries[0].1 as usize, mpf.image_start(1));
    assert_eq!(mpf.entries[1].1 as usize, GAINMAP.len());
    assert_eq!(
        still_end,
        mpf.image_start(1),
        "gain map begins directly after the still EOI"
    );
    assert_eq!(
        mpf.image_end(1),
        still.len(),
        "MPF covers still and gain map"
    );
    assert_eq!(&still[mpf.image_start(1)..mpf.image_end(1)], GAINMAP);
    // The independent parser must locate the same gain-map bytes as the
    // source MPF did, after metadata length changes.
    assert_eq!(
        &source_still[source_mpf.image_start(1)..source_mpf.image_end(1)],
        &still[mpf.image_start(1)..mpf.image_end(1)]
    );

    let document = XmpDocument::parse(xmp_packet(still)).expect("XMP document");
    let semantics: Vec<&str> = document
        .fields()
        .directory
        .iter()
        .map(|item| item.semantic.as_str())
        .collect();
    assert_eq!(semantics, ["Primary", "GainMap", "MotionPhoto"]);

    let layout = reparsed.layout_invariants().expect("layout invariants");
    assert_eq!(layout.video_start, still.len() as u64);
    assert_eq!(layout.video_end, output.len() as u64);
    assert_eq!(layout.trailing_undeclared_bytes, 0);
    assert!(layout.auxiliary_before_video);
    assert!(layout.mpf_before_video);
    assert!(!layout.mixed_motion_generations);
    assert!(layout.is_canonical_single_file(), "{layout:?}");

    // A default rewrite of the output reproduces it byte for byte.
    assert_eq!(write(&reparsed, &OplusJpegOptions::default()), output);
}

#[test]
fn user_comment_merge_sets_bit23_and_preserves_hdr_bits() {
    let movie = common::movie(1000, 1);
    let hdr_bits = OPLUS_TAGFLAG_ULTRA_HDR | OPLUS_TAGFLAG_ISO_ULTRA_HDR | OPLUS_TAGFLAG_LOCAL_HDR;
    let raw = format!("ASCII\0\0\0oplus_{hdr_bits:016}suffix\0").into_bytes();
    let input = exif_user_comment_source(&movie, &raw);
    let source = parse(&input, ParseOptions::strict());
    let output = write(&source, &OplusJpegOptions::default());

    let reparsed = parse(&output, ParseOptions::strict());
    let comment = user_comment(reparsed.still_bytes().expect("still")).expect("UserComment");
    let flags = parse_oplus_tagflags(&comment).expect("OPlus tagflags");
    assert!(flags.has_exif_ascii_header);
    assert_eq!(flags.prefix, "oplus_");
    assert_eq!(flags.digit_count, 16, "zero padding is preserved");
    assert_eq!(flags.flags, hdr_bits | OPLUS_TAGFLAG_OLIVE);
    for bit in [
        OPLUS_TAGFLAG_ULTRA_HDR,
        OPLUS_TAGFLAG_ISO_ULTRA_HDR,
        OPLUS_TAGFLAG_LOCAL_HDR,
    ] {
        assert_ne!(flags.flags & bit, 0, "HDR routing bit survives");
    }
    assert!(comment.ends_with(b"suffix\0"), "surrounding bytes survive");
    assert_eq!(merge_olive_tagflag(Some(&comment)), comment);

    // A default rewrite of the output reproduces the bytes exactly, including
    // the tagflag, MPF offsets and movie.
    assert_eq!(write(&reparsed, &OplusJpegOptions::default()), output);

    // MergeExistingOnly leaves a non-OPlus comment untouched.
    let plain = b"ASCII\0\0\0plain comment".to_vec();
    let plain_input = exif_user_comment_source(&movie, &plain);
    let plain_source = parse(&plain_input, ParseOptions::strict());
    let merge_existing = OplusJpegOptions {
        user_comment: OplusUserCommentPolicy::MergeExistingOnly,
        ..Default::default()
    };
    let untouched = write(&plain_source, &merge_existing);
    let untouched = parse(&untouched, ParseOptions::strict());
    assert_eq!(
        user_comment(untouched.still_bytes().expect("still")).as_deref(),
        Some(plain.as_slice())
    );

    // Skip leaves an existing OPlus comment byte-identical.
    let skip = OplusJpegOptions {
        user_comment: OplusUserCommentPolicy::Skip,
        ..Default::default()
    };
    let skipped = write(&source, &skip);
    let skipped = parse(&skipped, ParseOptions::strict());
    assert_eq!(
        user_comment(skipped.still_bytes().expect("still")).as_deref(),
        Some(raw.as_slice())
    );
}

fn xmp_with_padding(movie_len: usize, padding: usize) -> String {
    let base = common::xmp(movie_len, TIME_US, "");
    let anchor = format!(r#"Camera:MotionPhotoPresentationTimestampUs="{TIME_US}""#);
    let needle = format!("{anchor}>");
    assert_eq!(base.matches(&needle).count(), 1);
    let replacement = format!("{anchor}>{}", "x".repeat(padding));
    base.replacen(&needle, &replacement, 1)
}

fn source_with_xmp_padding(movie: &[u8], padding: usize) -> Vec<u8> {
    [
        common::jpeg(&xmp_with_padding(movie.len(), padding)),
        movie.to_vec(),
    ]
    .concat()
}

#[test]
fn app1_xmp_limit_is_65502_without_truncation() {
    assert_eq!(MAX_APP1_XMP_PACKET_LEN, 65_502);
    let movie = common::movie(1000, 1);
    // Calibrate: rewrite keeps the padding text verbatim, so the output packet
    // grows exactly one byte per extra padding byte.
    let calibration_padding = 1024usize;
    let calibration = source_with_xmp_padding(&movie, calibration_padding);
    let calibration = parse(&calibration, ParseOptions::strict());
    let calibration_output = write(&calibration, &OplusJpegOptions::default());
    let calibration = parse(&calibration_output, ParseOptions::strict());
    let base_length = xmp_packet(calibration.still_bytes().expect("still")).len();
    assert!(base_length < MAX_APP1_XMP_PACKET_LEN);
    let padding_for = |target: usize| -> usize {
        assert!(target >= base_length);
        calibration_padding + (target - base_length)
    };

    // Exactly 65502 bytes is accepted and written without truncation.
    let accepted = source_with_xmp_padding(&movie, padding_for(MAX_APP1_XMP_PACKET_LEN));
    let accepted = parse(&accepted, ParseOptions::strict());
    let accepted_output = write(&accepted, &OplusJpegOptions::default());
    let accepted = parse(&accepted_output, ParseOptions::strict());
    let still = accepted.still_bytes().expect("still");
    let packet = xmp_packet(still);
    assert_eq!(packet.len(), MAX_APP1_XMP_PACKET_LEN);
    let text = std::str::from_utf8(packet).expect("UTF-8 XMP");
    assert!(text.contains("xxxxxxxxxx"), "padding text is retained");
    assert!(text.contains(r#"OpCamera:OLivePhotoVersion="2""#), "{text}");
    XmpDocument::parse(packet).expect("accepted XMP parses");

    // One more byte is blocked explicitly instead of being truncated.
    let rejected = source_with_xmp_padding(&movie, padding_for(MAX_APP1_XMP_PACKET_LEN + 1));
    let rejected = parse(&rejected, ParseOptions::strict());
    match write_oplus_jpeg(
        &rejected,
        &OplusJpegOptions::default(),
        UnmappedPolicy::Reject,
    ) {
        Err(MotionPhotoReadError::ConversionBlocked(messages)) => {
            assert!(
                messages.iter().any(|message| message.contains("APP1 XMP")),
                "{messages:?}"
            );
            assert!(
                messages.iter().any(|message| message.contains("65502")),
                "{messages:?}"
            );
        }
        other => panic!("oversize XMP must be blocked explicitly: {other:?}"),
    }

    // The failure is the XMP ceiling, not a broken input: the huge source still
    // parses as a motion photo.
    let rejected_again = source_with_xmp_padding(&movie, padding_for(MAX_APP1_XMP_PACKET_LEN + 2));
    let rejected_again = parse(&rejected_again, ParseOptions::strict());
    assert!(write_oplus_jpeg(
        &rejected_again,
        &OplusJpegOptions::default(),
        UnmappedPolicy::Reject
    )
    .is_err());
}

#[test]
fn strip_to_still_clears_olive_bit_and_keeps_other_bits() {
    let movie = common::movie(1000, 1);
    let hdr_bits = OPLUS_TAGFLAG_ULTRA_HDR | OPLUS_TAGFLAG_ISO_ULTRA_HDR | OPLUS_TAGFLAG_LOCAL_HDR;
    let raw = format!(
        "ASCII\0\0\0oplus_{:016}suffix\0",
        hdr_bits | OPLUS_TAGFLAG_OLIVE
    )
    .into_bytes();
    let input = exif_user_comment_source(&movie, &raw);
    let source = parse(&input, ParseOptions::strict());
    let output = write(&source, &OplusJpegOptions::default());

    let reparsed = parse(&output, ParseOptions::strict());
    let still = reparsed.still_bytes().expect("still");
    let text = std::str::from_utf8(xmp_packet(still)).expect("UTF-8 XMP");
    assert!(text.contains("OpCamera:"), "{text}");
    assert!(parse_oplus_tagflags(&user_comment(still).expect("comment"))
        .expect("tagflags")
        .has_olive_flag());

    let stripped = reparsed.strip_to_still().expect("strip");
    // Repeated extraction returns identical bytes.
    assert_eq!(stripped, reparsed.strip_to_still().expect("strip again"));
    assert_eq!(
        jpeg_image_end(&stripped, 0).expect("stripped EOI"),
        stripped.len()
    );

    let comment = user_comment(&stripped).expect("stripped UserComment");
    let flags = parse_oplus_tagflags(&comment).expect("stripped tagflags");
    assert!(!flags.has_olive_flag(), "bit 23 is cleared");
    assert_eq!(flags.flags, hdr_bits, "every other bit is preserved");
    assert_eq!(flags.digit_count, 16);
    assert!(comment.ends_with(b"suffix\0"));

    let text = std::str::from_utf8(xmp_packet(&stripped)).expect("UTF-8 XMP");
    assert!(!text.contains("MotionPhoto"), "{text}");
    assert!(!text.contains("MicroVideo"), "{text}");
    assert!(!text.contains("OpCamera:"), "{text}");
    assert!(!text.contains("OLivePhotoVersion"), "{text}");
    assert!(matches!(
        MotionPhoto::parse(Input::SingleFile(&stripped), ParseOptions::compatible()),
        Err(MotionPhotoReadError::Unrecognized)
    ));

    // A comment without bit 23 is byte-identical after stripping.
    let clean = format!("ASCII\0\0\0oplus_{hdr_bits:016}suffix\0").into_bytes();
    let clean_input = exif_user_comment_source(&movie, &clean);
    let clean_source = parse(&clean_input, ParseOptions::strict());
    let skip = OplusJpegOptions {
        user_comment: OplusUserCommentPolicy::Skip,
        ..Default::default()
    };
    let clean_output = write(&clean_source, &skip);
    let clean_output = parse(&clean_output, ParseOptions::strict());
    let clean_still = clean_output.strip_to_still().expect("clean strip");
    assert_eq!(
        user_comment(&clean_still).as_deref(),
        Some(clean.as_slice())
    );

    // A non-OPlus comment is never rewritten.
    let plain = b"ASCII\0\0\0plain comment".to_vec();
    let plain_input = exif_user_comment_source(&movie, &plain);
    let plain_source = parse(&plain_input, ParseOptions::strict());
    let plain_output = write(&plain_source, &skip);
    let plain_output = parse(&plain_output, ParseOptions::strict());
    let plain_still = plain_output.strip_to_still().expect("plain strip");
    assert_eq!(
        user_comment(&plain_still).as_deref(),
        Some(plain.as_slice())
    );
}
