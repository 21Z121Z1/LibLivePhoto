//! End-to-end tests for the unified vendor TargetProfile routing (M3).
use liblivephoto::{
    Input, MotionPhoto, PairingPolicy, ParseOptions, TargetProfile, UnmappedPolicy, WritePolicy,
};

const DEMO: &[u8] = include_bytes!("data/web/public/demo/motion-photo.jpg");

fn demo_photo() -> MotionPhoto<'static> {
    MotionPhoto::parse(Input::SingleFile(DEMO), ParseOptions::compatible()).unwrap()
}

fn policy() -> WritePolicy {
    WritePolicy {
        unmapped: UnmappedPolicy::Reject,
        pairing: PairingPolicy::Preserve,
    }
}

fn canonical(photo: &MotionPhoto<'_>) {
    assert!(
        photo
            .layout_invariants()
            .unwrap()
            .is_canonical_single_file(),
        "{:?}",
        photo.layout_invariants().unwrap()
    );
}

#[test]
fn oplus_target_executes_with_olive_metadata_and_mpf() {
    let source = demo_photo();
    let plan = source.plan(TargetProfile::OplusJpeg, policy());
    assert!(plan.can_execute(), "{:?}", plan.compatibility().blockers);
    let output = plan.execute().unwrap();
    assert_eq!(output.files.len(), 1);
    let bytes = &output.files[0].bytes;
    let parsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict()).unwrap();
    canonical(&parsed);
    assert_eq!(
        parsed.motion_video_bytes().unwrap(),
        source.motion_video_bytes().unwrap()
    );
    let xmp = parsed.xmp_bytes().unwrap().unwrap().to_vec();
    let text = String::from_utf8_lossy(&xmp);
    assert!(text.contains("OpCamera:OLivePhotoVersion=\"2\""), "{text}");
    assert!(text.contains("OpCamera:VideoLength="), "{text}");
    assert!(
        text.contains("OpCamera:MotionPhotoOwner=\"oplus\""),
        "{text}"
    );
    assert!(!text.contains("MicroVideo"), "{text}");
    assert!(
        bytes.windows(4).any(|w| w == b"MPF\0"),
        "MPF segment missing"
    );
    assert!(output
        .report
        .evidence
        .contains(&liblivephoto::PreservationEvidence::VideoContainerBytesEqual));
}

#[test]
fn vivo_single_target_round_trips_strictly_and_with_the_probe() {
    let source = demo_photo();
    let plan = source.plan(TargetProfile::VivoJpeg, policy());
    assert!(plan.can_execute(), "{:?}", plan.compatibility().blockers);
    let output = plan.execute().unwrap();
    let bytes = &output.files[0].bytes;
    let parsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict()).unwrap();
    canonical(&parsed);
    let xmp = parsed.xmp_bytes().unwrap().unwrap().to_vec();
    let text = String::from_utf8_lossy(&xmp);
    assert!(text.contains("VCamera:VMotionPhotoVersion="), "{text}");
    assert!(text.contains("VCamera:VMediaKitVersion="), "{text}");
    assert!(!text.contains("MicroVideo"), "{text}");
    let probe = liblivephoto::probe_reader(
        &mut std::io::Cursor::new(bytes),
        liblivephoto::ProbeOptions::compatible(),
    )
    .unwrap();
    assert!(probe.is_motion_photo, "{probe:?}");
    assert_eq!(probe.video_range.unwrap().upper_bound, bytes.len() as u64);
    assert_eq!(
        liblivephoto::apple::media_payloads(parsed.motion_video_bytes().unwrap()).unwrap(),
        liblivephoto::apple::media_payloads(source.motion_video_bytes().unwrap()).unwrap()
    );
}

#[test]
fn vivo_pair_target_needs_a_pair_id_and_round_trips() {
    let source = demo_photo();
    let identifier = "motionphoto00010001000000000";
    let plan = source.plan(
        TargetProfile::VivoPair,
        WritePolicy {
            unmapped: UnmappedPolicy::Reject,
            pairing: PairingPolicy::Set(identifier.into()),
        },
    );
    assert!(plan.can_execute(), "{:?}", plan.compatibility().blockers);
    let output = plan.execute().unwrap();
    let still = output
        .files
        .iter()
        .find(|f| f.mime == "image/jpeg")
        .unwrap()
        .bytes
        .clone();
    let movie = output
        .files
        .iter()
        .find(|f| f.mime == "video/mp4")
        .unwrap()
        .bytes
        .clone();
    let pair = liblivephoto::vivo_writer::parse_vivo_pair(&still, &movie, None).unwrap();
    assert_eq!(pair.identifier.as_bytes(), identifier.as_bytes());
    assert!(!still.windows(10).any(|w| w == b"MicroVideo"));

    let blocked = source.plan(TargetProfile::VivoPair, policy());
    assert!(!blocked.can_execute(), "vivo pair must require a pair id");
}

#[test]
fn xiaomi_target_writes_a_nonnegative_timestamp_and_passes_the_gallery_predicate() {
    let source = demo_photo();
    let plan = source.plan(TargetProfile::XiaomiJpeg, policy());
    assert!(plan.can_execute(), "{:?}", plan.compatibility().blockers);
    let output = plan.execute().unwrap();
    let bytes = &output.files[0].bytes;
    let parsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict()).unwrap();
    canonical(&parsed);
    assert_eq!(parsed.presentation_time(), source.presentation_time());
    assert!(liblivephoto::xiaomi_legacy_gallery_jpeg_probe(bytes).unwrap());
    let xmp = parsed.xmp_bytes().unwrap().unwrap().to_vec();
    let text = String::from_utf8_lossy(&xmp);
    assert!(!text.contains("MicroVideo"), "{text}");
    assert!(!text.contains("TimestampUs=\"-1\""), "{text}");
}

#[test]
fn non_jpeg_still_blocks_vendor_jpeg_targets_as_transcode_required() {
    let still = include_bytes!("data/web/public/acceptance/still.heic");
    let movie = include_bytes!("data/web/public/demo/motion.mp4");
    let heic = MotionPhoto::parse(
        Input::Parts {
            still,
            movie,
            presentation: None,
        },
        ParseOptions::compatible(),
    )
    .unwrap();
    for target in [
        TargetProfile::OplusJpeg,
        TargetProfile::VivoJpeg,
        TargetProfile::XiaomiJpeg,
    ] {
        let plan = heic.plan(target, policy());
        assert!(!plan.can_execute(), "{target:?}");
        let text = format!("{:?}", plan.report().resources);
        assert!(text.contains("TranscodeRequired"), "{target:?}: {text}");
    }
}

#[test]
fn recommended_targets_cover_the_vendor_matrix() {
    assert_eq!(
        TargetProfile::recommended_for_manufacturer("OPPO", "image/jpeg"),
        TargetProfile::OplusJpeg
    );
    assert_eq!(
        TargetProfile::recommended_for_manufacturer("vivo", "image/jpeg"),
        TargetProfile::VivoJpeg
    );
    assert_eq!(
        TargetProfile::recommended_for_manufacturer("Xiaomi", "image/jpeg"),
        TargetProfile::XiaomiJpeg
    );
    assert_eq!(
        TargetProfile::recommended_for_manufacturer("samsung", "image/jpeg"),
        TargetProfile::AndroidJpeg
    );
    assert_eq!(
        TargetProfile::recommended_for_manufacturer("unknown", "image/heic"),
        TargetProfile::AndroidHeif
    );
}

#[test]
fn xiaomi_unknown_time_is_synthesized_and_inexact_time_is_blocked() {
    let still = include_bytes!("data/web/public/demo/cover.jpg");
    let movie = include_bytes!("data/web/public/demo/motion.mp4");
    for time in [
        None,
        Some(liblivephoto::MediaTime {
            value: 1,
            timescale: 3,
        }),
    ] {
        let source = MotionPhoto::parse(
            Input::Parts {
                still,
                movie,
                presentation: time,
            },
            ParseOptions::compatible(),
        )
        .unwrap();
        let plan = source.plan(TargetProfile::XiaomiJpeg, policy());
        if time.is_some() {
            assert!(!plan.can_execute(), "{:?}", plan.compatibility().blockers);
            continue;
        }
        let output = plan.execute().unwrap();
        let parsed = MotionPhoto::parse(
            Input::SingleFile(&output.files[0].bytes),
            ParseOptions::strict(),
        )
        .unwrap();
        assert_eq!(
            parsed.presentation_time(),
            Some(liblivephoto::MediaTime {
                value: 0,
                timescale: 1_000_000,
            })
        );
        assert!(!output
            .report
            .evidence
            .contains(&liblivephoto::PreservationEvidence::ExactPresentationEqual));
        assert!(output.report.resources.iter().any(|resource| {
            resource.disposition == liblivephoto::Disposition::Generated
                && resource
                    .reason
                    .contains("synthesized a 0 microsecond timestamp")
        }));
    }
}

#[path = "common/mod.rs"]
mod common;

#[test]
fn vendor_targets_apply_all_independent_resource_policies() {
    use liblivephoto::Disposition;
    let movie = include_bytes!("data/web/public/demo/motion.mp4");
    let extra = b"unknown-vendor-data";
    let video = [movie.as_slice(), extra].concat();
    let input = [common::jpeg(&common::xmp(video.len(), 123_000, "")), video].concat();
    let source = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible()).unwrap();
    let resource = source
        .resources()
        .find(|resource| {
            resource.id != source.still().id
                && resource.id != source.motion_video().id
                && resource.parent.is_none()
        })
        .expect("fixture has an independent auxiliary resource");
    let mut expected = Vec::new();
    source.extract(resource, &mut expected).unwrap();
    assert_eq!(expected, extra);
    for target in [
        TargetProfile::OplusJpeg,
        TargetProfile::VivoJpeg,
        TargetProfile::VivoPair,
        TargetProfile::XiaomiJpeg,
    ] {
        for unmapped in [
            UnmappedPolicy::Reject,
            UnmappedPolicy::PreserveSidecars,
            UnmappedPolicy::DropExplicitly,
        ] {
            let plan = source.plan(
                target,
                WritePolicy {
                    unmapped,
                    pairing: PairingPolicy::Set("motionphoto00010001000000000".into()),
                },
            );
            assert!(plan.report().resources.iter().any(|entry| {
                entry.resource == Some(resource.id) && entry.disposition == Disposition::Unmapped
            }));
            if unmapped == UnmappedPolicy::Reject {
                assert!(!plan.can_execute(), "{target:?}");
                continue;
            }
            let output = plan
                .execute()
                .unwrap_or_else(|error| panic!("{target:?}: {error}"));
            let sidecars: Vec<_> = output
                .files
                .iter()
                .filter(|file| file.sidecar_for == Some(resource.id))
                .collect();
            if unmapped == UnmappedPolicy::PreserveSidecars {
                assert_eq!(sidecars.len(), 1, "{target:?}");
                assert_eq!(sidecars[0].bytes, expected, "{target:?}");
                assert!(output.report.resources.iter().any(|entry| {
                    entry.resource == Some(resource.id)
                        && entry.disposition == Disposition::Preserved
                }));
            } else {
                assert!(sidecars.is_empty(), "{target:?}");
                assert!(output.report.resources.iter().any(|entry| {
                    entry.resource == Some(resource.id) && entry.disposition == Disposition::Dropped
                }));
            }
        }
    }
}
