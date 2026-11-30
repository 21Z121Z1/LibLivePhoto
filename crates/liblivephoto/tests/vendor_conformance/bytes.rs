use crate::{common, repository};
use liblivephoto::{
    ArtifactDigest, Input, MediaTime, MotionPhoto, ParseOptions, TargetProfile, UnmappedPolicy,
    WritePolicy,
};
use quick_xml::{events::Event, name::ResolveResult, reader::NsReader, XmlVersion};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf};

pub(super) const JPEG: &[u8] = b"\xff\xd8\xff\xd9";
pub(super) const ADOBE: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
pub(super) const CAMERA: &str = "http://ns.google.com/photos/1.0/camera/";
pub(super) const CONTAINER: &str = "http://ns.google.com/photos/1.0/container/";
pub(super) const ITEM: &str = "http://ns.google.com/photos/1.0/container/item/";
pub(super) const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

pub(super) fn parts<'a>(still: &'a [u8], movie: &'a [u8], us: i64) -> MotionPhoto<'a> {
    MotionPhoto::parse(
        Input::Parts {
            still,
            movie,
            presentation: MediaTime::new(us, 1_000_000),
        },
        ParseOptions::strict(),
    )
    .unwrap()
}

pub(super) fn read(bytes: &[u8]) -> MotionPhoto<'_> {
    MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::compatible()).unwrap()
}

pub(super) fn strict(bytes: &[u8]) -> MotionPhoto<'_> {
    MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict()).unwrap()
}

pub(super) fn write_android(photo: &MotionPhoto<'_>) -> Vec<u8> {
    photo
        .plan(
            TargetProfile::AndroidJpeg,
            WritePolicy {
                unmapped: UnmappedPolicy::PreserveSidecars,
                ..Default::default()
            },
        )
        .execute()
        .unwrap()
        .files
        .remove(0)
        .bytes
}

pub(super) fn app(marker: u8, payload: &[u8]) -> Vec<u8> {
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

pub(super) fn segments(jpeg: &[u8]) -> Vec<(u8, usize, &[u8])> {
    assert!(jpeg.starts_with(&JPEG[..2]));
    let mut offset = 2;
    let mut markers = Vec::new();
    while jpeg.get(offset) == Some(&0xff) {
        while jpeg.get(offset) == Some(&0xff) {
            offset += 1;
        }
        let marker = jpeg[offset];
        offset += 1;
        if matches!(marker, 0xd9 | 0xda) {
            break;
        }
        if matches!(marker, 0x01 | 0xd0..=0xd7) {
            continue;
        }
        let len = u16::from_be_bytes(jpeg[offset..offset + 2].try_into().unwrap()) as usize;
        assert!(len >= 2);
        markers.push((marker, offset + 2, &jpeg[offset + 2..offset + len]));
        offset += len;
    }
    markers
}

pub(super) fn packet(jpeg: &[u8]) -> &[u8] {
    segments(jpeg)
        .into_iter()
        .find_map(|(marker, _, payload)| {
            (marker == 0xe1)
                .then(|| payload.strip_prefix(ADOBE))
                .flatten()
        })
        .expect("First standard XMP packet")
}

type Attrs = BTreeMap<(String, String), String>;

pub(super) struct Xmp {
    props: Attrs,
    items: Vec<Attrs>,
}

impl Xmp {
    pub(super) fn property(&self, ns: &str, local: &str) -> Option<&str> {
        attr(&self.props, ns, local)
    }

    pub(super) fn motion_item(&self) -> Option<&Attrs> {
        self.items
            .iter()
            .find(|item| attr(item, ITEM, "Semantic") == Some("MotionPhoto"))
    }

    pub(super) fn still_items(&self) -> impl Iterator<Item = &Attrs> {
        self.items
            .iter()
            .filter(|item| attr(item, ITEM, "Semantic") != Some("MotionPhoto"))
    }
}

pub(super) fn attr<'a>(attrs: &'a Attrs, ns: &str, local: &str) -> Option<&'a str> {
    attrs
        .get(&(ns.to_owned(), local.to_owned()))
        .map(String::as_str)
}

pub(super) fn parse_packet(packet: &[u8]) -> Xmp {
    let mut reader = NsReader::from_reader(packet);
    let mut props = BTreeMap::new();
    let mut items = Vec::new();
    loop {
        match reader.read_event().unwrap() {
            Event::Start(start) | Event::Empty(start) => {
                let (ns, local) = reader.resolver().resolve_element(start.name());
                if let ResolveResult::Bound(ns) = ns {
                    let destination = match (ns.as_ref(), local.as_ref()) {
                        (RDF, "Description") => &mut props,
                        (CONTAINER, "Item") => {
                            items.push(BTreeMap::new());
                            items.last_mut().unwrap()
                        }
                        _ => continue,
                    };
                    for a in start.attributes() {
                        let a = a.unwrap();
                        let (ns, local) = reader.resolver().resolve_attribute(a.key);
                        if let ResolveResult::Bound(ns) = ns {
                            if !matches!(ns.as_ref(), RDF | "http://www.w3.org/2000/xmlns/") {
                                let value = a.normalized_value(XmlVersion::Implicit1_0).unwrap();
                                let key = (ns.as_ref().to_owned(), local.as_ref().to_owned());
                                assert!(
                                    destination
                                        .insert(key.clone(), value.into_owned())
                                        .is_none(),
                                    "Duplicate XMP property {key:?}"
                                );
                            }
                        }
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Xmp { props, items }
}

pub(super) fn xmp(jpeg: &[u8]) -> Xmp {
    parse_packet(packet(jpeg))
}

pub(super) fn packet_with_description(attrs: &str, body: &str) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"><rdf:Description xmlns:c="{CAMERA}" xmlns:co="{CONTAINER}" xmlns:i="{ITEM}" {attrs}>{body}</rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}

pub(super) fn motion_file(attrs: &str, movie: &[u8], item: &str) -> Vec<u8> {
    let still = common::jpeg(&packet_with_description(attrs, item));
    [still.as_slice(), movie].concat()
}

pub(super) fn param<'a>(clause: &'a Value, key: &str) -> &'a Value {
    clause["oracle"]["parameters"]
        .get(key)
        .unwrap_or_else(|| panic!("{} missing oracle parameter {key}", clause["id"]))
}

pub(super) fn number(clause: &Value, key: &str) -> u64 {
    param(clause, key).as_u64().unwrap()
}

pub(super) fn string<'a>(clause: &'a Value, key: &str) -> &'a str {
    param(clause, key).as_str().unwrap()
}

pub(super) fn fixtures(clause: &Value) -> impl Iterator<Item = (&Value, Vec<u8>)> {
    param(clause, "fixtures")
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|expectation| {
            let digest = expectation["sha256"].as_str().unwrap();
            assert!(clause["sources"]
                .as_array()
                .unwrap()
                .iter()
                .any(|source| source["sha256"] == digest));
            let repo = repository();
            let manifest: Value = serde_json::from_slice(
                &std::fs::read(repo.join("fixtures/manifest.json")).unwrap(),
            )
            .unwrap();
            let row = manifest["fixtures"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["sha256"] == digest);
            let explicit = std::env::var_os("LIBLIVEPHOTO_FIXTURE_ROOT");
            let root = explicit
                .as_ref()
                .map(PathBuf::from)
                .unwrap_or_else(|| repo.join("fixtures/cache"));
            let file = row
                .map(|row| root.join(row["path"].as_str().unwrap()))
                .unwrap_or_else(|| root.join(format!("extra/{digest}.jpg")));
            let data = match std::fs::read(&file) {
                Ok(data) => data,
                Err(error)
                    if explicit.is_none() && error.kind() == std::io::ErrorKind::NotFound =>
                {
                    println!("Unavailable fixture {} ({digest})", file.display());
                    return None;
                }
                Err(error) => panic!("{}: {error}", file.display()),
            };
            assert_eq!(
                ArtifactDigest::new("", &data).sha256,
                digest,
                "{}",
                file.display()
            );
            println!("Checked fixture {digest}");
            Some((expectation, data))
        })
}

pub(super) fn mpf_images(jpeg: &[u8]) -> Vec<(usize, usize)> {
    let (_, payload_start, payload) = segments(jpeg)
        .into_iter()
        .find(|(m, _, p)| *m == 0xe2 && p.starts_with(b"MPF\0"))
        .expect("MPF APP2");
    let base = payload_start + 4;
    let tiff = &payload[4..];
    let le = match &tiff[..4] {
        b"II*\0" => true,
        b"MM\0*" => false,
        marker => panic!("Invalid TIFF identifier {marker:?}"),
    };
    let short = |at| {
        let b = tiff[at..at + 2].try_into().unwrap();
        if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let long = |at| {
        let b = tiff[at..at + 4].try_into().unwrap();
        (if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }) as usize
    };
    let ifd = long(4);
    let table = (0..usize::from(short(ifd)))
        .map(|i| ifd + 2 + i * 12)
        .find(|&at| short(at) == 0xb002)
        .expect("MP Entry tag");
    let length = long(table + 4);
    let start = long(table + 8);
    assert!(length.is_multiple_of(16));
    (start..start + length)
        .step_by(16)
        .map(|at| {
            let offset = long(at + 8);
            (if offset == 0 { 0 } else { base + offset }, long(at + 4))
        })
        .collect()
}

pub(super) fn verify_gain_map_edit(before: &[u8], after: &[u8]) {
    let image = |bytes: &[u8], (start, size): (usize, usize)| {
        bytes.get(start..start + size).unwrap().to_vec()
    };
    let old = mpf_images(before);
    let new = mpf_images(after);
    assert_eq!(old.len(), new.len());
    assert!(old.len() >= 2);
    for (&before_entry, &after_entry) in old.iter().zip(&new).skip(1) {
        assert_eq!(before_entry.1, after_entry.1);
        assert_eq!(image(before, before_entry), image(after, after_entry));
        assert!(image(after, after_entry).starts_with(&JPEG[..2]));
    }
    let old_xmp = xmp(before);
    let new_xmp = xmp(after);
    let gain_len = |meta: &Xmp| {
        meta.still_items()
            .filter(|item| attr(item, ITEM, "Semantic") == Some("GainMap"))
            .map(|item| {
                attr(item, ITEM, "Length")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(gain_len(&new_xmp), gain_len(&old_xmp));
    let ns = "http://ns.adobe.com/hdr-gain-map/1.0/";
    assert_eq!(
        new_xmp.property(ns, "Version"),
        old_xmp.property(ns, "Version")
    );

    let opaque = |entries: Vec<(_, _, &[u8])>| {
        entries
            .into_iter()
            .filter(|(m, _, p)| (0xe2..=0xe5).contains(m) && !p.starts_with(b"MPF\0"))
            .map(|(m, _, p)| (m, p.to_vec()))
            .collect::<Vec<_>>()
    };
    assert_eq!(opaque(segments(before)), opaque(segments(after)));
}
