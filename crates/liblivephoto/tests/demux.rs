//! Demux and still-only extraction contracts.
mod common;
use liblivephoto::*;
use liblivephoto_format::jpeg_segments::jpeg_metadata_segments;

const ADOBE: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const GAINMAP: &[u8] = b"\xff\xd8\xff\xfe\x00\x0aGAINMAP!\xff\xd9";

fn app(marker: u8, payload: &[u8]) -> Vec<u8> {
    [
        &[0xff, marker],
        u16::try_from(payload.len() + 2)
            .unwrap()
            .to_be_bytes()
            .as_slice(),
        payload,
    ]
    .concat()
}

fn xmp_packet(jpeg: &[u8]) -> String {
    for segment in jpeg_metadata_segments(jpeg).unwrap() {
        if segment.marker != 0xe1 {
            continue;
        }
        let payload = &jpeg[segment.payload.clone()];
        if let Some(packet) = payload.strip_prefix(ADOBE) {
            return String::from_utf8(packet.to_vec()).unwrap();
        }
    }
    panic!("JPEG has no standard XMP packet");
}

fn assert_not_motion(still: &[u8], context: &str) {
    match MotionPhoto::parse(Input::SingleFile(still), ParseOptions::compatible()) {
        Err(MotionPhotoReadError::Unrecognized) => {}
        other => panic!("{context}: stripped still is still recognized: {other:?}"),
    }
}

/// Android Ultra HDR still with an appended gain map, an MPF directory that
/// references it, and a trailing Motion Photo movie.
fn synthetic_ultrahdr_android_jpeg(movie: &[u8], time_us: i64, declare_gainmap: bool) -> Vec<u8> {
    let gainmap_item = if declare_gainmap {
        format!(
            r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="GainMap" Item:Length="{}" Item:Padding="0"/></rdf:li>"#,
            GAINMAP.len()
        )
    } else {
        String::new()
    };
    let xmp_xml = common::xmp(movie.len(), time_us, &gainmap_item).replace(
        "Camera:MotionPhoto=\"1\"",
        "xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\" hdrgm:Version=\"1.0\" Camera:MotionPhoto=\"1\"",
    );
    let xmp_seg = app(0xe1, &[ADOBE, xmp_xml.as_bytes()].concat());
    let build_mpf = |primary_len: u32, gainmap_rel_offset: u32| {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"MM\0*\0\0\0\x08");
        tiff.extend_from_slice(&3_u16.to_be_bytes());
        tiff.extend_from_slice(&[0xb0, 0x00, 0, 7, 0, 0, 0, 4]);
        tiff.extend_from_slice(b"0100");
        tiff.extend_from_slice(&[0xb0, 0x01, 0, 4, 0, 0, 0, 1, 0, 0, 0, 2]);
        tiff.extend_from_slice(&[0xb0, 0x02, 0, 7, 0, 0, 0, 32, 0, 0, 0, 50]);
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        // Entry 0: primary image; offset zero, size is the absolute end.
        tiff.extend_from_slice(&0x0003_0000_u32.to_be_bytes());
        tiff.extend_from_slice(&primary_len.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        // Entry 1: gain map.
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        tiff.extend_from_slice(&(GAINMAP.len() as u32).to_be_bytes());
        tiff.extend_from_slice(&gainmap_rel_offset.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        app(0xe2, &[b"MPF\0".as_slice(), &tiff].concat())
    };
    let provisional_mpf = build_mpf(0, 0);
    let mpf_tiff_base = 2 + xmp_seg.len() + 4 + 4;
    let primary_len = 2 + xmp_seg.len() + provisional_mpf.len() + 2;
    let gainmap_rel_offset = (primary_len - mpf_tiff_base) as u32;
    let mpf_seg = build_mpf(primary_len as u32, gainmap_rel_offset);
    let still = [
        b"\xff\xd8".as_slice(),
        &xmp_seg,
        &mpf_seg,
        b"\xff\xd9",
        GAINMAP,
    ]
    .concat();
    [still.as_slice(), movie].concat()
}

/// Absolute byte ranges referenced by the MPF multi-picture directory.
fn mpf_images(jpeg: &[u8]) -> Vec<Vec<u8>> {
    let mut images = Vec::new();
    for segment in jpeg_metadata_segments(jpeg).unwrap() {
        if segment.marker != 0xe2 {
            continue;
        }
        let payload = &jpeg[segment.payload.clone()];
        let Some(tiff) = payload.strip_prefix(b"MPF\0") else {
            continue;
        };
        let tiff_start = segment.payload.start + 4;
        let le = match tiff.get(..4) {
            Some(b"II*\0") => true,
            Some(b"MM\0*") => false,
            _ => panic!("MPF TIFF header"),
        };
        let word = |offset: usize| {
            if le {
                u16::from_le_bytes([tiff[offset], tiff[offset + 1]])
            } else {
                u16::from_be_bytes([tiff[offset], tiff[offset + 1]])
            }
        };
        let dword = |offset: usize| {
            if le {
                u32::from_le_bytes(tiff[offset..offset + 4].try_into().unwrap())
            } else {
                u32::from_be_bytes(tiff[offset..offset + 4].try_into().unwrap())
            }
        };
        let ifd = dword(4) as usize;
        let count = word(ifd) as usize;
        for index in 0..count {
            let entry = ifd + 2 + index * 12;
            if word(entry) != 0xb002 {
                continue;
            }
            let length = dword(entry + 4) as usize;
            let start = dword(entry + 8) as usize;
            for mp in (start..start + length).step_by(16) {
                let size = dword(mp + 4) as usize;
                let offset = dword(mp + 8) as usize;
                let (begin, end) = if offset == 0 {
                    (0, size)
                } else {
                    (tiff_start + offset, tiff_start + offset + size)
                };
                images.push(jpeg[begin..end].to_vec());
            }
        }
    }
    images
}
#[test]
fn demo_motion_photo_demux_strips_motion_markers() {
    let bytes = include_bytes!("data/web/public/demo/motion-photo.jpg");
    let photo = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::compatible()).unwrap();
    let demuxed = photo.demux().unwrap();
    assert_eq!(demuxed.still_mime, "image/jpeg");
    assert_eq!(demuxed.video_mime.as_deref(), Some("video/mp4"));
    assert_eq!(
        demuxed.video.as_deref(),
        Some(photo.motion_video_bytes().unwrap())
    );
    assert_eq!(demuxed.presentation_time, photo.presentation_time());
    assert!(demuxed.presentation_time.is_some());

    let stripped = photo.strip_to_still().unwrap();
    assert_eq!(demuxed.still, stripped);
    // Idempotent: repeated extraction returns identical bytes.
    assert_eq!(stripped, photo.strip_to_still().unwrap());
    // The still is exactly one complete JPEG; the undeclared movie tail is gone.
    assert_eq!(
        liblivephoto_format::jpeg_image_end(&stripped, 0).unwrap(),
        stripped.len()
    );
    // The XMP rewrite may change the still length; the movie tail is removed.
    assert!(stripped.len() < bytes.len());
    assert_not_motion(&stripped, "demo JPEG");
    let xmp = xmp_packet(&stripped);
    assert!(!xmp.contains("MotionPhoto"), "{xmp}");
    assert!(!xmp.contains("MicroVideo"), "{xmp}");
    assert!(!xmp.contains("Container:Directory"), "{xmp}");
    assert!(xmp.contains("xmlns:GCamera=\"http://ns.google.com/photos/1.0/camera/\""));
}

#[test]
fn heif_and_avif_demux_strip_top_level_without_mpvd() {
    for (brand, target, mime) in [
        (*b"heic", TargetProfile::AndroidHeif, "image/heic"),
        (*b"avif", TargetProfile::AndroidAvif, "image/avif"),
    ] {
        let still = common::heif(&brand);
        let movie = common::movie(1000, 1);
        let composed = {
            let photo = MotionPhoto::parse(
                Input::Parts {
                    still: &still,
                    movie: &movie,
                    presentation: MediaTime::new(812_500, 1_000_000),
                },
                ParseOptions::strict(),
            )
            .unwrap();
            photo
                .plan(target, WritePolicy::default())
                .execute()
                .unwrap()
        };
        let bytes = composed.files[0].bytes.clone();
        assert_eq!(composed.files[0].mime, mime);
        let photo =
            MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::compatible()).unwrap();
        let demuxed = photo.demux().unwrap();
        assert_eq!(demuxed.still_mime, mime);
        assert_eq!(demuxed.video_mime.as_deref(), Some("video/mp4"));
        assert_eq!(demuxed.video.as_deref(), Some(movie.as_slice()));
        assert_eq!(demuxed.presentation_time, photo.presentation_time());
        assert_eq!(demuxed.still, photo.strip_to_still().unwrap());
        assert_eq!(&demuxed.still[8..12], &brand[..]);
        let scan = liblivephoto_format::isobmff::scan_top_level_boxes(&demuxed.still).unwrap();
        assert!(
            scan.boxes
                .iter()
                .all(|header| header.kind.as_bytes() != b"mpvd"),
            "{mime} still must not keep a top-level mpvd"
        );
        assert_not_motion(&demuxed.still, mime);
    }
}

#[test]
fn apple_pair_demux_returns_original_members() {
    let still = include_bytes!("data/web/public/demo/apple-still.jpg");
    let movie = include_bytes!("data/web/public/demo/apple-paired.mov");
    let photo =
        MotionPhoto::parse(Input::ApplePair { still, movie }, ParseOptions::strict()).unwrap();
    let demuxed = photo.demux().unwrap();
    assert_eq!(demuxed.still, still);
    assert_eq!(demuxed.still_mime, "image/jpeg");
    assert_eq!(demuxed.video.as_deref(), Some(&movie[..]));
    assert_eq!(demuxed.video_mime.as_deref(), Some("video/quicktime"));
    assert_eq!(demuxed.presentation_time, photo.presentation_time());
    assert_eq!(photo.strip_to_still().unwrap(), still);
    // The still member is already a plain JPEG, never a single-file motion asset.
    assert_not_motion(still, "apple still");
}
#[test]
fn gainmap_auxiliary_jpeg_keeps_encoded_image_and_mpf() {
    let movie = common::movie(1000, 1);
    let input = synthetic_ultrahdr_android_jpeg(&movie, 500_000, true);
    let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible()).unwrap();
    assert_eq!(photo.motion_video_bytes().unwrap(), movie.as_slice());
    let demuxed = photo.demux().unwrap();
    assert_eq!(demuxed.video.as_deref(), Some(movie.as_slice()));
    let stripped = demuxed.still.clone();
    assert_eq!(stripped, photo.strip_to_still().unwrap());
    // The gain map survives immediately after the still EOI; the movie does not.
    let eoi = liblivephoto_format::jpeg_image_end(&stripped, 0).unwrap();
    assert_eq!(stripped.len() - eoi, GAINMAP.len());
    assert_eq!(&stripped[eoi..], GAINMAP);
    // MPF stays parseable and still selects the original gain-map bytes.
    let images = mpf_images(&stripped);
    assert_eq!(images.len(), 2);
    assert!(images.iter().any(|image| image.as_slice() == GAINMAP));
    let primary = images
        .iter()
        .find(|image| image.as_slice() != GAINMAP)
        .unwrap();
    assert_eq!(
        liblivephoto_format::jpeg_image_end(primary, 0).unwrap(),
        primary.len()
    );
    let xmp = xmp_packet(&stripped);
    assert!(xmp.contains("Item:Semantic=\"GainMap\""), "{xmp}");
    assert!(!xmp.contains("MotionPhoto"), "{xmp}");
    assert!(!xmp.contains("MicroVideo"), "{xmp}");
    assert_not_motion(&stripped, "gain-map JPEG");
}

#[test]
fn samsung_sef_jpeg_uses_jpeg_strip_and_heif_reports_unsupported() {
    let movie = common::movie(1000, 1);
    let input = common::sef(&[(0x0a30, "MotionPhoto_Data", movie.clone())]);
    let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible()).unwrap();
    assert_eq!(photo.asset().dialect, VendorDialect::SamsungSef);
    let demuxed = photo.demux().unwrap();
    assert_eq!(demuxed.video.as_deref(), Some(movie.as_slice()));
    assert_eq!(demuxed.still_mime, "image/jpeg");
    assert_eq!(demuxed.still, photo.strip_to_still().unwrap());
    assert_not_motion(&demuxed.still, "Samsung SEF JPEG");

    // A HEIF SEF still cannot be separated safely: report an explicit error.
    let still = common::heif(b"heic");
    let movie = common::movie(1000, 1);
    let placeholder = [b"mpv3".to_vec(), vec![0; 8]].concat();
    let temporary = common::sef(&[(0x0a30, "MotionPhoto_Data", placeholder)]);
    let mut payload = temporary[4..].to_vec();
    let movie_start = still.len() + 8;
    let p = 8 + "MotionPhoto_Data".len();
    payload[p + 4..p + 8].copy_from_slice(&(movie_start as u32).to_be_bytes());
    payload[p + 8..p + 12].copy_from_slice(&(movie.len() as u32).to_be_bytes());
    let sefd = common::boxed(b"sefd", &payload);
    let mpvd = common::boxed(b"mpvd", &movie);
    let input = [still, mpvd, sefd].concat();
    let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible()).unwrap();
    assert_eq!(photo.asset().dialect, VendorDialect::SamsungSef);
    match photo.strip_to_still() {
        Err(MotionPhotoReadError::UnsupportedLayout(reason)) => {
            assert_eq!(reason, "Samsung SEF strip");
        }
        other => panic!("HEIF SEF strip must be explicitly unsupported: {other:?}"),
    }
}

#[test]
fn truncated_and_static_inputs_fail_without_panicking() {
    let demo = include_bytes!("data/web/public/demo/motion-photo.jpg");
    // The declared directory no longer matches the truncated movie.
    let truncated = &demo[..demo.len() - 1_000];
    let error = MotionPhoto::parse(Input::SingleFile(truncated), ParseOptions::compatible())
        .expect_err("truncated motion photo must not parse");
    assert!(!error.to_string().is_empty());
    // The still container is truncated inside its XMP segment.
    let cut = &demo[..500];
    assert!(MotionPhoto::parse(Input::SingleFile(cut), ParseOptions::compatible()).is_err());
    // A plain static JPEG is not a motion asset.
    let still = include_bytes!("data/web/public/demo/cover.jpg");
    assert!(matches!(
        MotionPhoto::parse(Input::SingleFile(still), ParseOptions::compatible()),
        Err(MotionPhotoReadError::Unrecognized)
    ));
    // A caller-declared pair has no validated single-file strip contract.
    let movie = common::movie(1000, 1);
    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &still[..],
            movie: &movie,
            presentation: MediaTime::new(1, 1_000),
        },
        ParseOptions::strict(),
    )
    .unwrap();
    assert!(matches!(
        photo.demux(),
        Err(MotionPhotoReadError::UnsupportedLayout(_))
    ));
    assert!(matches!(
        photo.strip_to_still(),
        Err(MotionPhotoReadError::UnsupportedLayout(_))
    ));
}

#[test]
fn mpf_only_gainmap_reference_is_preserved() {
    let movie = common::movie(1000, 1);
    // The XMP directory omits the gain map; only MPF references it.
    let input = synthetic_ultrahdr_android_jpeg(&movie, 500_000, false);
    let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible()).unwrap();
    assert_eq!(photo.motion_video_bytes().unwrap(), movie.as_slice());
    let demuxed = photo.demux().unwrap();
    assert_eq!(demuxed.video.as_deref(), Some(movie.as_slice()));
    let stripped = &demuxed.still;
    let eoi = liblivephoto_format::jpeg_image_end(stripped, 0).unwrap();
    // The MPF-referenced gain map survives although the directory omits it.
    assert_eq!(&stripped[eoi..], GAINMAP);
    let images = mpf_images(stripped);
    assert!(images.iter().any(|image| image.as_slice() == GAINMAP));
    assert!(!xmp_packet(stripped).contains("MotionPhoto"));
    assert_not_motion(stripped, "MPF-only gain-map JPEG");
}

#[test]
fn undeclared_vendor_trailer_is_truncated() {
    let movie = common::movie(1000, 1);
    let mut input = common::jpeg(&common::xmp(movie.len(), 812_500, ""));
    let eoi = liblivephoto_format::jpeg_image_end(&input, 0).unwrap();
    // OPPO-style vendor records between the still encoding and the movie:
    // neither declared by the XMP directory nor referenced by MPF.
    input.extend_from_slice(b"LPEXlpexLivePhotoExtension {\"version\":2}\0");
    let still_length = input.len();
    input.extend_from_slice(&movie);
    let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible()).unwrap();
    assert_eq!(photo.still_bytes().unwrap().len(), still_length);
    let demuxed = photo.demux().unwrap();
    assert_eq!(demuxed.video.as_deref(), Some(movie.as_slice()));
    assert!(demuxed.still.len() < still_length);
    assert_eq!(
        liblivephoto_format::jpeg_image_end(&demuxed.still, 0).unwrap(),
        demuxed.still.len()
    );
    assert!(!demuxed
        .still
        .windows(b"LPEX".len())
        .any(|window| window == b"LPEX"));
    assert!(!xmp_packet(&demuxed.still).contains("MotionPhoto"));
    assert_not_motion(&demuxed.still, "vendor trailer JPEG");
    assert!(eoi < still_length);
}

/// Primary coded item payload and EXIF item payload of the only top-level meta.
fn heif_payloads(bytes: &[u8]) -> (Vec<u8>, Option<Vec<u8>>) {
    use liblivephoto_format::exif::read_item_payload;
    use liblivephoto_format::isobmff::{parse_boxes, parse_meta_box};
    let top = parse_boxes(bytes, 0..bytes.len()).unwrap();
    let meta = top
        .iter()
        .find(|header| header.kind.as_bytes() == b"meta")
        .unwrap();
    let parsed = parse_meta_box(bytes, meta).unwrap();
    let payload = |item_id| {
        let entry = parsed
            .iloc
            .entries
            .iter()
            .find(|entry| entry.item_id == item_id)
            .unwrap();
        read_item_payload(bytes, entry, parsed.idat.as_ref()).unwrap()
    };
    let exif = parsed
        .iinf
        .entries
        .iter()
        .find(|item| item.item_type.map(|kind| *kind.as_bytes()) == Some(*b"Exif"))
        .map(|item| payload(item.item_id));
    (payload(parsed.primary_item_id), exif)
}

#[test]
fn real_heic_still_demux_keeps_coded_items_and_exif() {
    let still = include_bytes!("data/web/public/acceptance/still.heic");
    let movie = include_bytes!("data/web/public/demo/motion.mp4");
    let composed = {
        let photo = MotionPhoto::parse(
            Input::Parts {
                still,
                movie,
                presentation: MediaTime::new(13, 16),
            },
            ParseOptions::strict(),
        )
        .unwrap();
        photo
            .plan(TargetProfile::AndroidHeif, WritePolicy::default())
            .execute()
            .unwrap()
    };
    let bytes = composed.files[0].bytes.clone();
    let photo = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::compatible()).unwrap();
    let before = heif_payloads(photo.still_bytes().unwrap());
    let demuxed = photo.demux().unwrap();
    assert_eq!(demuxed.video.as_deref(), Some(&movie[..]));
    assert_eq!(&demuxed.still[8..12], b"heic");
    let after = heif_payloads(&demuxed.still);
    assert_eq!(before.0, after.0, "primary coded item bytes");
    assert_eq!(before.1, after.1, "EXIF item bytes");
    let scan = liblivephoto_format::isobmff::scan_top_level_boxes(&demuxed.still).unwrap();
    assert!(scan
        .boxes
        .iter()
        .all(|header| header.kind.as_bytes() != b"mpvd"));
    assert_not_motion(&demuxed.still, "real HEIC still");
    assert_eq!(demuxed.still, photo.strip_to_still().unwrap());
}
