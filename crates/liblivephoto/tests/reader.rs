mod common;
use liblivephoto::*;

#[test]
fn layout_dialect_and_provenance_are_independent_and_tracks_are_nested() {
    let input = common::input(1_234_000, 2);
    let p = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::strict()).unwrap();
    assert_eq!(p.asset().layout, PhysicalLayout::AppendedResources);
    assert_eq!(p.format(), AssetFormat::AndroidMotionPhoto);
    assert_eq!(p.asset().dialect, VendorDialect::AndroidStandard);
    assert_eq!(p.resources().filter(|r| r.parent.is_none()).count(), 2);
    let c = &p.asset().containers[1];
    assert_eq!(c.resource, p.motion_video().id);
    assert_eq!(c.tracks.len(), 2);
    assert_eq!(c.tracks[0].role, ResourceRole::PrimaryMotionVideo);
    assert_eq!(c.tracks[1].role, ResourceRole::SubstitutionVideo);
    assert_eq!(c.tracks[1].id, 2);
    assert_eq!(
        c.tracks[1].relationship,
        Some(TrackRelationship {
            kind: RelationshipKind::Substitutes,
            target_track_id: c.tracks[0].id,
        })
    );
    assert_eq!(p.presentation_time(), MediaTime::new(1_234_000, 1_000_000));
}

#[test]
fn unknown_video_directory_item_does_not_replace_primary_motion() {
    let primary = common::movie(1000, 1);
    let unknown = common::movie(1000, 1);
    let extra = format!(
        r#"<rdf:li><Container:Item Item:Mime="video/mp4" Item:Semantic="depthMotionPhoto" Item:Length="{}"/></rdf:li>"#,
        unknown.len()
    );
    let input = [
        common::jpeg(&common::xmp(primary.len(), 123_000, &extra)),
        unknown.clone(),
        primary.clone(),
    ]
    .concat();
    let p = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::strict()).unwrap();
    assert_eq!(p.motion_video_bytes().unwrap(), primary);
    let r = p
        .asset()
        .auxiliary
        .iter()
        .find(|r| r.vendor_role.as_deref() == Some("depthMotionPhoto"))
        .unwrap();
    assert_eq!(r.role, ResourceRole::UnknownVideo);
    assert_eq!(r.vendor_role.as_deref(), Some("depthMotionPhoto"));
    let mut extracted = Vec::new();
    p.extract(r, &mut extracted).unwrap();
    assert_eq!(extracted, unknown);
    assert_eq!(r.parent, Some(p.still().id));
}

#[test]
fn namespace_uri_determines_motion_fields_and_prefixes_can_change() {
    let v = common::movie(1000, 1);
    let xml = common::xmp(v.len(), 0, "");
    let aliased = xml
        .replace("Camera:", "c:")
        .replace("xmlns:Camera=", "xmlns:c=")
        .replace("Container:", "d:")
        .replace("xmlns:Container=", "xmlns:d=")
        .replace("Item:", "i:")
        .replace("xmlns:Item=", "xmlns:i=");
    let input = [common::jpeg(&aliased), v.clone()].concat();
    assert!(MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::strict()).is_ok());
    let spoof = xml.replace("http://ns.google.com/photos/1.0/camera/", "urn:spoof");
    let input = [common::jpeg(&spoof), v].concat();
    assert!(MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::strict()).is_err());
}

#[test]
fn zero_length_unknown_item_is_a_shared_resource_and_remains_extractable() {
    let v = common::movie(1000, 1);
    let extra = r#"<rdf:li><Container:Item Item:Mime="application/octet-stream" Item:Semantic="PrivateUnknown" Item:Length="0"/></rdf:li>"#;
    let input = [common::jpeg(&common::xmp(v.len(), 0, extra)), v].concat();
    let p = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::strict()).unwrap();
    let r = &p.asset().auxiliary[0];
    assert_eq!(r.role, ResourceRole::Unknown);
    assert_eq!(
        r.relationship.as_ref().unwrap().kind,
        RelationshipKind::SharedData
    );
    let mut extracted = Vec::new();
    p.extract(r, &mut extracted).unwrap();
    assert_eq!(extracted, p.still_bytes().unwrap());
}

#[test]
fn malformed_nested_xml_and_input_budgets_fail_closed() {
    let v = common::movie(1000, 1);
    let xml = common::xmp(v.len(), 0, "")
        .replace("<rdf:Seq>", &format!("<rdf:Seq>{}", "<n>".repeat(129)))
        .replace("</rdf:Seq>", &format!("{}</rdf:Seq>", "</n>".repeat(129)));
    let input = [common::jpeg(&xml), v].concat();
    assert!(MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::strict()).is_err());
    assert!(matches!(
        MotionPhoto::parse(
            Input::SingleFile(&input),
            ParseOptions {
                max_input_bytes: 8,
                ..ParseOptions::forensic()
            }
        ),
        Err(MotionPhotoReadError::InputLimit)
    ));
}

#[test]
fn forensic_ambiguity_is_not_resolved_by_candidate_order() {
    let source = [
        vec![255, 216, 255, 217],
        common::movie(1000, 1),
        common::movie(1000, 1),
    ]
    .concat();
    assert!(matches!(
        MotionPhoto::parse(Input::SingleFile(&source), ParseOptions::forensic()),
        Err(MotionPhotoReadError::AmbiguousRecovery)
    ));
}

#[test]
fn sample_tables_cannot_reference_headers_or_declare_unbounded_counts() {
    for (box_name, relative, value) in [
        (b"stco", 16, 0u32),
        (b"stsz", 16, u32::MAX),
        (b"stts", 16, u32::MAX),
    ] {
        let mut movie = common::movie(1000, 1);
        let start = movie.windows(4).position(|w| w == box_name).unwrap() - 4;
        movie[start + relative..start + relative + 4].copy_from_slice(&value.to_be_bytes());
        let input = [common::jpeg(&common::xmp(movie.len(), 123_000, "")), movie].concat();
        assert!(MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::strict()).is_err());
    }
}

#[test]
fn live_trailer_bounds_and_preservation() {
    let still = [0xff, 0xd8, 0xff, 0xd9];
    let movie = common::movie(1000, 1);
    for versioned in [false, true] {
        let mut data = [still.as_slice(), movie.as_slice()].concat();
        if versioned {
            data.extend_from_slice(format!("{:<20}", "v2_f0030").as_bytes());
        }
        data.extend_from_slice(format!("{:<20}", "0:500").as_bytes());
        let declared = movie.len() + if versioned { 20 } else { 0 };
        data.extend_from_slice(format!("{:<20}", format!("LIVE_{declared}")).as_bytes());

        assert!(MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::strict()).is_err());
        let photo =
            MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::compatible()).unwrap();
        assert_eq!(photo.still_bytes().unwrap(), still);
        assert_eq!(photo.motion_video_bytes().unwrap(), movie);
        assert_eq!(
            photo.asset().dialect,
            liblivephoto::VendorDialect::LiveTrailer
        );
        assert_eq!(photo.presentation_time(), None);
        let trailer = photo
            .resources()
            .find(|r| r.vendor_role.as_deref() == Some("LIVE_ trailer"))
            .unwrap();
        let mut actual = Vec::new();
        photo.extract(trailer, &mut actual).unwrap();
        assert_eq!(actual.as_slice(), &data[still.len() + movie.len()..]);
        let output = photo
            .plan(
                liblivephoto::TargetProfile::AndroidJpeg,
                liblivephoto::WritePolicy {
                    unmapped: liblivephoto::UnmappedPolicy::PreserveSidecars,
                    ..Default::default()
                },
            )
            .execute()
            .unwrap();
        assert_eq!(output.files[1].bytes, actual);
        let standard = MotionPhoto::parse(
            Input::SingleFile(&output.files[0].bytes),
            ParseOptions::strict(),
        )
        .unwrap();
        assert_eq!(standard.motion_video_bytes().unwrap(), movie);
        assert_eq!(standard.presentation_time(), None);

        let wrong_tag = format!("{:<20}", format!("LIVE_{}", declared + 1));
        let tag = data.len() - 20;
        data[tag..].copy_from_slice(wrong_tag.as_bytes());
        assert!(MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::compatible()).is_err());
    }
}

#[test]
fn meizu_legacy_xmp_declares_movie_length_and_cover() {
    let movie = common::movie(1000, 1);
    let packet = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:mz="http://com.meizu.media/camera/2.0" mz:LivePhoto="256_{}" mz:LiveCover="371"/></rdf:RDF></x:xmpmeta>"#,
        movie.len(),
    );
    let still = common::jpeg(&packet);
    let data = [still.as_slice(), movie.as_slice()].concat();
    assert!(MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::strict()).is_err());
    let photo = MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::compatible()).unwrap();
    assert_eq!(
        photo.asset().dialect,
        liblivephoto::VendorDialect::MeizuLegacy
    );
    assert_eq!(photo.still_bytes().unwrap(), still);
    assert_eq!(photo.motion_video_bytes().unwrap(), movie);
    assert_eq!(
        photo.presentation_time(),
        liblivephoto::MediaTime::new(371, 1000)
    );
    assert!(MotionPhoto::parse(
        Input::SingleFile(&data[..data.len() - 1]),
        ParseOptions::compatible()
    )
    .is_err());
}
