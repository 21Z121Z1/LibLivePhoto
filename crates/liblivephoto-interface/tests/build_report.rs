use liblivephoto_interface::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

fn jpeg(xmp: &str) -> Vec<u8> {
    let packet = [b"http://ns.adobe.com/xap/1.0/\0".as_slice(), xmp.as_bytes()].concat();
    [
        vec![255, 216, 255, 225],
        ((packet.len() + 2) as u16).to_be_bytes().to_vec(),
        packet,
        vec![255, 217],
    ]
    .concat()
}

fn motion_xmp(video_len: usize) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:Camera="http://ns.google.com/photos/1.0/camera/" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" Camera:MotionPhoto="1" Camera:MotionPhotoVersion="1" Camera:MotionPhotoPresentationTimestampUs="123000"><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="{video_len}"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}

#[test]
fn build_resource_report_matches_final_execution_dispositions_and_dedupes_ids() {
    let movie = include_bytes!("data/web/public/demo/motion.mp4");
    let tail = b"unknown-vendor-data";
    let video = [movie.as_slice(), tail.as_slice()].concat();
    let input = [jpeg(&motion_xmp(video.len())).as_slice(), video.as_slice()].concat();

    let dry = process(
        &json!({
            "action": "build",
            "inputKind": "single",
            "target": "google-jpeg",
            "unmapped": "sidecars",
            "dryRun": true
        })
        .to_string(),
        &input,
        &[],
    );
    assert!(dry.success, "dry-run failed: {}", dry.metadata);
    let unmapped_ids: BTreeSet<usize> = dry.metadata["resourceReport"]
        .as_array()
        .expect("resourceReport array in dry-run")
        .iter()
        .filter(|r| r["disposition"] == "Unmapped")
        .map(|r| {
            r["resourceId"]
                .as_u64()
                .expect("unmapped resource has concrete id") as usize
        })
        .collect();
    assert!(
        !unmapped_ids.is_empty(),
        "fixture must produce at least one unmapped resource: {}",
        dry.metadata
    );

    for (policy, expected_disposition) in [("sidecars", "Preserved"), ("drop", "Dropped")] {
        let executed = process(
            &json!({
                "action": "build",
                "inputKind": "single",
                "target": "google-jpeg",
                "unmapped": policy
            })
            .to_string(),
            &input,
            &[],
        );
        assert!(executed.success, "{policy} failed: {}", executed.metadata);
        let rows = executed.metadata["resourceReport"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "{policy} missing final resourceReport: {}",
                    executed.metadata
                )
            });

        let mut non_null_ids = Vec::new();
        let mut by_id: BTreeMap<usize, Vec<&Value>> = BTreeMap::new();
        for row in rows {
            if let Some(id) = row["resourceId"].as_u64() {
                non_null_ids.push(id as usize);
                by_id.entry(id as usize).or_default().push(row);
            }
        }
        assert_eq!(
            non_null_ids.len(),
            non_null_ids.iter().collect::<BTreeSet<_>>().len(),
            "{policy} duplicate non-null resourceIds in resourceReport: {rows:?}"
        );
        for id in &unmapped_ids {
            let matched = by_id.get(id).unwrap_or_else(|| {
                panic!("{policy} lost final disposition for resource {id}: {rows:?}")
            });
            assert_eq!(matched.len(), 1);
            assert_eq!(
                matched[0]["disposition"], expected_disposition,
                "{policy} wrong disposition for resource {id}: {rows:?}"
            );
            let sidecar_files = executed
                .files
                .iter()
                .filter(|f| f.resource_id == Some(*id))
                .count();
            if policy == "sidecars" {
                assert_eq!(
                    sidecar_files, 1,
                    "{policy} expected one sidecar for resource {id}, report rows: {matched:?}"
                );
            } else {
                assert_eq!(
                    sidecar_files, 0,
                    "{policy} wrote sidecar for dropped resource {id}"
                );
            }
        }
        if policy == "drop" {
            assert!(!executed.files.iter().any(|f| f.bytes == tail));
        } else {
            assert!(executed.files.iter().any(|f| f.bytes == tail));
        }
    }
}
