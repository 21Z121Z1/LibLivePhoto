use crate::{common, repository};
use liblivephoto::{
    ArtifactDigest, Input, MediaTime, MotionPhoto, ParseOptions, TargetProfile, UnmappedPolicy,
    WritePolicy,
};
use quick_xml::{events::Event, name::ResolveResult, reader::NsReader, XmlVersion};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Mutex,
};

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

const FIXTURE_ROOT: &str = "LIBLIVEPHOTO_FIXTURE_ROOT";
const FIXTURE_STRICT: &str = "LIBLIVEPHOTO_FIXTURE_STRICT";
const CI: &str = "CI";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FixtureTier {
    Full,
    Public,
    Lenient,
}

impl FixtureTier {
    pub(super) fn detect() -> Self {
        if std::env::var_os(FIXTURE_ROOT).is_some() {
            Self::Full
        } else if enabled(CI) || enabled(FIXTURE_STRICT) {
            Self::Public
        } else {
            Self::Lenient
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Public => "public",
            Self::Lenient => "lenient",
        }
    }
}

fn enabled(variable: &str) -> bool {
    std::env::var(variable).is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FixtureClass {
    Public,
    LocalOnly,
    Undeclared,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MissingFixture {
    PanicPublic,
    PanicLocalOnly,
    PanicUndeclared,
    SkipLocalOnly,
    SkipUnavailable,
}

pub(super) fn missing_fixture(tier: FixtureTier, class: FixtureClass) -> MissingFixture {
    match (tier, class) {
        (FixtureTier::Full, FixtureClass::Public) => MissingFixture::PanicPublic,
        (FixtureTier::Full, FixtureClass::LocalOnly) => MissingFixture::PanicLocalOnly,
        (FixtureTier::Full, FixtureClass::Undeclared) => MissingFixture::PanicUndeclared,
        (FixtureTier::Public, FixtureClass::Public) => MissingFixture::PanicPublic,
        (FixtureTier::Public, FixtureClass::LocalOnly) => MissingFixture::SkipLocalOnly,
        (FixtureTier::Public, FixtureClass::Undeclared) => MissingFixture::PanicUndeclared,
        (FixtureTier::Lenient, _) => MissingFixture::SkipUnavailable,
    }
}

#[derive(Default)]
struct Coverage {
    public: BTreeSet<String>,
    local_only: BTreeSet<String>,
    skipped: BTreeSet<String>,
}

static COVERAGE: Mutex<Option<Coverage>> = Mutex::new(None);

fn coverage(update: impl FnOnce(&mut Coverage)) {
    let mut state = COVERAGE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    update(state.get_or_insert_with(Coverage::default));
}

pub(super) fn coverage_counts() -> (usize, usize, usize) {
    let mut state = COVERAGE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = state.get_or_insert_with(Coverage::default);
    (
        state.public.len(),
        state.local_only.len(),
        state.skipped.len(),
    )
}

pub(super) fn print_coverage_summary() {
    let (public, local_only, skipped) = coverage_counts();
    println!("fixture tier: {}", FixtureTier::detect().name());
    println!(
        "fixtures: checked={} public={public} local_only={local_only} skipped={skipped}",
        public + local_only
    );
}

fn fixture_manifest() -> Value {
    let file = repository().join("fixtures/manifest.json");
    serde_json::from_slice(
        &std::fs::read(&file).unwrap_or_else(|error| panic!("{}: {error}", file.display())),
    )
    .unwrap_or_else(|error| panic!("{}: {error}", file.display()))
}

fn fixture_root() -> PathBuf {
    std::env::var_os(FIXTURE_ROOT)
        .map(PathBuf::from)
        .unwrap_or_else(|| repository().join("fixtures/cache"))
}

pub(super) fn fixtures(clause: &Value) -> impl Iterator<Item = (&Value, Vec<u8>)> {
    let manifest = fixture_manifest();
    let tier = FixtureTier::detect();
    let root = fixture_root();
    param(clause, "fixtures")
        .as_array()
        .unwrap()
        .iter()
        .filter_map(move |expectation| {
            let digest = expectation["sha256"].as_str().unwrap();
            assert!(clause["sources"]
                .as_array()
                .unwrap()
                .iter()
                .any(|source| source["sha256"] == digest));
            let public = manifest["fixtures"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["sha256"] == digest);
            let local_only = manifest["local_only_fixtures"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["sha256"] == digest);
            let class = match (public.is_some(), local_only.is_some()) {
                (true, false) => FixtureClass::Public,
                (false, true) => FixtureClass::LocalOnly,
                (false, false) => FixtureClass::Undeclared,
                (true, true) => {
                    panic!("Fixture {digest} is declared as both public and local-only")
                }
            };
            let file = match class {
                FixtureClass::Public => root.join(public.unwrap()["path"].as_str().unwrap()),
                FixtureClass::LocalOnly => root.join(local_only.unwrap()["path"].as_str().unwrap()),
                FixtureClass::Undeclared => root.join(format!("extra/{digest}.jpg")),
            };
            let data = match std::fs::read(&file) {
                Ok(data) => data,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    match missing_fixture(tier, class) {
                        MissingFixture::PanicPublic => panic!(
                            "Public fixture {} ({digest}) is declared in fixtures/manifest.json but missing: {error}; run `python3 scripts/fixtures.py --fetch` or set LIBLIVEPHOTO_FIXTURE_ROOT to a complete fixture tree",
                            file.display()
                        ),
                        MissingFixture::PanicLocalOnly => panic!(
                            "Local-only fixture {digest} must be supplied at {} (extra/<sha256>.jpg under LIBLIVEPHOTO_FIXTURE_ROOT); it is not publicly fetchable",
                            file.display()
                        ),
                        MissingFixture::PanicUndeclared => panic!(
                            "Fixture {digest} from {} is not declared in fixtures/manifest.json; add it to `fixtures` (public) or `local_only_fixtures` (local-only)",
                            clause["id"]
                        ),
                        MissingFixture::SkipLocalOnly => {
                            println!("Local-only fixture not supplied {digest} (not published; skipping under public CI policy; set LIBLIVEPHOTO_FIXTURE_ROOT to a full tree to require it)");
                            coverage(|state| {
                                state.skipped.insert(digest.to_owned());
                            });
                            return None;
                        }
                        MissingFixture::SkipUnavailable => {
                            println!("Unavailable fixture {} ({digest})", file.display());
                            coverage(|state| {
                                state.skipped.insert(digest.to_owned());
                            });
                            return None;
                        }
                    }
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
            coverage(|state| match class {
                FixtureClass::Public => {
                    state.public.insert(digest.to_owned());
                }
                FixtureClass::LocalOnly => {
                    state.local_only.insert(digest.to_owned());
                }
                FixtureClass::Undeclared => {}
            });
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
