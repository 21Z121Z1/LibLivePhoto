#[path = "vendor_conformance/digest.rs"]
mod digest;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path};

use liblivephoto::{
    probe_path, Input, MotionPhoto, MotionPhotoReadError, ParseOptions, ProbeOptions, ResourceRole,
};
use liblivephoto_format::{
    isobmff::{parse_meta_box, scan_top_level_boxes},
    jpeg_segments::jpeg_metadata_segments,
};
use serde_json::{json, Value};

fn observation(path: &Path, data: &[u8], container: &str) -> Value {
    let probe = probe_path(path, ProbeOptions::compatible())
        .map(|result| result.json())
        .unwrap_or_else(|error| json!({"error": error.to_string()}));
    let mut observed = json!({"probe": probe, "hdr": hdr_signals(data, container)});

    let photo = match MotionPhoto::parse(Input::SingleFile(data), ParseOptions::compatible()) {
        Ok(photo) => photo,
        Err(error) => {
            observed["parse"] = json!({"error": error.to_string()});
            observed["strip"] = Value::Null;
            observed["demux"] = Value::Null;
            return observed;
        }
    };
    let asset = photo.asset();
    let movie = photo.motion_video_bytes().unwrap();
    observed["parse"] = json!({
        "format": format!("{:?}", asset.format),
        "dialect": format!("{:?}", asset.dialect),
        "layout": format!("{:?}", asset.layout),
        "stillMime": photo.still().mime,
        "movieMime": photo.motion_video().mime,
        "movieBytes": movie.len(),
        "auxiliaryImages": photo.resources().filter(|r| r.role == ResourceRole::AuxiliaryImage).count(),
        "presentationTime": photo.presentation_time().map(|t| json!([t.value, t.timescale])),
    });

    let strip = photo.strip_to_still();
    let demux = photo.demux();
    match (strip, demux) {
        (Ok(still), Ok(parts)) => {
            assert!(
                matches!(
                    MotionPhoto::parse(Input::SingleFile(&still), ParseOptions::compatible()),
                    Err(MotionPhotoReadError::Unrecognized)
                ),
                "{}",
                path.display()
            );
            assert_eq!(parts.still, still, "{}", path.display());
            assert_eq!(parts.video.as_deref(), Some(movie), "{}", path.display());
            assert_eq!(parts.still_mime, photo.still().mime, "{}", path.display());
            assert_eq!(
                parts.video_mime.as_deref(),
                Some(photo.motion_video().mime.as_str()),
                "{}",
                path.display()
            );
            assert_eq!(
                parts.presentation_time,
                photo.presentation_time(),
                "{}",
                path.display()
            );
            observed["strip"] = json!({
                "bytes": still.len(),
                "sha256": digest::sha256_hex(&still),
                "hdr": hdr_signals(&still, container),
            });
            observed["demux"] = json!({"movieSha256": digest::sha256_hex(movie)});
        }
        (Err(strip), Err(demux)) => {
            observed["strip"] = json!({"error": strip.to_string()});
            observed["demux"] = json!({"error": demux.to_string()});
        }
        (strip, demux) => panic!(
            "{}: inconsistent strip and demux: {:?}, {:?}",
            path.display(),
            strip.err(),
            demux.err()
        ),
    }
    observed
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn hdr_signals(data: &[u8], container: &str) -> Value {
    match container {
        "jpeg" => {
            let segments = match jpeg_metadata_segments(data) {
                Ok(segments) => segments,
                Err(error) => return json!({"error": error.to_string()}),
            };
            let packets = |marker| {
                segments
                    .iter()
                    .filter(move |s| s.marker == marker)
                    .map(|s| &data[s.payload.clone()])
            };
            json!({
                "mpf": packets(0xe2).any(|p| p.starts_with(b"MPF\0")),
                "iso21496": packets(0xe2).any(|p| p.starts_with(b"urn:iso:std:iso:ts:21496:-1\0")),
                "hdrgmXmp": packets(0xe1).any(|p| p.starts_with(b"http://ns.adobe.com/xap/1.0/\0") && contains(p, b"http://ns.adobe.com/hdr-gain-map/1.0/")),
            })
        }
        "heic" => {
            let scan = scan_top_level_boxes(data).unwrap();
            let header = scan
                .boxes
                .iter()
                .find(|header| header.kind.as_bytes() == b"meta")
                .unwrap();
            let meta = parse_meta_box(data, header);
            json!({
                "tmapItem": meta.as_ref().map(|m| m.iinf.entries.iter().any(|item|
                    item.item_type.is_some_and(|kind| kind.as_bytes() == b"tmap"))).ok(),
                "auxC": meta.as_ref().map(|m| m.properties.iter().filter(|p|
                    p.kind.as_bytes() == b"auxC").count()).ok(),
                "metaError": meta.err().map(|error| error.to_string()),
                "localLhdr": contains(data, b"local.lhdr."),
                "localUhdr": contains(data, b"local.uhdr."),
            })
        }
        "mp4" | "mov" => Value::Null,
        _ => panic!("unknown container {container}"),
    }
}

#[test]
fn real_vendor_samples_match_baseline() {
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates = package.parent().unwrap();
    if crates.file_name() != Some("crates".as_ref()) {
        return;
    }
    let root = crates.parent().unwrap().join("fixtures/real-samples");
    let manifest_path = root.join("manifest.json");
    let manifest: Value = serde_json::from_slice(
        &fs::read(&manifest_path)
            .unwrap_or_else(|error| panic!("{}: {error}", manifest_path.display())),
    )
    .unwrap();
    assert_eq!(manifest["schemaVersion"], 1);

    let mut paths = BTreeSet::new();
    let mut vendors = BTreeSet::new();
    for sample in manifest["samples"].as_array().unwrap() {
        let vendor = sample["vendor"].as_str().unwrap();
        let relative = Path::new(sample["relativePath"].as_str().unwrap());
        assert!(
            relative.starts_with(vendor)
                && relative
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
        );
        assert!(paths.insert(relative));
        vendors.insert(vendor);
        let path = root.join(relative);
        let data = fs::read(&path).unwrap_or_else(|error| panic!(
            "{}: {error}. Populate the local corpus with python3 scripts/import_real_vendor_samples.py PATH_TO_XDREMUX_FIXTURES", path.display()
        ));
        assert_eq!(
            data.len() as u64,
            sample["bytes"].as_u64().unwrap(),
            "{}",
            relative.display()
        );
        assert_eq!(
            digest::sha256_hex(&data),
            sample["sha256"].as_str().unwrap(),
            "{}",
            relative.display()
        );

        let mut actual = observation(&path, &data, sample["container"].as_str().unwrap());
        let mut expected = sample["observed"].clone();
        let take_read_count = |value: &mut Value| {
            value["probe"]
                .as_object_mut()
                .unwrap()
                .remove("bytesRead")
                .map(|bytes| bytes.as_str().unwrap().parse::<u64>().unwrap())
        };
        assert!(
            take_read_count(&mut actual) <= take_read_count(&mut expected),
            "{}: probe byte budget grew",
            relative.display()
        );
        assert_eq!(actual, expected, "{}", relative.display());
    }
    assert_eq!(
        vendors,
        BTreeSet::from(["oppo", "samsung", "vivo", "xiaomi"])
    );
}
