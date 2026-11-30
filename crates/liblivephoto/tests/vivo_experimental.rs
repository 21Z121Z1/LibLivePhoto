#![cfg(feature = "experimental-vendors")]
mod common;
use liblivephoto::{experimental_vivo::*, *};
use serde_json::json;

fn footer(prefix: &[u8], refocus_algo_source: Option<u8>) -> VivoFooter {
    let id = "1234567890123456789012345678";
    let mut fields = json!({
        "com.android.camera.livephoto": id,
        "com.android.camera.imageTime": 12,
        "version": DEFAULT_VERSION,
        "unknown": {"depth": [1, 2, 3], "unicode": "保留"}
    })
    .as_object()
    .unwrap()
    .clone();
    if let Some(src) = refocus_algo_source {
        fields.insert("com.android.camera.joint.refocus".into(), json!(2201));
        fields.insert(
            "com.android.camera.joint.refocusAlgoSource".into(),
            json!(src),
        );
    }
    VivoFooter {
        fields,
        identifier: id.into(),
        prefix: prefix.to_vec(),
        refocus_algo_source,
        legacy_tail_only: false,
        start: 0,
    }
}

#[test]
fn reference_profile_round_trip_supports_47b_59b_and_optional_stream_box() {
    for (refocus_algo_source, with_stream_box) in [
        (None, true),
        (Some(2), true),
        (Some(5), false),
        (Some(1), false),
    ] {
        let still = [
            vec![255, 216, 255, 217],
            footer(b"vivo", refocus_algo_source).encode().unwrap(),
        ]
        .concat();
        let original = common::movie(1000, 1);
        let mut movie = original.clone();
        if with_stream_box {
            movie.extend_from_slice(
                &VivoExtendStream::encode_box(&[VivoExtendStreamEntry {
                    key: STREAM_KEY_ORIGINAL_COVER,
                    stream_type: 1,
                    data: vec![255, 216, 1, 2, 3, 255, 217],
                }])
                .unwrap(),
            );
        }
        movie.extend_from_slice(&common::boxed(
            b"uuid",
            &footer(b"vivoMediaExtInfovivo", refocus_algo_source)
                .encode()
                .unwrap(),
        ));

        let profile =
            VivoPairProfile::from_reference("synthetic-only".into(), &still, &movie).unwrap();
        assert_eq!(profile.stream_box.is_some(), with_stream_box);

        let mut profile: VivoPairProfile =
            serde_json::from_value(serde_json::to_value(profile).unwrap()).unwrap();
        let original_unknown = profile.still_footer.fields["unknown"].clone();
        profile
            .still_footer
            .fields
            .insert("unknown".into(), json!({"conflicting_reference": true}));

        let photo = MotionPhoto::parse(
            Input::Parts {
                still: &still,
                movie: &movie,
                presentation: MediaTime::new(1, 3),
            },
            ParseOptions::compatible(),
        )
        .unwrap();
        let out = write_vivo_pair(
            &photo,
            &profile,
            "8765432109876543210987654321",
            29,
            UnmappedPolicy::Reject,
        )
        .unwrap();

        let sf = VivoFooter::parse(&out.files[0].bytes).unwrap();
        let mf = VivoFooter::parse(&out.files[1].bytes).unwrap();
        assert_eq!(sf.identifier, mf.identifier);
        assert_eq!(sf.fields["unknown"], original_unknown);
        assert_eq!(sf.fields["com.android.camera.imageTime"], 29);
        assert_eq!(sf.refocus_algo_source, refocus_algo_source);
        assert_eq!(mf.refocus_algo_source, refocus_algo_source);
        assert_eq!(
            apple::media_payloads(&movie).unwrap(),
            apple::media_payloads(&out.files[1].bytes).unwrap()
        );

        let reparsed = VivoPairProfile::from_reference(
            "rewritten".into(),
            &out.files[0].bytes,
            &out.files[1].bytes,
        )
        .unwrap();
        assert_eq!(reparsed.stream_box, profile.stream_box);
        assert!(write_vivo_pair(&photo, &profile, "short", 29, UnmappedPolicy::Reject).is_err());
    }
}

#[test]
fn extend_stream_codec_extracts_original_cover_and_hdr_gain_map() {
    let clean_jpeg = vec![255, 216, 255, 217];
    let gain_map = b"synthetic-gain-map-payload".to_vec();
    let mut still = clean_jpeg.clone();
    still.extend_from_slice(
        &VivoExtendStream::encode_raw(&[VivoExtendStreamEntry {
            key: STREAM_KEY_HDR_GAINMAP,
            stream_type: 0,
            data: gain_map.clone(),
        }])
        .unwrap(),
    );
    still.extend_from_slice(&footer(b"vivo", None).encode().unwrap());

    assert_eq!(still_media_end(&still).unwrap(), clean_jpeg.len());
    assert_eq!(extract_hdr_gain_map(&still).unwrap(), Some(gain_map));

    let original_cover = vec![255, 216, 0xaa, 0xbb, 255, 217];
    let mut movie = common::movie(1000, 1);
    movie.extend_from_slice(
        &VivoExtendStream::encode_box(&[VivoExtendStreamEntry {
            key: STREAM_KEY_ORIGINAL_COVER,
            stream_type: 1,
            data: original_cover.clone(),
        }])
        .unwrap(),
    );
    movie.extend_from_slice(&common::boxed(
        b"uuid",
        &footer(b"vivoMediaExtInfovivo", None).encode().unwrap(),
    ));

    assert_eq!(
        extract_original_cover(&movie).unwrap(),
        Some(original_cover)
    );
}

#[test]
fn reference_free_minimal_writer_and_dual_reader_round_trip() {
    let still = vec![255, 216, 255, 217];
    let movie = common::movie(2000, 1);
    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &still,
            movie: &movie,
            presentation: MediaTime::new(1_000_000, 1_000_000),
        },
        ParseOptions::compatible(),
    )
    .unwrap();

    let id = "vivo2203test1234567890123456";
    let opts = VivoWriteOptions {
        video_fps: 30,
        embed_original_cover: true,
        ..Default::default()
    };
    let out = write_vivo_pair_minimal(&photo, id, &opts, UnmappedPolicy::Reject).unwrap();
    let parsed = parse_vivo_pair(&out.files[0].bytes, &out.files[1].bytes, Some(30)).unwrap();

    assert_eq!(parsed.identifier, id);
    assert_eq!(parsed.still_footer.fields["version"], DEFAULT_VERSION);
    assert_eq!(
        parsed.movie_footer.fields["com.android.camera.imageTime"],
        30
    );
    assert_eq!(
        parsed.cover_time,
        Some(VivoCoverTime {
            time: MediaTime {
                value: 1_000_000,
                timescale: 1_000_000,
            },
            source: VivoCoverTimeSource::ImageTimeFrameIndex {
                frame_index: 30,
                fps: 30,
            },
        })
    );
    let recovered_cover = extract_original_cover(&out.files[1].bytes)
        .unwrap()
        .expect("embedded original cover stream 65537");
    assert!(recovered_cover.starts_with(&[255, 216]));
    assert!(recovered_cover.ends_with(&[255, 217]));
}

#[test]
fn cover_time_resolution_follows_oem_priority_and_fps() {
    assert_eq!(frame_index_to_ms(30, 30).unwrap(), 1000);
    assert_eq!(frame_index_to_ms(30, 60).unwrap(), 500);
    assert_eq!(ms_to_frame_index(1000, 30).unwrap(), 30);
    assert_eq!(ms_to_frame_index(500, 60).unwrap(), 30);

    let mut fields = json!({
        "com.android.camera.imageTime": 30,
        "com.vivo.gallery.livePhoto.newCoverTime": 750,
        "com.vivo.gallery.livePhoto.iosVersion": 1
    })
    .as_object()
    .unwrap()
    .clone();

    // 1. iosVersion wins -> 0 ms
    let t = resolve_cover_time(&fields, Some(30)).unwrap().unwrap();
    assert_eq!(t.source, VivoCoverTimeSource::IosVersionZero);
    assert_eq!(t.time.value, 0);

    // 2. newCoverTime wins over imageTime
    fields.remove("com.vivo.gallery.livePhoto.iosVersion");
    let t = resolve_cover_time(&fields, Some(30)).unwrap().unwrap();
    assert_eq!(t.source, VivoCoverTimeSource::NewCoverTimeMs);
    assert_eq!(t.time.value, 750_000);

    // 3. imageTime at 60fps
    fields.remove("com.vivo.gallery.livePhoto.newCoverTime");
    let t = resolve_cover_time(&fields, Some(60)).unwrap().unwrap();
    assert_eq!(
        t.source,
        VivoCoverTimeSource::ImageTimeFrameIndex {
            frame_index: 30,
            fps: 60
        }
    );
    assert_eq!(t.time.value, 500_000);
}

#[test]
fn legacy_tail_only_and_limits_are_enforced() {
    // Legacy 47B tail without JSON block
    let id = "legacy47tail1234567890123456";
    let legacy = VivoFooter {
        fields: Default::default(),
        identifier: id.into(),
        prefix: Vec::new(),
        refocus_algo_source: None,
        legacy_tail_only: true,
        start: 0,
    }
    .encode()
    .unwrap();
    let mut still = vec![255, 216, 255, 217];
    still.extend_from_slice(&legacy);
    let parsed = VivoFooter::parse(&still).unwrap();
    assert!(parsed.legacy_tail_only);
    assert_eq!(parsed.identifier, id);
    assert_eq!(parsed.start, 4);

    // Reject >= 10240 JSON payload
    let mut oversized = footer(b"vivo", None);
    oversized
        .fields
        .insert("pad".into(), json!("x".repeat(MAX_JSON_LEN)));
    assert!(oversized.encode().is_err());

    // Reject refocus_algo_source == Some(0)
    let bad_src = footer(b"vivo", Some(0));
    assert!(bad_src.encode().is_err());

    // Existing malformed checks
    let data = footer(b"vivo", None).encode().unwrap();
    for len in 0..data.len() {
        assert!(VivoFooter::parse(&data[..len]).is_err());
    }
    let mut bad = data.clone();
    let marker = bad.windows(11).position(|b| b == b"cameralbum!").unwrap();
    bad[marker - 4..marker].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(VivoFooter::parse(&bad).is_err());
    let mut mismatch = footer(b"vivo", None);
    mismatch.identifier = "abcdefghijklmnopqrstuvwx1234".into();
    assert!(mismatch.encode().is_err());
}

#[test]
fn android_v1_preserves_vivo_vcamera_xmp_fields() {
    let movie = common::movie(1000, 1);
    let xmp = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:Camera="http://ns.google.com/photos/1.0/camera/" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" xmlns:VCamera="http://ns.vivo.com/photos/1.0/camera/" Camera:MotionPhoto="1" Camera:MotionPhotoVersion="1" Camera:MotionPhotoPresentationTimestampUs="500000" VCamera:VMotionPhotoVersion="1" VCamera:VMotionPhotoSource="2" VCamera:VMediaKitVersion="1.0.0.9"><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0" Item:Padding="0"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="{}" Item:Padding="0"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#,
        movie.len()
    );
    let mut data = vec![0xff, 0xd8];
    let xmp_payload = [b"http://ns.adobe.com/xap/1.0/\0".as_slice(), xmp.as_bytes()].concat();
    let seg_len = u16::try_from(xmp_payload.len() + 2).unwrap();
    data.extend_from_slice(&[0xff, 0xe1]);
    data.extend_from_slice(&seg_len.to_be_bytes());
    data.extend_from_slice(&xmp_payload);
    data.extend_from_slice(&[0xff, 0xd9]);
    data.extend_from_slice(&movie);

    let photo = MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::strict()).unwrap();
    let vivo_xmp = photo.vivo_xmp().expect("VCamera:* fields preserved");
    assert_eq!(vivo_xmp.motion_photo_version, Some(1));
    assert_eq!(vivo_xmp.motion_photo_source, Some(2));
    assert_eq!(vivo_xmp.media_kit_version.as_deref(), Some("1.0.0.9"));
}

#[test]
fn vivo_single_file_writer_round_trips_strict_and_strips_old_still_trailer() {
    // Source JPEG carries an old dual-file vivo trailer (simulating dual -> single migration).
    let clean_still = vec![255, 216, 255, 217];
    let mut dirty_still = clean_still.clone();
    dirty_still.extend_from_slice(&footer(b"vivo", None).encode().unwrap());
    let movie = common::movie(2000, 1);

    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &dirty_still,
            movie: &movie,
            presentation: MediaTime::new(838_055, 1_000_000),
        },
        ParseOptions::compatible(),
    )
    .unwrap();

    let opts = VivoSingleFileOptions::default();
    let out = write_vivo_single_file(&photo, &opts, UnmappedPolicy::Reject).unwrap();
    assert_eq!(out.files.len(), 1);
    assert_eq!(out.files[0].mime, "image/jpeg");

    let parsed = MotionPhoto::parse(
        Input::SingleFile(&out.files[0].bytes),
        ParseOptions::strict(),
    )
    .unwrap();
    assert_eq!(parsed.format(), AssetFormat::AndroidMotionPhoto);
    assert_eq!(
        parsed.presentation_time(),
        Some(MediaTime {
            value: 838_055,
            timescale: 1_000_000,
        })
    );
    // Clean JPEG ends at FF D9 with no leftover vivo trailer before embedded MP4.
    assert!(parsed.still_bytes().unwrap().ends_with(&[255, 217]));
    // VCamera:* attributes written & round-tripped.
    let vivo_xmp = parsed.vivo_xmp().expect("VCamera:* written");
    assert_eq!(vivo_xmp.motion_photo_version, Some(1));
    assert_eq!(vivo_xmp.motion_photo_source, Some(1));
    assert_eq!(
        vivo_xmp.media_kit_version.as_deref(),
        Some(DEFAULT_MEDIA_KIT_VERSION)
    );
    // Embedded MP4 carries minimal uuid("vivoMediaExtInfo") box.
    let mf = VivoFooter::parse(parsed.motion_video_bytes().unwrap()).unwrap();
    assert_eq!(mf.identifier, SINGLE_FILE_GALLERY_ID);
    assert_eq!(mf.fields["version"], DEFAULT_VERSION);
    assert_eq!(
        apple::media_payloads(&movie).unwrap(),
        apple::media_payloads(parsed.motion_video_bytes().unwrap()).unwrap()
    );

    // Re-writing an already vivo single-file Motion Photo must stay idempotent without duplicate VCamera attrs.
    let opts_v2 = VivoSingleFileOptions {
        motion_photo_source: Some(2),
        livephoto_flag: SINGLE_FILE_CAMERA_ID.into(),
        ..Default::default()
    };
    let out2 = write_vivo_single_file(&parsed, &opts_v2, UnmappedPolicy::Reject).unwrap();
    let parsed2 = MotionPhoto::parse(
        Input::SingleFile(&out2.files[0].bytes),
        ParseOptions::strict(),
    )
    .unwrap();
    assert_eq!(parsed2.vivo_xmp().unwrap().motion_photo_source, Some(2));
    assert_eq!(
        VivoFooter::parse(parsed2.motion_video_bytes().unwrap())
            .unwrap()
            .identifier,
        SINGLE_FILE_CAMERA_ID
    );
}

#[test]
fn vivo_single_file_transfers_still_extend_streams_and_syncs_exif_tag_700_xmp() {
    // Build a JPEG with an EXIF APP1 containing IFD0 Tag 700 (0x02BC) stale XMP
    // plus a trailing vivo MediaExtendStream (196609 HDR Gain Map) and MediaExtendInfo.
    let stale_xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:Camera=\"http://ns.google.com/photos/1.0/camera/\" Camera:MotionPhoto=\"0\"/></rdf:RDF></x:xmpmeta>";
    let mut tiff = b"II*\0\x08\0\0\0".to_vec();
    tiff.extend_from_slice(&1u16.to_le_bytes()); // IFD0 count = 1
    tiff.extend_from_slice(&0x02bcu16.to_le_bytes()); // Tag 700 (XMP)
    tiff.extend_from_slice(&1u16.to_le_bytes()); // TYPE_BYTE
    tiff.extend_from_slice(&(stale_xmp.len() as u32).to_le_bytes());
    tiff.extend_from_slice(&26u32.to_le_bytes()); // offset = 8 + 2 + 12 + 4
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
    tiff.extend_from_slice(stale_xmp);

    let exif_payload = [b"Exif\0\0".as_slice(), tiff.as_slice()].concat();
    let mut still = vec![0xff, 0xd8, 0xff, 0xe1];
    still.extend_from_slice(&u16::try_from(exif_payload.len() + 2).unwrap().to_be_bytes());
    still.extend_from_slice(&exif_payload);
    still.extend_from_slice(&[0xff, 0xd9]);

    let gain_map = b"vivo-private-hdr-gainmap-196609".to_vec();
    still.extend_from_slice(
        &VivoExtendStream::encode_raw(&[VivoExtendStreamEntry {
            key: STREAM_KEY_HDR_GAINMAP,
            stream_type: 0,
            data: gain_map.clone(),
        }])
        .unwrap(),
    );
    let mut sf = footer(b"vivo", None);
    sf.fields.insert("com.android.camera.hdr".into(), json!(1));
    sf.fields.insert("com.vivo.xdr.maxGain".into(), json!(3.5));
    sf.fields
        .insert("com.vivo.gallery.livePhoto.iosVersion".into(), json!(1));
    still.extend_from_slice(&sf.encode().unwrap());

    // Source MP4 also carries an existing 65537 original cover stream.
    let orig_cover = vec![255, 216, 0xaa, 0xbb, 255, 217];
    let mut movie = common::movie(2000, 1);
    movie.extend_from_slice(
        &VivoExtendStream::encode_box(&[VivoExtendStreamEntry {
            key: STREAM_KEY_ORIGINAL_COVER,
            stream_type: 1,
            data: orig_cover.clone(),
        }])
        .unwrap(),
    );
    movie.extend_from_slice(&common::boxed(
        b"uuid",
        &footer(b"vivoMediaExtInfovivo", None).encode().unwrap(),
    ));

    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &still,
            movie: &movie,
            presentation: MediaTime::new(500_000, 1_000_000),
        },
        ParseOptions::compatible(),
    )
    .unwrap();

    let out = write_vivo_single_file(
        &photo,
        &VivoSingleFileOptions::default(),
        UnmappedPolicy::Reject,
    )
    .unwrap();
    let parsed = MotionPhoto::parse(
        Input::SingleFile(&out.files[0].bytes),
        ParseOptions::strict(),
    )
    .unwrap();

    // 1. JPEG ends cleanly at FF D9 and EXIF Tag 700 XMP is synced to the new MotionPhoto XMP.
    let out_still = parsed.still_bytes().unwrap();
    assert!(out_still.ends_with(&[0xff, 0xd9]));
    let out_tiff = liblivephoto_format::jpeg_exif_tiff(out_still)
        .unwrap()
        .unwrap();
    let synced_exif_xmp = liblivephoto_format::exif_xmp(&out_tiff).unwrap().unwrap();
    let synced_str = std::str::from_utf8(&synced_exif_xmp).unwrap();
    assert!(synced_str.contains("Camera:MotionPhoto=\"1\""));
    assert!(synced_str.contains("VCamera:VMotionPhotoSource=\"1\""));

    // 2. JPEG's 196609 HDR Gain Map + MP4's 65537 original cover are both in embedded MP4 uuid("vivoMediaEStream").
    let out_movie = parsed.motion_video_bytes().unwrap();
    assert_eq!(extract_hdr_gain_map(out_movie).unwrap(), Some(gain_map));
    assert_eq!(extract_original_cover(out_movie).unwrap(), Some(orig_cover));

    let repeated = write_vivo_single_file(
        &parsed,
        &VivoSingleFileOptions::default(),
        UnmappedPolicy::Reject,
    )
    .unwrap();
    assert_eq!(repeated.files[0].bytes, out.files[0].bytes);

    // 3. Merged MediaExtendInfo retains HDR fields and strips stale dual-file keys.
    let mf = VivoFooter::parse(out_movie).unwrap();
    assert_eq!(mf.identifier, SINGLE_FILE_GALLERY_ID);
    assert_eq!(mf.fields["com.android.camera.hdr"], 1);
    assert_eq!(mf.fields["com.vivo.xdr.maxGain"], 3.5);
    assert!(!mf.fields.contains_key("com.android.camera.imageTime"));
    assert!(!mf
        .fields
        .contains_key("com.vivo.gallery.livePhoto.iosVersion"));
}
