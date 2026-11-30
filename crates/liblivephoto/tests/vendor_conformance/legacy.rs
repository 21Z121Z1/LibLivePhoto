use crate::bytes::*;
use crate::{common, Oracle, ALGEBRA, BYTE};
use liblivephoto::{
    Input, MediaTime, MotionPhoto, ParseOptions, TargetProfile, UnmappedPolicy, VendorDialect,
    WritePolicy,
};
use serde_json::Value;

pub(super) const HONOR: &[Oracle] = &[
    ("HONOR-REC-002", BYTE, honor_raw_probe),
    ("HONOR-READ-001", BYTE, honor_trailer),
    ("HONOR-READ-002", BYTE, honor_directory),
    ("HONOR-EDIT-001", BYTE, honor_edit),
    ("HONOR-EDIT-002", ALGEBRA, honor_trailer_conversion),
    ("HONOR-SAVE-001", ALGEBRA, honor_serialization),
];
pub(super) const HUAWEI: &[Oracle] = &[
    ("HUAWEI-READ-001", BYTE, huawei_trailer),
    ("HUAWEI-EDIT-001", ALGEBRA, huawei_trailer_conversion),
];
pub(super) const MEIZU: &[Oracle] = &[
    ("MEIZU-READ-001", BYTE, meizu_legacy),
    ("MEIZU-READ-002", BYTE, meizu_android),
    ("MEIZU-EDIT-001", BYTE, meizu_edit),
    ("MEIZU-SAVE-001", ALGEBRA, meizu_padding),
    ("MEIZU-SAVE-002", ALGEBRA, meizu_serialization),
];
pub(super) const ZTE: &[Oracle] = &[
    ("ZTE-READ-001", BYTE, zte_directory),
    ("ZTE-EDIT-001", BYTE, zte_cleanup),
    ("ZTE-SAVE-001", ALGEBRA, zte_serialization),
];

fn field(value: &str, width: usize) -> Vec<u8> {
    assert!(value.is_ascii() && value.len() <= width);
    let mut result = value.as_bytes().to_vec();
    result.resize(width, b' ');
    result
}

fn trailer(clause: &Value, movie_len: usize, version: Option<&str>) -> Vec<u8> {
    let width = number(clause, "field_width") as usize;
    let mut result = version.map_or_else(Vec::new, |tag| field(tag, width));
    result.extend_from_slice(&field(string(clause, "play_fields"), width));
    let declared = movie_len + number(clause, "length_bias") as usize;
    result.extend_from_slice(&field(
        &format!("{}{declared}", string(clause, "prefix")),
        width,
    ));
    result
}

fn verify_trailer_ranges(clause: &Value, version: Option<&str>) {
    let movie = common::movie(1800, 1);
    let tail = trailer(clause, movie.len(), version);
    assert_eq!(tail.len() as u64, number(clause, "trailer_bytes"));
    let data = [JPEG, movie.as_slice(), tail.as_slice()].concat();
    let photo = read(&data);
    assert_eq!(photo.asset().dialect, VendorDialect::LiveTrailer);
    let range = photo.motion_video().extents[0];
    assert_eq!(range.lower_bound, JPEG.len() as u64);
    assert_eq!(range.upper_bound, (data.len() - tail.len()) as u64);
    assert_eq!(photo.motion_video_bytes().unwrap(), movie);
    assert_eq!(photo.still_bytes().unwrap(), JPEG);
    assert_eq!(photo.presentation_time(), None);
    let parse_in =
        |bytes: &[u8], options| MotionPhoto::parse(Input::SingleFile(bytes), options).is_ok();
    assert!(!parse_in(&data, ParseOptions::strict()));
    for bad in [
        "LIVE_0",
        "LIVE_-1",
        "LIVE_184467440737095",
        "LIVE_1x",
        "LVIE_123",
        "LIVE_",
    ] {
        let mut invalid = data.clone();
        let width = number(clause, "field_width") as usize;
        let start = invalid.len() - width;
        invalid[start..].copy_from_slice(&field(bad, width));
        assert!(!parse_in(&invalid, ParseOptions::compatible()), "{bad}");
    }
    for remove in [1, 3, 20] {
        assert!(
            !parse_in(&data[..data.len() - remove], ParseOptions::compatible()),
            "truncated by {remove}"
        );
    }
    let mut bad = data.clone();
    bad[0] = 0;
    assert!(!parse_in(&bad, ParseOptions::compatible()));
}

fn honor_trailer(clause: &Value) {
    for version in ["v2_f0", "v2_f00000123", "V2_F67"] {
        verify_trailer_ranges(clause, Some(version));
    }
}

fn honor_versioned_trailer(movie_len: usize) -> Vec<u8> {
    let width = 20;
    let declared = movie_len + width;
    [
        field("v2_f0", width),
        field("0:500", width),
        field(&format!("LIVE_{declared}"), width),
    ]
    .concat()
}

fn honor_raw_probe(clause: &Value) {
    let minimum = number(clause, "minimum_length") as usize;
    let width = number(clause, "last_field_width") as usize;
    let prefix = string(clause, "prefix");
    assert_eq!(minimum, 60);
    assert_eq!(width, 20);
    assert_eq!(prefix, "LIVE_");

    // The library must validate the JPEG and movie after the raw probe. A
    // complete versioned trailer is the only accepted form.
    let movie = common::movie(1100, 1);
    let tail = honor_versioned_trailer(movie.len());
    let accepted = [JPEG, movie.as_slice(), tail.as_slice()].concat();
    let photo = read(&accepted);
    assert_eq!(photo.asset().dialect, VendorDialect::LiveTrailer);
    assert_eq!(photo.motion_video_bytes().unwrap(), movie);

    let width = number(clause, "last_field_width") as usize;
    let declared = movie.len() + width;
    let play = field("0:500", width);
    let version = field("v2_f0", width);
    let mut variants = Vec::new();
    // The trimmed last field must START with LIVE_. An embedded LIVE_ after a
    // foreign prefix must not select the movie.
    variants.push((
        "X_LIVE_ embedded prefix",
        field(&format!("X_LIVE_{declared}"), width),
    ));
    variants.push((
        "lowercase prefix",
        field(&format!("live_{declared}"), width),
    ));
    variants.push(("invalid decimal", field("LIVE_1x", width)));
    variants.push(("truncated decimal", field("LIVE_", width)));
    for (label, tag) in variants {
        let data = [
            JPEG,
            movie.as_slice(),
            version.as_slice(),
            play.as_slice(),
            tag.as_slice(),
        ]
        .concat();
        assert!(
            MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::compatible()).is_err(),
            "{label}"
        );
    }

    // A raw 60-byte field set is not a motion file by itself.
    let bare = [
        version.as_slice(),
        play.as_slice(),
        field(&format!("LIVE_{declared}"), width).as_slice(),
    ]
    .concat();
    assert_eq!(bare.len(), minimum);
    assert!(MotionPhoto::parse(Input::SingleFile(&bare), ParseOptions::compatible()).is_err());
    let mut truncated = accepted.clone();
    truncated.pop();
    assert!(MotionPhoto::parse(Input::SingleFile(&truncated), ParseOptions::compatible()).is_err());
    let mut not_jpeg = accepted.clone();
    not_jpeg[0] = 0;
    assert!(MotionPhoto::parse(Input::SingleFile(&not_jpeg), ParseOptions::compatible()).is_err());
}

fn huawei_trailer(clause: &Value) {
    verify_trailer_ranges(clause, None);
}

fn honor_directory(clause: &Value) {
    let movie = common::movie(1200, 1);
    let pts = number(clause, "timestamp_us");
    let packet = common::xmp(movie.len(), pts as i64, "");
    let still = common::jpeg(&packet);
    let joined = [still.as_slice(), movie.as_slice()].concat();
    let photo = strict(&joined);
    assert_eq!(
        photo.presentation_time(),
        MediaTime::new(pts as i64, 1_000_000)
    );
    assert_eq!(
        photo.motion_video().extents[0].lower_bound,
        still.len() as u64
    );
    assert_eq!(photo.motion_video_bytes().unwrap(), movie);
}

fn honor_edit(clause: &Value) {
    let movie = common::movie(1200, 1);
    let from = string(clause, "trim_start");
    let to = string(clause, "trim_end");
    let packet = common::xmp(movie.len(), 725_000, "").replace(
        "Camera:MotionPhoto=\"1\"",
        &format!("Camera:{from}=\"100000\" Camera:{to}=\"1000000\" Camera:MotionPhoto=\"1\""),
    );
    let still = common::jpeg(&packet);
    let joined = [still.as_slice(), movie.as_slice()].concat();
    let same = write_android(&strict(&joined));
    let same_xmp = xmp(&same);
    assert_eq!(same_xmp.property(CAMERA, from), Some("100000"));
    assert_eq!(same_xmp.property(CAMERA, to), Some("1000000"));

    let replacement = common::movie(2000, 1);
    let replaced = write_android(&parts(&joined, &replacement, 642_000));
    assert_eq!(strict(&replaced).motion_video_bytes().unwrap(), replacement);
    let edited_xmp = xmp(&replaced);
    assert_eq!(edited_xmp.property(CAMERA, from), None);
    assert_eq!(edited_xmp.property(CAMERA, to), None);
}

fn converted_trailer(clause: &Value, version: Option<&str>) {
    for scale in [900, 1200, 1600] {
        let movie = common::movie(scale, 1);
        let tail = trailer(clause, movie.len(), version);
        let data = [JPEG, movie.as_slice(), tail.as_slice()].concat();
        let photo = read(&data);
        let original = photo
            .plan(TargetProfile::PreserveSource, WritePolicy::default())
            .execute()
            .unwrap();
        assert_eq!(original.files[0].bytes, data);
        assert!(photo
            .plan(TargetProfile::AndroidJpeg, WritePolicy::default())
            .execute()
            .is_err());
        let result = photo
            .plan(
                TargetProfile::AndroidJpeg,
                WritePolicy {
                    unmapped: UnmappedPolicy::PreserveSidecars,
                    ..Default::default()
                },
            )
            .execute()
            .unwrap();
        let converted = strict(&result.files[0].bytes);
        assert_eq!(converted.motion_video_bytes().unwrap(), movie);
        assert_eq!(converted.presentation_time(), None);
        assert_eq!(result.files[1].bytes, tail);
    }
}

fn honor_trailer_conversion(clause: &Value) {
    converted_trailer(clause, Some("v2_f0"));
}
fn huawei_trailer_conversion(clause: &Value) {
    converted_trailer(clause, None);
}

fn honor_serialization(clause: &Value) {
    let boundary = number(clause, "field_width") as usize;
    let source = common::movie(1100, 1);
    let tail = trailer(clause, source.len(), Some("v2_f11"));
    let tag = std::str::from_utf8(&tail[2 * boundary..])
        .unwrap()
        .trim_end();
    let number = tag
        .strip_prefix(string(clause, "prefix"))
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert_eq!(number - boundary, source.len());
    let data = [JPEG, source.as_slice(), tail.as_slice()].concat();
    let movie = read(&data);
    let standard = write_android(&movie);
    assert_eq!(write_android(&strict(&standard)), standard);

    // Standard conversion must append the complete source movie; a truncated
    // video that matches its own directory length must not pass.
    let result = movie
        .plan(
            TargetProfile::AndroidJpeg,
            WritePolicy {
                unmapped: UnmappedPolicy::PreserveSidecars,
                ..Default::default()
            },
        )
        .execute()
        .unwrap();
    let converted_bytes = &result.files[0].bytes;
    let converted = strict(converted_bytes);
    assert_eq!(converted.motion_video_bytes().unwrap(), source);
    assert_eq!(converted.presentation_time(), None);
    let range = converted.motion_video().extents[0];
    assert_eq!(range.upper_bound as usize, converted_bytes.len());
    assert_eq!(
        range.lower_bound as usize,
        converted_bytes.len() - source.len()
    );
    assert_eq!(
        &converted_bytes[range.lower_bound as usize..range.upper_bound as usize],
        source.as_slice()
    );
    assert_eq!(result.files[1].bytes, tail);
}

fn meizu_legacy(clause: &Value) {
    let ns = string(clause, "namespace");
    let movie = common::movie(1700, 1);
    for (origin, cover) in [(123, None), (0, Some(250)), (754, Some(0))] {
        let cover_property = cover.map_or_else(String::new, |v| format!(r#" mz:LiveCover="{v}""#));
        let attrs = format!(
            r#"xmlns:mz="{ns}" mz:LivePhoto="{origin}_{}"{cover_property}"#,
            movie.len()
        );
        let joined = motion_file(&attrs, &movie, "");
        let photo = read(&joined);
        assert_eq!(photo.asset().dialect, VendorDialect::MeizuLegacy);
        let expected = MediaTime::new(i64::from(cover.unwrap_or(origin)), 1000);
        assert_eq!(photo.presentation_time(), expected);
        assert_eq!(photo.motion_video_bytes().unwrap(), movie);
        assert!(MotionPhoto::parse(
            Input::SingleFile(&joined[..joined.len() - 2]),
            ParseOptions::compatible()
        )
        .is_err());
    }
    for bad in ["-1_100", "12_0", "1_18446744073709551615", "1_", "100"] {
        let attrs = format!(r#"xmlns:mz="{ns}" mz:LivePhoto="{bad}""#);
        let bad = motion_file(&attrs, &movie, "");
        assert!(MotionPhoto::parse(Input::SingleFile(&bad), ParseOptions::compatible()).is_err());
    }
}

fn meizu_android(clause: &Value) {
    let movie = common::movie(1500, 1);
    let us = number(clause, "timestamp_us") as i64;
    let modern = [
        common::jpeg(&common::xmp(movie.len(), us, "")),
        movie.clone(),
    ]
    .concat();
    let legacy = motion_file(
        &format!(
            r#"c:MicroVideo="1" c:MicroVideoVersion="1" c:MicroVideoOffset="{}" c:MicroVideoPresentationTimestampUs="{us}""#,
            movie.len(),
        ),
        &movie,
        "",
    );
    for data in [&modern, &legacy] {
        let photo = strict(data);
        assert_eq!(photo.motion_video_bytes().unwrap(), movie);
        assert_eq!(
            photo.motion_video().extents[0].upper_bound as usize,
            data.len()
        );
        assert_eq!(photo.presentation_time(), MediaTime::new(us, 1_000_000));
    }
}

fn meizu_edit(clause: &Value) {
    let ns = string(clause, "namespace");
    let movie = common::movie(1300, 1);
    let mut attrs = format!(r#"xmlns:mz="{ns}" mz:LivePhoto="111_{}""#, movie.len());
    for (field, value) in [
        ("OriginPresentationTime", "111"),
        ("LiveCover", "333"),
        ("LiveCrop", "2_4"),
        ("LiveMute", "1"),
    ] {
        attrs.push_str(&format!(" mz:{field}=\"{value}\""));
    }
    attrs.push_str(" mz:Opaque=\"source extension\"");
    let source = motion_file(&attrs, &movie, "");
    let cover = read(&source);
    let intact = write_android(&cover);
    assert_eq!(xmp(&intact).property(ns, "LiveCrop"), Some("2_4"));

    let replacement = common::movie(2100, 1);
    let output = write_android(&parts(&source, &replacement, 650_000));
    let meta = xmp(&output);
    for field in param(clause, "clear").as_array().unwrap() {
        assert_eq!(meta.property(ns, field.as_str().unwrap()), None);
    }
    assert_eq!(meta.property(ns, "Opaque"), Some("source extension"));
    assert_eq!(strict(&output).motion_video_bytes().unwrap(), replacement);
}

fn meizu_padding(clause: &Value) {
    let declared = number(clause, "sdk_primary_padding") as usize;
    let movie = common::movie(1100, 1);
    let body = common::xmp(movie.len(), 210_000, "").replace(
        "Item:Length=\"0\"",
        &format!("Item:Length=\"0\" Item:Padding=\"{declared}\""),
    );
    for padding in [0, declared] {
        let jpg = common::jpeg(&body);
        let source = [jpg.as_slice(), &vec![0; padding], movie.as_slice()].concat();
        let converted = write_android(&strict(&source));
        let output = strict(&converted);
        assert_eq!(output.motion_video_bytes().unwrap(), movie);
        let meta = xmp(&converted);
        let item = meta.still_items().next().unwrap();
        assert_eq!(
            attr(item, ITEM, "Padding")
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            padding
        );
        let still = output.still_bytes().unwrap();
        let encoded_end = liblivephoto_format::jpeg_image_end(still, 0).unwrap();
        assert_eq!(&still[encoded_end..], vec![0; padding]);
    }
}

fn meizu_serialization(clause: &Value) {
    let ns = string(clause, "namespace");
    let movie = common::movie(1800, 1);
    let old = motion_file(
        &format!(r#"xmlns:mz="{ns}" mz:LivePhoto="143_{}""#, movie.len()),
        &movie,
        "",
    );
    let output = write_android(&read(&old));
    let parsed = strict(&output);
    assert_eq!(
        parsed.presentation_time(),
        MediaTime::new(143_000, 1_000_000)
    );
    assert_eq!(parsed.motion_video_bytes().unwrap(), movie);
    assert_eq!(write_android(&parsed), output);
}

fn zte_directory_body(mime: &str, semantic: &str, length: usize) -> String {
    format!(
        concat!(
            "<co:Directory><rdf:Seq>",
            "<rdf:li rdf:parseType=\"Resource\"><co:Item i:Mime=\"image/jpeg\" ",
            "i:Semantic=\"Primary\" i:Length=\"0\" i:Padding=\"0\"/></rdf:li>",
            "<rdf:li rdf:parseType=\"Resource\"><co:Item i:Mime=\"",
            "{}",
            "\" i:Semantic=\"",
            "{}",
            "\" i:Length=\"",
            "{}",
            "\" i:Padding=\"0\"/></rdf:li>",
            "</rdf:Seq></co:Directory>",
        ),
        mime, semantic, length
    )
}

fn zte_media(mime: &str, semantic: &str, declared: usize, movie: &[u8]) -> Vec<u8> {
    let attrs = concat!(
        "c:MotionPhoto=\"1\" c:MotionPhotoVersion=\"1\" ",
        "c:MotionPhotoPresentationTimestampUs=\"560000\""
    );
    let data = motion_file(attrs, movie, &zte_directory_body(mime, semantic, declared));
    debug_assert!(data.ends_with(movie));
    data
}

fn zte_directory(clause: &Value) {
    let semantic = string(clause, "semantic");
    let mime = string(clause, "mime");
    let movie = common::movie(1600, 1);
    // Hand-build the directory. The writer is not used, so the reader is
    // exercised on foreign bytes.
    let data = zte_media(mime, semantic, movie.len(), &movie);
    let still_len = data.len() - movie.len();
    let photo = strict(&data);
    assert_eq!(photo.still_bytes().unwrap(), &data[..still_len]);
    assert_eq!(photo.motion_video_bytes().unwrap(), movie);
    let extent = photo.motion_video().extents[0];
    assert_eq!(
        (extent.lower_bound, extent.upper_bound),
        (still_len as u64, data.len() as u64)
    );
    let meta = xmp(&data[..still_len]);
    let item = meta.motion_item().unwrap();
    assert_eq!(attr(item, ITEM, "Semantic"), Some(semantic));
    assert_eq!(attr(item, ITEM, "Mime"), Some(mime));
    let declared = attr(item, ITEM, "Length")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert_eq!(declared, movie.len());
    // The declared directory length must end exactly at EOF.
    assert_eq!(still_len + declared, data.len());

    // A non-video MIME value must be rejected even when the payload is movie.
    let non_video = zte_media("video/avc", semantic, movie.len(), &movie);
    assert!(
        MotionPhoto::parse(Input::SingleFile(&non_video), ParseOptions::strict()).is_err(),
        "non-video MIME"
    );

    // Bytes after the declared movie end must not extend the movie range.
    let mut trailing = data.clone();
    trailing.extend_from_slice(b"JUNK");
    assert!(
        MotionPhoto::parse(Input::SingleFile(&trailing), ParseOptions::compatible()).is_err(),
        "trailing bytes"
    );
    // A declared length that absorbs trailing bytes describes a movie range that
    // does not end at the encoded movie boundary; strict mode must reject it.
    let mut absorbed = zte_media(mime, semantic, movie.len() + 4, &movie);
    absorbed.extend_from_slice(b"JUNK");
    assert!(
        MotionPhoto::parse(Input::SingleFile(&absorbed), ParseOptions::strict()).is_err(),
        "declared length absorbs trailing bytes"
    );

    // A declared length that does not reach EOF must not shift the movie start.
    let short = zte_media(mime, semantic, movie.len() - 8, &movie);
    assert!(
        MotionPhoto::parse(Input::SingleFile(&short), ParseOptions::compatible()).is_err(),
        "short declared length"
    );
    let long = zte_media(mime, semantic, movie.len() + 8, &movie);
    assert!(
        MotionPhoto::parse(Input::SingleFile(&long), ParseOptions::compatible()).is_err(),
        "long declared length"
    );
}

fn zte_cleanup(clause: &Value) {
    let movie = common::movie(1600, 1);
    let old = motion_file(
        &format!(
            r#"c:MicroVideo="1" c:MicroVideoVersion="1" c:MicroVideoOffset="{}" c:MicroVideoPresentationTimestampUs="731000""#,
            movie.len(),
        ),
        &movie,
        "",
    );
    let new = write_android(&strict(&old));
    let meta = xmp(&new);
    for field in param(clause, "clear").as_array().unwrap() {
        assert_eq!(meta.property(CAMERA, field.as_str().unwrap()), None);
    }
    assert_eq!(
        meta.property(CAMERA, "MotionPhotoPresentationTimestampUs"),
        Some("731000")
    );
    assert_eq!(strict(&new).motion_video_bytes().unwrap(), movie);
}

fn zte_serialization(clause: &Value) {
    let version = string(clause, "motion_photo_version");
    let movie = common::movie(1000, 1);
    for pts in [-1, 0, 384_000] {
        let original = [
            common::jpeg(&common::xmp(movie.len(), pts, "")),
            movie.clone(),
        ]
        .concat();
        let once = write_android(&strict(&original));
        let meta = xmp(&once);
        assert_eq!(meta.property(CAMERA, "MotionPhoto"), Some("1"));
        assert_eq!(meta.property(CAMERA, "MotionPhotoVersion"), Some(version));
        let time = pts.to_string();
        assert_eq!(
            meta.property(CAMERA, "MotionPhotoPresentationTimestampUs"),
            Some(time.as_str())
        );

        // Re-parse the written file: the movie payload must be the source movie
        // exactly, and the appended movie must appear once only.
        let parsed = strict(&once);
        assert_eq!(parsed.motion_video_bytes().unwrap(), movie);
        let range = parsed.motion_video().extents[0];
        assert_eq!(range.upper_bound as usize, once.len());
        assert_eq!(range.lower_bound as usize, once.len() - movie.len());
        assert_eq!(
            once.windows(movie.len())
                .filter(|window| *window == movie.as_slice())
                .count(),
            1,
            "writer must append exactly one movie"
        );
        // Exactly one motion directory item.
        let marker = b"Semantic=\"MotionPhoto\"".as_slice();
        assert_eq!(
            packet(parsed.still_bytes().unwrap())
                .windows(marker.len())
                .filter(|window| *window == marker)
                .count(),
            1,
            "writer must emit exactly one motion directory item"
        );
        assert_eq!(write_android(&strict(&once)), once);
    }
}
