mod common;
use liblivephoto::*;

#[test]
fn fractional_time_requires_explicit_bounded_policy_and_never_claims_exactness() {
    let still = vec![255, 216, 255, 217];
    let movie = common::movie(1000, 1);
    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &still,
            movie: &movie,
            presentation: MediaTime::new(1, 3),
        },
        ParseOptions::strict(),
    )
    .unwrap();
    let policy = WritePolicy {
        unmapped: UnmappedPolicy::PreserveSidecars,
        ..Default::default()
    };
    let exact = photo.plan(TargetProfile::AndroidJpeg, policy.clone());
    assert!(!exact.can_execute());
    assert!(exact
        .compatibility()
        .blocker_details
        .iter()
        .any(|b| b.code == BlockerCode::TimeNotRepresentable));
    let options = ConversionOptions {
        write: policy.clone(),
        time: TimePolicy::NearestMicrosecond {
            max_error_nanoseconds: 334,
        },
        ..Default::default()
    };
    let plan = photo.plan_with_options(TargetProfile::AndroidJpeg, options);
    let out = plan.execute().unwrap();
    let parsed = MotionPhoto::parse(
        Input::SingleFile(&out.files[0].bytes),
        ParseOptions::strict(),
    )
    .unwrap();
    assert_eq!(
        parsed.presentation_time(),
        MediaTime::new(333_333, 1_000_000)
    );
    assert_eq!(parsed.motion_video_bytes().unwrap(), movie);
    assert_eq!(photo.presentation_time(), MediaTime::new(1, 3));
    assert!(out
        .report
        .evidence
        .contains(&PreservationEvidence::PresentationQuantized));
    assert!(!out
        .report
        .evidence
        .contains(&PreservationEvidence::ExactPresentationEqual));
    let time = out.report.time.unwrap();
    assert_eq!(
        (
            time.error_nanoseconds_numerator,
            time.error_nanoseconds_denominator
        ),
        (-1000, 3)
    );
    assert!(!photo
        .plan_with_options(
            TargetProfile::AndroidJpeg,
            ConversionOptions {
                write: policy,
                time: TimePolicy::NearestMicrosecond {
                    max_error_nanoseconds: 333
                },
                ..Default::default()
            }
        )
        .can_execute());
    assert_eq!(
        plan.to_json()["conversion"]["time"]["original"]["value"],
        "1"
    );
}

#[test]
fn json_wide_integers_and_consumer_records_do_not_invent_device_evidence() {
    let time = MediaTime::new(i64::MAX, 1).unwrap();
    let encoded = serde_json::to_value(time).unwrap();
    assert_eq!(encoded["value"], i64::MAX.to_string());
    assert_eq!(serde_json::from_value::<MediaTime>(encoded).unwrap(), time);
    let bytes = common::input(0, 1);
    let p = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::strict()).unwrap();
    let output = ArtifactDigest::new("output.jpg", &bytes);
    assert!(output.matches(&bytes));
    assert!(!output.matches(&bytes[..bytes.len() - 1]));
    let mut case = ConsumerCase::new(
        &p,
        TargetProfile::AndroidJpeg,
        ConversionOptions::default(),
        vec![output],
    );
    assert!(!case.review().unwrap().complete);
    case.environment = ConsumerEnvironment {
        device_model: Some("synthetic-record".into()),
        os_version: Some("test".into()),
        gallery_name: Some("test".into()),
        gallery_version: Some("test".into()),
        tested_at: Some("test".into()),
        import_method: Some("test".into()),
        camera_version: None,
    };
    case.evidence
        .push(ArtifactDigest::new("capture.txt", b"synthetic record only"));
    for c in case.checks.values_mut() {
        c.status = ObservationStatus::Pass;
        c.note = "synthetic test".into();
        c.evidence = vec!["capture.txt".into()];
    }
    assert!(case.review().unwrap().complete);
    assert_eq!(
        p.plan(TargetProfile::AndroidJpeg, WritePolicy::default())
            .compatibility()
            .target_consumer,
        SupportState::Unverified
    );
    case.checks.get_mut("playback").unwrap().status = ObservationStatus::Fail;
    assert_eq!(case.review().unwrap().failed, vec!["playback"]);
    case.checks.get_mut("playback").unwrap().evidence = vec!["absent.txt".into()];
    assert!(case.review().is_err());
    case.schema_version = 2;
    assert!(case.review().is_err());
}

#[test]
fn time_ties_overflow_and_invalid_scale_are_checked() {
    let policy = TimePolicy::NearestMicrosecond {
        max_error_nanoseconds: 500,
    };
    assert_eq!(
        policy
            .apply(MediaTime::new(1, 2_000_000).unwrap())
            .unwrap()
            .written
            .value,
        1
    );
    assert!(policy
        .apply(MediaTime {
            value: 1,
            timescale: 0
        })
        .is_err());
    assert!(policy.apply(MediaTime::new(-1, 3).unwrap()).is_err());
    assert!(policy.apply(MediaTime::new(i64::MAX, 1).unwrap()).is_err());
    assert_eq!(
        TimePolicy::Exact
            .apply(MediaTime::new(1, 2).unwrap())
            .unwrap()
            .error_nanoseconds_numerator,
        0
    );
}

#[test]
fn media_unknown_and_unsupported_are_separate_and_policy_controls_blocking() {
    let data = common::input(100_000, 1);
    let p = MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::strict()).unwrap();
    assert_eq!(p.android_capabilities().state, CapabilityState::Unknown);
    assert_eq!(
        p.android_capabilities().decoded_media,
        CapabilityState::Unknown
    );
    let options = ConversionOptions {
        media: MediaPolicy::RequireKnownCompatible,
        ..Default::default()
    };
    assert!(!p
        .plan_with_options(TargetProfile::AndroidJpeg, options)
        .can_execute());
    let mut bad = data.clone();
    let pos = bad.windows(4).position(|p| p == b"avc1").unwrap();
    bad[pos..pos + 4].copy_from_slice(b"vp09");
    let bad = MotionPhoto::parse(Input::SingleFile(&bad), ParseOptions::strict()).unwrap();
    assert_eq!(
        bad.android_capabilities().state,
        CapabilityState::Unsupported
    );
    assert!(!bad
        .plan_with_options(
            TargetProfile::AndroidJpeg,
            ConversionOptions {
                media: MediaPolicy::RejectUnsupported,
                ..Default::default()
            }
        )
        .can_execute());
    assert_eq!(bad.inspect_json()["target_consumer"], "unverified");
}

#[test]
fn bundle_restores_graph_and_sidecars_and_detects_tampering_before_parse() {
    let mut data = common::input(100_000, 1);
    data.extend_from_slice(b"unknown-vendor-tail");
    let p = MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::forensic()).unwrap();
    let out = p
        .plan(
            TargetProfile::AndroidJpeg,
            WritePolicy {
                unmapped: UnmappedPolicy::PreserveSidecars,
                ..Default::default()
            },
        )
        .execute()
        .unwrap();
    let bundle = ResourceBundle::capture(&p, Some(&out)).unwrap();
    let raw = bundle.manifest_json().unwrap();
    let files: std::collections::BTreeMap<_, _> = bundle.files().collect();
    let loaded = ResourceBundle::load(&raw, BundleLimits::default(), |name, _| {
        Ok(files[name].to_vec())
    })
    .unwrap();
    assert_eq!(
        loaded.parse(ParseOptions::forensic()).unwrap().asset(),
        p.asset()
    );
    assert!(bundle
        .manifest()
        .outputs
        .iter()
        .any(|f| f.sidecar_for.is_some()));
    assert!(
        ResourceBundle::load(&raw, BundleLimits::default(), |name, _| {
            let mut b = files[name].to_vec();
            b[0] ^= 1;
            Ok(b)
        })
        .is_err()
    );
    let mut manifest: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    manifest["sources"][0]["name"] = "../secret".into();
    assert!(ResourceBundle::load(
        &serde_json::to_vec(&manifest).unwrap(),
        BundleLimits::default(),
        |_, _| panic!("unsafe name must not reach loader")
    )
    .is_err());
    let mut manifest: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    manifest["asset"]["motion"]["role"] = "geometry_depth_video".into();
    assert!(ResourceBundle::load(
        &serde_json::to_vec(&manifest).unwrap(),
        BundleLimits::default(),
        |name, _| Ok(files[name].to_vec())
    )
    .is_err());
}

#[test]
fn caller_associated_resource_survives_bundle_and_requires_explicit_sidecar_policy() {
    let still = vec![255, 216, 255, 217];
    let movie = common::movie(1000, 1);
    let extras = [AssociatedResource {
        data: b"opaque depth payload",
        role: ResourceRole::Unknown,
        mime: "application/octet-stream".into(),
        vendor_role: Some("caller-depth-candidate".into()),
        relationship: Some(ResourceRelationship {
            kind: RelationshipKind::AuxiliaryTo,
            target: ResourceId(0),
        }),
    }];
    let p = MotionPhoto::parse_resources(
        &still,
        &movie,
        MediaTime::new(1, 2),
        &extras,
        ParseOptions::strict(),
    )
    .unwrap();
    assert!(!p
        .plan(TargetProfile::AndroidJpeg, WritePolicy::default())
        .can_execute());
    let out = p
        .plan(
            TargetProfile::AndroidJpeg,
            WritePolicy {
                unmapped: UnmappedPolicy::PreserveSidecars,
                ..Default::default()
            },
        )
        .execute()
        .unwrap();
    assert!(out
        .files
        .iter()
        .any(|f| f.sidecar_for.is_some() && f.bytes == extras[0].data));
    let bundle = ResourceBundle::capture(&p, Some(&out)).unwrap();
    assert_eq!(
        bundle.parse(ParseOptions::strict()).unwrap().asset(),
        p.asset()
    );
    let preserved = p
        .plan(TargetProfile::PreserveSource, WritePolicy::default())
        .execute()
        .unwrap();
    assert_eq!(preserved.files[2].mime, "application/octet-stream");
    assert_eq!(preserved.files[2].bytes, extras[0].data);
}
