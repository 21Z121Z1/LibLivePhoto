mod common;

use liblivephoto::*;
use std::{io::Cursor, path::PathBuf};

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn directory_xmp(gap_len: usize, aux_len: usize, video_len: usize) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" GCamera:MotionPhoto="1" GCamera:MotionPhotoVersion="1" GCamera:MotionPhotoPresentationTimestampUs="123000"><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0" Item:Padding="{gap_len}"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="GainMap" Item:Length="{aux_len}" Item:Padding="0"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="{video_len}" Item:Padding="0"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}

fn fill_gap(second_video: &[u8], total_len: usize) -> Vec<u8> {
    assert!(total_len >= second_video.len() + 32);
    let mut gap = Vec::with_capacity(total_len);
    gap.extend_from_slice(b"Image_UTC_Data\0synthetic-sef-header\0\0\0\0");
    gap.extend_from_slice(second_video);
    gap.resize(total_len, 0);
    gap
}

#[test]
fn strip_and_android_jpeg_do_not_retain_second_video_inside_declared_padding() {
    let video = common::movie(1000, 1);
    let second_video = common::movie(2000, 1);
    let aux = common::jpeg("<auxiliary-jpeg-payload>");

    for gap_extra in [64usize, 33 * 1024 * 1024] {
        let gap_len = second_video.len() + gap_extra;
        let gap = fill_gap(&second_video, gap_len);
        let xmp = directory_xmp(gap.len(), aux.len(), video.len());
        let input = [common::jpeg(&xmp), aux.clone(), gap, video.clone()].concat();
        let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible())
            .expect("compatible parse of JPEG with GainMap and padded SEF-like gap");

        // Snapshot strip: still metadata and auxiliary image survive; second video does not.
        let strip = photo.strip_to_still().unwrap();
        assert!(
            contains_subslice(&strip, &aux),
            "auxiliary item dropped from strip"
        );
        assert!(
            !contains_subslice(&strip, &second_video),
            "strip retained secondary video bytes inside XMP Item:Padding"
        );
        assert!(!contains_subslice(&strip, b"Image_UTC_Data"));
        assert!(
            MotionPhoto::parse(Input::SingleFile(&strip), ParseOptions::strict()).is_err(),
            "stripped still must no longer parse as a motion photo"
        );

        // Streaming strip uses info.xmp directly; must produce identical still bytes.
        let mut cursor = Cursor::new(&input);
        let probe = probe_reader(&mut cursor, ProbeOptions::compatible()).unwrap();
        assert!(probe.is_motion_photo);
        let mut stream =
            MotionPhotoStream::new(Cursor::new(&input), probe, StreamingLimits::default());
        let mut streamed_still = Vec::new();
        let copied = stream.strip_to_still_to(&mut streamed_still).unwrap();
        assert_eq!(copied, streamed_still.len() as u64);
        assert_eq!(
            streamed_still, strip,
            "streamed and snapshot strip must agree byte-for-byte"
        );

        // AndroidJpeg conversion: DropExplicitly and PreserveSidecars must not keep the
        // omitted gap content embedded in the main output.
        for unmapped in [
            UnmappedPolicy::DropExplicitly,
            UnmappedPolicy::PreserveSidecars,
        ] {
            let out = photo
                .plan(
                    TargetProfile::AndroidJpeg,
                    WritePolicy {
                        unmapped,
                        ..WritePolicy::default()
                    },
                )
                .execute()
                .unwrap();
            let main_still = &out
                .files
                .iter()
                .find(|f| f.role == ResourceRole::PrimaryStill && f.sidecar_for.is_none())
                .unwrap()
                .bytes;
            assert!(contains_subslice(main_still, &aux));
            assert!(
                !contains_subslice(main_still, &second_video),
                "AndroidJpeg target embedded secondary video under policy {unmapped:?}"
            );
            assert!(!contains_subslice(main_still, b"Image_UTC_Data"));
            let parsed_main =
                MotionPhoto::parse(Input::SingleFile(main_still), ParseOptions::strict())
                    .expect("main AndroidJpeg output remains a strict Motion Photo");
            assert_eq!(parsed_main.motion_video_bytes().unwrap(), &video[..]);
        }
    }
}

#[test]
fn execute_report_records_one_final_disposition_per_unmapped_resource() {
    let movie = common::movie(1000, 1);
    let tail = b"unknown-vendor-data".to_vec();
    let v = [movie, tail.clone()].concat();
    let input = [common::jpeg(&common::xmp(v.len(), 123_000, "")), v].concat();
    let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible()).unwrap();

    for (policy, expected, sidecar_expected) in [
        (UnmappedPolicy::DropExplicitly, Disposition::Dropped, false),
        (
            UnmappedPolicy::PreserveSidecars,
            Disposition::Preserved,
            true,
        ),
    ] {
        let plan = photo.plan(
            TargetProfile::AndroidJpeg,
            WritePolicy {
                unmapped: policy,
                ..WritePolicy::default()
            },
        );
        assert!(plan.can_execute(), "{policy:?}");
        let unmapped_ids: Vec<ResourceId> = plan
            .report()
            .resources
            .iter()
            .filter(|r| r.disposition == Disposition::Unmapped)
            .filter_map(|r| r.resource)
            .collect();
        assert!(!unmapped_ids.is_empty());

        let out = plan.execute().unwrap();
        for id in &unmapped_ids {
            let rows: Vec<_> = out
                .report
                .resources
                .iter()
                .filter(|r| r.resource == Some(*id))
                .collect();
            assert_eq!(rows.len(), 1, "duplicate report rows for {id:?}: {rows:?}");
            assert_eq!(rows[0].disposition, expected, "{policy:?} {id:?}");
        }
        let sidecars: Vec<_> = out
            .files
            .iter()
            .filter(|f| f.sidecar_for.is_some())
            .collect();
        assert_eq!(sidecars.len() == unmapped_ids.len(), sidecar_expected);
        for file in &sidecars {
            let id = file.sidecar_for.unwrap();
            let r = photo.resources().find(|r| r.id == id).unwrap();
            let mut expected_bytes = Vec::new();
            photo.extract(r, &mut expected_bytes).unwrap();
            assert_eq!(&file.bytes, &expected_bytes);
        }
    }
}

fn insert_small_orientation_exif(jpeg: &[u8]) -> Vec<u8> {
    let mut tiff = b"II*\0\x08\0\0\0".to_vec();
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&[0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0]);
    tiff.extend_from_slice(&[0; 4]);
    let exif = [b"Exif\0\0".as_slice(), tiff.as_slice()].concat();
    let segment = [
        vec![255, 225],
        ((exif.len() + 2) as u16).to_be_bytes().to_vec(),
        exif,
    ]
    .concat();
    let mut out = jpeg.to_vec();
    out.splice(2..2, segment);
    out
}

#[test]
fn apple_pair_rewrites_inline_fitting_jpeg_exif_under_reject_and_sidecars() {
    let movie = common::movie(1000, 1);
    let still =
        insert_small_orientation_exif(&common::jpeg(&common::xmp(movie.len(), 123_000, "")));
    let input = [still, movie].concat();
    let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::strict()).unwrap();
    let exif_id = photo
        .resources()
        .find(|r| r.vendor_role.as_deref() == Some("JPEG EXIF"))
        .expect("JPEG EXIF resource")
        .id;

    for unmapped in [UnmappedPolicy::Reject, UnmappedPolicy::PreserveSidecars] {
        let plan = photo.plan(
            TargetProfile::ApplePair,
            WritePolicy {
                pairing: PairingPolicy::Set("EXIF-TEST-1".into()),
                unmapped,
            },
        );
        assert!(
            plan.can_execute(),
            "policy {unmapped:?} blockers: {:?}",
            plan.compatibility().blockers
        );
        let plan_exif: Vec<_> = plan
            .report()
            .resources
            .iter()
            .filter(|r| r.resource == Some(exif_id))
            .collect();
        assert_eq!(plan_exif.len(), 1);
        assert_eq!(plan_exif[0].disposition, Disposition::Rewritten);

        let out = plan.execute().unwrap();
        assert!(
            out.files.iter().all(|f| f.sidecar_for != Some(exif_id)),
            "policy {unmapped:?} emitted a redundant EXIF sidecar for inline-rewritten EXIF"
        );
        let out_exif: Vec<_> = out
            .report
            .resources
            .iter()
            .filter(|r| r.resource == Some(exif_id))
            .collect();
        assert_eq!(out_exif.len(), 1);
        assert_eq!(out_exif[0].disposition, Disposition::Rewritten);
        let out_still = &out
            .files
            .iter()
            .find(|f| f.role == ResourceRole::PrimaryStill && f.sidecar_for.is_none())
            .unwrap()
            .bytes;
        let tiff = liblivephoto_format::jpeg_exif_tiff(out_still)
            .unwrap()
            .expect("Apple still has EXIF APP1");
        assert!(
            contains_subslice(&tiff, b"EXIF-TEST-1"),
            "Apple MakerNote identifier missing from rewritten EXIF"
        );
    }
}

fn fixture_root() -> PathBuf {
    std::env::var_os("LIBLIVEPHOTO_FIXTURE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/cache"))
}

#[test]
#[ignore = "requires the exact public fixture corpus; run scripts/fixtures.py first"]
fn real_samsung_autoplay_video_in_padding_removed_by_strip_and_drop() {
    let root = fixture_root();
    let source = std::fs::read(root.join("motion-photo/samsung/jpeg-ultrahdr-01.jpg")).unwrap();
    let photo = MotionPhoto::parse(Input::SingleFile(&source), ParseOptions::compatible()).unwrap();
    let extra_video = photo
        .resources()
        .find(|r| r.mime.starts_with("video/") && r.id != photo.motion_video().id)
        .expect("Samsung sample exposes a second SEF video resource");
    let mut extra_bytes = Vec::new();
    photo.extract(extra_video, &mut extra_bytes).unwrap();
    assert!(extra_bytes.len() > 400_000);

    let strip = photo.strip_to_still().unwrap();
    assert!(!contains_subslice(&strip, &extra_bytes));

    let mut reader = Cursor::new(&source);
    let probe = probe_reader(&mut reader, ProbeOptions::compatible()).unwrap();
    let mut stream =
        MotionPhotoStream::new(Cursor::new(&source), probe, StreamingLimits::default());
    let mut streamed = Vec::new();
    stream.strip_to_still_to(&mut streamed).unwrap();
    assert_eq!(streamed, strip);

    for policy in [
        UnmappedPolicy::DropExplicitly,
        UnmappedPolicy::PreserveSidecars,
    ] {
        let out = photo
            .plan(
                TargetProfile::AndroidJpeg,
                WritePolicy {
                    unmapped: policy,
                    ..WritePolicy::default()
                },
            )
            .execute()
            .unwrap();
        let main_still = &out
            .files
            .iter()
            .find(|f| f.role == ResourceRole::PrimaryStill && f.sidecar_for.is_none())
            .unwrap()
            .bytes;
        assert!(!contains_subslice(main_still, &extra_bytes), "{policy:?}");
        if policy == UnmappedPolicy::DropExplicitly {
            assert!(out
                .files
                .iter()
                .all(|f| f.sidecar_for != Some(extra_video.id)));
        } else {
            assert!(out
                .files
                .iter()
                .any(|f| f.sidecar_for == Some(extra_video.id)));
        }
    }
}

#[test]
fn item_padding_retains_zero_fill_but_excludes_nonzero_padding_payload() {
    let video = common::movie(900, 1);
    let gainmap = common::jpeg("<auxiliary-gainmap-jpeg>");

    // Genuine all-zero Item:Padding fill survives AndroidJpeg conversion unchanged.
    let zero_padding = 24usize;
    let zero_xmp = directory_xmp(zero_padding, gainmap.len(), video.len());
    let zero_input = [
        common::jpeg(&zero_xmp),
        gainmap.clone(),
        vec![0u8; zero_padding],
        video.clone(),
    ]
    .concat();
    let zero_photo = MotionPhoto::parse(Input::SingleFile(&zero_input), ParseOptions::strict())
        .expect("parse zero-padded JPEG");
    let zero_out = zero_photo
        .plan(TargetProfile::AndroidJpeg, WritePolicy::default())
        .execute()
        .unwrap();
    let zero_file = zero_out
        .files
        .iter()
        .find(|f| f.role == ResourceRole::PrimaryStill && f.sidecar_for.is_none())
        .unwrap()
        .bytes
        .clone();
    assert!(contains_subslice(&zero_file, b"Item:Padding=\"24\""));
    let zero_parsed = MotionPhoto::parse(Input::SingleFile(&zero_file), ParseOptions::strict())
        .expect("re-parse converted zero-padded file");
    assert_eq!(zero_parsed.motion_video_bytes().unwrap(), video);
    let zero_still = zero_parsed.still_bytes().unwrap();
    assert_eq!(
        &zero_still[zero_still.len() - zero_padding..],
        vec![0u8; zero_padding]
    );
    assert!(contains_subslice(zero_still, &gainmap));

    // Non-zero Item:Padding bytes (here an embedded second MP4 payload) must not be embedded in strip
    // or AndroidJpeg outputs, and the emitted XMP must not claim non-zero padding that is absent.
    let extra_payload = common::movie(420, 3);
    let dirty_gap = fill_gap(&extra_payload, 4096);
    let dirty_xmp = directory_xmp(dirty_gap.len(), gainmap.len(), video.len());
    let dirty_input = [
        common::jpeg(&dirty_xmp),
        gainmap.clone(),
        dirty_gap,
        video.clone(),
    ]
    .concat();
    let dirty_photo =
        MotionPhoto::parse(Input::SingleFile(&dirty_input), ParseOptions::compatible())
            .expect("parse dirty-padded JPEG");
    let stripped = dirty_photo.strip_to_still().unwrap();
    assert!(!contains_subslice(&stripped, &extra_payload));
    assert!(!contains_subslice(&stripped, b"Image_UTC_Data"));
    assert!(contains_subslice(&stripped, b"Item:Padding=\"0\""));
    assert!(contains_subslice(&stripped, &gainmap));

    let dirty_out = dirty_photo
        .plan(
            TargetProfile::AndroidJpeg,
            WritePolicy {
                unmapped: UnmappedPolicy::DropExplicitly,
                ..WritePolicy::default()
            },
        )
        .execute()
        .unwrap();
    for file in &dirty_out.files {
        if file.role == ResourceRole::PrimaryStill {
            assert!(!contains_subslice(&file.bytes, &extra_payload));
            assert!(contains_subslice(&file.bytes, b"Item:Padding=\"0\""));
        }
    }
}
