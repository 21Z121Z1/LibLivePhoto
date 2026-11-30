#![cfg(feature = "experimental-vendors")]

use liblivephoto::experimental_oplus::{
    merge_olive_tagflag, parse_oplus_tagflags, write_oplus_jpeg, OplusJpegOptions,
    OplusUserCommentPolicy, OPLUS_TAGFLAG_ISO_ULTRA_HDR, OPLUS_TAGFLAG_OLIVE,
};
use liblivephoto::{
    AssociatedResource, Input, MediaTime, MotionPhoto, ParseOptions, ResourceRole, UnmappedPolicy,
};

mod common;

fn minimal_jpeg() -> Vec<u8> {
    vec![0xff, 0xd8, 0xff, 0xd9]
}

fn quicktime_movie() -> Vec<u8> {
    let mut mov = common::movie(1000, 1);
    mov[8..12].copy_from_slice(b"qt  ");
    mov
}

type MpfSummary = (usize, Vec<(u32, u32)>);

fn app_segment_order_and_mpf(jpeg: &[u8]) -> (Vec<&'static str>, Option<MpfSummary>) {
    let mut order = Vec::new();
    let mut mpf_info = None;
    let mut pos = 2usize;
    while pos < jpeg.len() && jpeg[pos] == 0xff {
        while pos < jpeg.len() && jpeg[pos] == 0xff {
            pos += 1;
        }
        let marker = jpeg[pos];
        pos += 1;
        if marker == 0xda || marker == 0xd9 {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let len = u16::from_be_bytes([jpeg[pos], jpeg[pos + 1]]) as usize;
        let payload = &jpeg[pos + 2..pos + len];
        if marker == 0xe1 && payload.starts_with(b"Exif\0\0") {
            order.push("Exif");
        } else if marker == 0xe1 && payload.starts_with(b"http://ns.adobe.com/xap/1.0/\0") {
            order.push("XMP");
        } else if marker == 0xe2 && payload.starts_with(b"MPF\0") {
            order.push("MPF");
            let tiff_start = pos + 2 + 4;
            let tiff = &payload[4..];
            let le = &tiff[..2] == b"II";
            let r16 = |o: usize| {
                if le {
                    u16::from_le_bytes([tiff[o], tiff[o + 1]])
                } else {
                    u16::from_be_bytes([tiff[o], tiff[o + 1]])
                }
            };
            let r32 = |o: usize| {
                if le {
                    u32::from_le_bytes([tiff[o], tiff[o + 1], tiff[o + 2], tiff[o + 3]])
                } else {
                    u32::from_be_bytes([tiff[o], tiff[o + 1], tiff[o + 2], tiff[o + 3]])
                }
            };
            let ifd = r32(4) as usize;
            let cnt = r16(ifd) as usize;
            let mut entries = Vec::new();
            for i in 0..cnt {
                let e = ifd + 2 + i * 12;
                if r16(e) == 0xb002 {
                    let byte_len = r32(e + 4) as usize;
                    let off = r32(e + 8) as usize;
                    for mp in (off..off + byte_len).step_by(16) {
                        entries.push((r32(mp + 4), r32(mp + 8)));
                    }
                }
            }
            mpf_info = Some((tiff_start, entries));
        }
        pos += len;
    }
    (order, mpf_info)
}

fn build_mpf_app2(primary_size: u32, secondary: Option<(u32, u32)>) -> Vec<u8> {
    let entries_count: u32 = if secondary.is_some() { 2 } else { 1 };
    let entry_bytes = entries_count * 16;
    let tiff_len = 8 + 2 + 3 * 12 + 4 + entry_bytes as usize;
    let seg_len = 2 + 4 + tiff_len;
    let mut out = Vec::with_capacity(seg_len + 2);
    out.extend_from_slice(&[0xff, 0xe2]);
    out.extend_from_slice(&(seg_len as u16).to_be_bytes());
    out.extend_from_slice(b"MPF\0");
    out.extend_from_slice(b"MM\0*");
    out.extend_from_slice(&8u32.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&0xb000u16.to_be_bytes());
    out.extend_from_slice(&7u16.to_be_bytes());
    out.extend_from_slice(&4u32.to_be_bytes());
    out.extend_from_slice(b"0100");
    out.extend_from_slice(&0xb001u16.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&entries_count.to_be_bytes());
    out.extend_from_slice(&0xb002u16.to_be_bytes());
    out.extend_from_slice(&7u16.to_be_bytes());
    out.extend_from_slice(&entry_bytes.to_be_bytes());
    out.extend_from_slice(&50u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0x0003_0000u32.to_be_bytes());
    out.extend_from_slice(&primary_size.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    if let Some((sec_size, sec_offset)) = secondary {
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&sec_size.to_be_bytes());
        out.extend_from_slice(&sec_offset.to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
    }
    out
}

fn build_xmp_app1(xml: &str) -> Vec<u8> {
    let mut payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    payload.extend_from_slice(xml.as_bytes());
    let mut out = vec![0xff, 0xe1];
    out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&payload);
    out
}

fn build_exif_app1_with_user_comment(uc: &[u8]) -> Vec<u8> {
    let tiff = liblivephoto_format::replace_exif_user_comment(None, uc).unwrap();
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend_from_slice(&tiff);
    let mut out = vec![0xff, 0xe1];
    out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&payload);
    out
}

#[test]
fn oplus_tagflag_parse_and_merge_preserves_hdr_bits_and_formatting() {
    // Real Find X9 Ultra static UltraHDR mask (bit 23 = 0):
    let raw_static = b"ASCII\0\0\0oplus_8727363634";
    let parsed = parse_oplus_tagflags(raw_static).unwrap();
    assert!(parsed.has_exif_ascii_header);
    assert_eq!(parsed.prefix, "oplus_");
    assert_eq!(parsed.flags, 8_727_363_634);
    assert!(!parsed.has_olive_flag());
    assert_ne!(parsed.flags & OPLUS_TAGFLAG_ISO_ULTRA_HDR, 0);

    let merged = merge_olive_tagflag(Some(raw_static));
    let reparsed = parse_oplus_tagflags(&merged).unwrap();
    assert_eq!(reparsed.flags, 8_727_363_634 | OPLUS_TAGFLAG_OLIVE);
    assert!(reparsed.has_olive_flag());
    assert_ne!(reparsed.flags & OPLUS_TAGFLAG_ISO_ULTRA_HDR, 0);
    assert_eq!(merged, b"ASCII\0\0\0oplus_8735752242");

    // Existing OLive mask stays unchanged:
    let raw_live = b"ASCII\0\0\0oplus_11534368";
    assert_eq!(merge_olive_tagflag(Some(raw_live)), raw_live);

    // Bare NUL-terminated ASCII without EXIF 8-byte header:
    let bare = b"oplus_8388608\0";
    let bare_parsed = parse_oplus_tagflags(bare).unwrap();
    assert!(!bare_parsed.has_exif_ascii_header);
    assert!(bare_parsed.has_olive_flag());
    assert_eq!(merge_olive_tagflag(Some(bare)), bare);

    // Zero-padded Oplus_ prefix preserves width and prefix:
    let padded = b"ASCII\0\0\0Oplus_0000000001";
    assert_eq!(
        merge_olive_tagflag(Some(padded)),
        b"ASCII\0\0\0Oplus_0008388609"
    );

    // Absent UserComment yields standard EXIF ASCII\0\0\0oplus_8388608:
    assert_eq!(merge_olive_tagflag(None), b"ASCII\0\0\0oplus_8388608");
}

#[test]
fn write_oplus_jpeg_synthesizes_mpf_user_comment_and_opcamera_xmp() {
    let still = minimal_jpeg();
    let movie = common::movie(1000, 1);
    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &still,
            movie: &movie,
            presentation: Some(MediaTime {
                value: 1_469_600,
                timescale: 1_000_000,
            }),
        },
        ParseOptions::strict(),
    )
    .unwrap();

    let result = write_oplus_jpeg(&photo, &OplusJpegOptions::default(), UnmappedPolicy::Reject)
        .expect("write_oplus_jpeg should succeed");
    assert_eq!(result.files.len(), 1);
    let out = &result.files[0].bytes;

    let reparsed = MotionPhoto::parse(Input::SingleFile(out), ParseOptions::strict()).unwrap();
    assert_eq!(reparsed.motion_video_bytes().unwrap(), movie.as_slice());
    assert_eq!(
        reparsed.presentation_time(),
        Some(MediaTime {
            value: 1_469_600,
            timescale: 1_000_000,
        })
    );

    let still_out = reparsed.still_bytes().unwrap();
    let (order, mpf) = app_segment_order_and_mpf(still_out);
    assert_eq!(order, vec!["Exif", "XMP", "MPF"]);
    let (_, entries) = mpf.expect("default MPF should be synthesized");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].0 as usize, still_out.len());
    assert_eq!(entries[0].1, 0);

    let tiff = liblivephoto_format::jpeg_exif_tiff(still_out)
        .unwrap()
        .expect("EXIF should exist");
    let uc = liblivephoto_format::exif_user_comment(&tiff)
        .unwrap()
        .expect("UserComment should exist");
    assert_eq!(uc, b"ASCII\0\0\0oplus_8388608");

    let xmp = String::from_utf8_lossy(still_out);
    assert!(xmp.contains("xmlns:OpCamera=\"http://ns.oplus.com/photos/1.0/camera/\""));
    assert!(xmp.contains("OpCamera:OLivePhotoVersion=\"2\""));
    assert!(xmp.contains("OpCamera:MotionPhotoOwner=\"oplus\""));
    assert!(xmp.contains("OpCamera:MotionPhotoPrimaryPresentationTimestampUs=\"1469600\""));
    assert!(xmp.contains(&format!("OpCamera:VideoLength=\"{}\"", movie.len())));
}

#[test]
fn write_oplus_jpeg_reorders_mpf_before_xmp_and_preserves_ultrahdr_gainmap_and_bits() {
    let gainmap = minimal_jpeg();
    let body_tail = minimal_jpeg()[2..].to_vec();
    let exif_seg = build_exif_app1_with_user_comment(b"ASCII\0\0\0oplus_8727363634");
    let xmp_xml = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\" xmlns:Container=\"http://ns.google.com/photos/1.0/container/\" xmlns:Item=\"http://ns.google.com/photos/1.0/container/item/\" hdrgm:Version=\"1.0\"><hdrgm:GainMapMin>0</hdrgm:GainMapMin><Container:Directory><rdf:Seq><rdf:li rdf:parseType=\"Resource\"><Container:Item Item:Semantic=\"Primary\" Item:Mime=\"image/jpeg\"/></rdf:li><rdf:li rdf:parseType=\"Resource\"><Container:Item Item:Semantic=\"GainMap\" Item:Mime=\"image/jpeg\" Item:Length=\"{}\"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>",
        gainmap.len()
    );
    let xmp_seg = build_xmp_app1(&xmp_xml);

    // Deliberately put MPF before XMP and EXIF to exercise marker reordering.
    let mpf_placeholder = build_mpf_app2(0, Some((gainmap.len() as u32, 0)));
    let mpf_tiff_start = 2 + 2 + 2 + 4;
    let primary_size = 2 + exif_seg.len() + mpf_placeholder.len() + xmp_seg.len() + body_tail.len();
    let sec_offset = (primary_size - mpf_tiff_start) as u32;
    let mpf_seg = build_mpf_app2(
        primary_size as u32,
        Some((gainmap.len() as u32, sec_offset)),
    );

    let mut ultrahdr_still = vec![0xff, 0xd8];
    ultrahdr_still.extend_from_slice(&mpf_seg);
    ultrahdr_still.extend_from_slice(&xmp_seg);
    ultrahdr_still.extend_from_slice(&exif_seg);
    ultrahdr_still.extend_from_slice(&body_tail);
    ultrahdr_still.extend_from_slice(&gainmap);

    let (before_order, _) = app_segment_order_and_mpf(&ultrahdr_still);
    assert_eq!(before_order, vec!["MPF", "XMP", "Exif"]);

    let movie = quicktime_movie();
    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &ultrahdr_still,
            movie: &movie,
            presentation: Some(MediaTime {
                value: 500_000,
                timescale: 1_000_000,
            }),
        },
        ParseOptions::strict(),
    )
    .unwrap();

    let result = write_oplus_jpeg(&photo, &OplusJpegOptions::default(), UnmappedPolicy::Reject)
        .expect("UltraHDR OPlus write should succeed");
    let out = &result.files[0].bytes;
    let reparsed = MotionPhoto::parse(Input::SingleFile(out), ParseOptions::strict()).unwrap();
    let still_out = reparsed.still_bytes().unwrap();

    // Verify segment order was normalized to Exif -> XMP -> MPF.
    let (after_order, mpf) = app_segment_order_and_mpf(still_out);
    assert_eq!(after_order, vec!["Exif", "XMP", "MPF"]);

    // Verify GainMap MPF entry points exactly at the embedded GainMap JPEG SOI.
    let (tiff_start, entries) = mpf.unwrap();
    assert_eq!(entries.len(), 2);
    let gm_abs = tiff_start + entries[1].1 as usize;
    let gm_len = entries[1].0 as usize;
    assert_eq!(entries[0].0 as usize, gm_abs);
    assert_eq!(&still_out[gm_abs..gm_abs + gm_len], gainmap.as_slice());
    let gm = reparsed
        .resources()
        .find(|r| r.vendor_role.as_deref() == Some("GainMap"))
        .expect("retained GainMap directory item");
    let mut extracted = Vec::new();
    reparsed.extract(gm, &mut extracted).unwrap();
    assert_eq!(extracted, gainmap);

    // Verify hdrgm:Version="1.0" is preserved alongside OpCamera:* and video/quicktime.
    let xmp_text = String::from_utf8_lossy(still_out);
    assert!(xmp_text.contains("hdrgm:Version=\"1.0\""));
    assert!(xmp_text.contains("<hdrgm:GainMapMin>0</hdrgm:GainMapMin>"));
    assert!(xmp_text.contains("Item:Mime=\"video/quicktime\""));
    assert!(xmp_text.contains("OpCamera:OLivePhotoVersion=\"2\""));

    // Verify UserComment merged bit 23 without losing existing ProXDR/HDR bits.
    let tiff = liblivephoto_format::jpeg_exif_tiff(still_out)
        .unwrap()
        .unwrap();
    let uc = liblivephoto_format::exif_user_comment(&tiff)
        .unwrap()
        .unwrap();
    assert_eq!(uc, b"ASCII\0\0\0oplus_8735752242");
    let repeated = write_oplus_jpeg(
        &reparsed,
        &OplusJpegOptions::default(),
        UnmappedPolicy::Reject,
    )
    .unwrap();
    assert_eq!(repeated.files[0].bytes, *out);
}

#[test]
fn write_oplus_jpeg_respects_user_comment_and_unmapped_policies() {
    let still = minimal_jpeg();
    let movie = common::movie(1000, 1);
    let aux = AssociatedResource {
        role: ResourceRole::VendorAuxiliaryVideo,
        mime: "application/octet-stream".into(),
        data: b"sidecar-payload".as_slice(),
        vendor_role: Some("CustomAux".into()),
        relationship: None,
    };
    let photo = MotionPhoto::parse_resources(
        &still,
        &movie,
        Some(MediaTime {
            value: 0,
            timescale: 1_000_000,
        }),
        &[aux],
        ParseOptions::strict(),
    )
    .unwrap();

    let opts = OplusJpegOptions {
        user_comment: OplusUserCommentPolicy::Skip,
        motion_photo_owner: Some("custom_app".into()),
        video_start_us: Some(100_000),
        video_end_us: Some(2_900_000),
        ..OplusJpegOptions::default()
    };

    // Reject blocks independent auxiliary resource.
    assert!(write_oplus_jpeg(&photo, &opts, UnmappedPolicy::Reject).is_err());

    // PreserveSidecars emits main JPEG + sidecar and skips EXIF UserComment.
    let out = write_oplus_jpeg(&photo, &opts, UnmappedPolicy::PreserveSidecars).unwrap();
    assert_eq!(out.files.len(), 2);
    assert_eq!(out.files[1].bytes, b"sidecar-payload");
    assert_eq!(
        liblivephoto_format::jpeg_exif_tiff(&out.files[0].bytes).unwrap(),
        None
    );
    let xmp_text = String::from_utf8_lossy(&out.files[0].bytes);
    assert!(xmp_text.contains("OpCamera:MotionPhotoOwner=\"custom_app\""));
    assert!(xmp_text.contains("OpCamera:MotionPhotoVideoStart=\"100000\""));
    assert!(xmp_text.contains("OpCamera:MotionPhotoVideoEnd=\"2900000\""));
}

#[test]
fn oplus_edits_follow_the_movie() {
    let movie = common::movie(1000, 1);
    let still = minimal_jpeg();
    let time = MediaTime::new(900_000, 1_000_000);
    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &still,
            movie: &movie,
            presentation: time,
        },
        ParseOptions::strict(),
    )
    .unwrap();
    let options = OplusJpegOptions {
        video_start_us: Some(100_000),
        video_end_us: Some(1_900_000),
        motion_photo_sound_enable: Some(false),
        ..Default::default()
    };
    let out = write_oplus_jpeg(&photo, &options, UnmappedPolicy::Reject).unwrap();
    let bytes = &out.files[0].bytes;
    let parsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict()).unwrap();
    let same_movie =
        write_oplus_jpeg(&parsed, &Default::default(), UnmappedPolicy::Reject).unwrap();
    assert_eq!(same_movie.files[0].bytes, *bytes);

    let replacement = common::movie(2000, 1);
    let parts = MotionPhoto::parse(
        Input::Parts {
            still: bytes,
            movie: &replacement,
            presentation: time,
        },
        ParseOptions::strict(),
    )
    .unwrap();
    let replaced = write_oplus_jpeg(&parts, &Default::default(), UnmappedPolicy::Reject).unwrap();
    let reparsed = MotionPhoto::parse(
        Input::SingleFile(&replaced.files[0].bytes),
        ParseOptions::strict(),
    )
    .unwrap();
    assert_eq!(reparsed.motion_video_bytes().unwrap(), replacement);
    let jpeg = reparsed.still_bytes().unwrap();
    assert!(!jpeg.windows(4).any(|w| w == b"ftyp"));
    let xmp = String::from_utf8_lossy(jpeg);
    assert!(!xmp.contains("OpCamera:MotionPhotoVideoStart"));
    assert!(!xmp.contains("OpCamera:MotionPhotoVideoEnd"));
    assert!(!xmp.contains("OpCamera:MotionPhotoSoundEnable"));
}
