use crate::bytes::*;
use crate::{common, Oracle, ALGEBRA, BYTE};
use liblivephoto::apple;
use liblivephoto::{
    Input, MediaTime, MotionPhoto, MotionPhotoReadError, PairingPolicy, ParseOptions,
    TargetProfile, UnmappedPolicy, WritePolicy,
};
use liblivephoto_format::isobmff::{
    make_box, make_full_box, make_iinf_box, make_iloc_box, make_infe_box, make_iref_box,
    parse_boxes, parse_meta_box, BoxHeader, IlocEntry, IlocExtent, IrefEntry,
};
use liblivephoto_format::FourCC;
use serde_json::Value;

pub(super) const ORACLES: &[Oracle] = &[
    ("APPLE-REC-001", BYTE, pairing_identifier_recognition),
    ("APPLE-REC-002", BYTE, mebx_still_time_track_required),
    ("APPLE-READ-001", BYTE, exact_elst_media_time_read),
    ("APPLE-READ-002", BYTE, makernote_inline_and_out_of_line_ids),
    ("APPLE-READ-003", BYTE, exact_edited_timeline),
    (
        "APPLE-EDIT-001",
        BYTE,
        remux_replaces_stale_still_time_track,
    ),
    (
        "APPLE-EDIT-002",
        ALGEBRA,
        cross_format_roundtrip_preserves_time_and_media,
    ),
    ("APPLE-SAVE-001", BYTE, apple_pair_write_contract),
    (
        "APPLE-SAVE-002",
        ALGEBRA,
        repeated_remux_preserves_media_and_single_track,
    ),
    ("APPLE-SAVE-003", BYTE, versioned_pvt_package),
];

fn count_still_time_tracks(movie: &[u8]) -> usize {
    let top = parse_boxes(movie, 0..movie.len()).unwrap();
    let moov = top.iter().find(|b| b.kind.as_bytes() == b"moov").unwrap();
    parse_boxes(movie, moov.data_start..moov.data_end)
        .unwrap()
        .into_iter()
        .filter(|b| {
            b.kind.as_bytes() == b"trak"
                && movie[b.box_range()]
                    .windows(b"com.apple.quicktime.still-image-time".len())
                    .any(|w| w == b"com.apple.quicktime.still-image-time")
        })
        .count()
}

const APPLE_MAKERNOTE_PREFIX: &[u8] = b"Apple iOS\0\0\x01MM";
const APPLE_IDENTIFIER_TAG: u16 = 17;
const APPLE_ASCII_TYPE: u16 = 2;
const CONTENT_IDENTIFIER_KEY: &[u8] = b"com.apple.quicktime.content.identifier";
const STILL_IMAGE_TIME_KEY: &[u8] = b"com.apple.quicktime.still-image-time";

fn child_box(data: &[u8], parent: &BoxHeader, kind: &[u8; 4]) -> Option<BoxHeader> {
    parse_boxes(data, parent.data_start..parent.data_end)
        .ok()?
        .into_iter()
        .find(|child| child.kind.as_bytes() == kind)
}

fn require_child(data: &[u8], parent: &BoxHeader, kind: &[u8; 4]) -> BoxHeader {
    child_box(data, parent, kind)
        .unwrap_or_else(|| panic!("missing box {}", String::from_utf8_lossy(kind)))
}

/// Parse a QuickTime meta payload whether or not it carries a full-box header.
fn meta_children(data: &[u8], meta: &BoxHeader) -> Vec<BoxHeader> {
    match parse_boxes(data, meta.data_start..meta.data_end) {
        Ok(children) if !children.is_empty() => children,
        _ => parse_boxes(data, meta.data_start + 4..meta.data_end).unwrap(),
    }
}

fn movie_moov(movie: &[u8]) -> BoxHeader {
    parse_boxes(movie, 0..movie.len())
        .unwrap()
        .into_iter()
        .find(|top| top.kind.as_bytes() == b"moov")
        .expect("movie moov")
}

fn movie_tracks(movie: &[u8]) -> Vec<BoxHeader> {
    let moov = movie_moov(movie);
    parse_boxes(movie, moov.data_start..moov.data_end)
        .unwrap()
        .into_iter()
        .filter(|child| child.kind.as_bytes() == b"trak")
        .collect()
}

fn sample_entry_fourccs(movie: &[u8], track: &BoxHeader) -> Vec<[u8; 4]> {
    let mdia = require_child(movie, track, b"mdia");
    let minf = require_child(movie, &mdia, b"minf");
    let stbl = require_child(movie, &minf, b"stbl");
    let stsd = require_child(movie, &stbl, b"stsd");
    let count = u32::from_be_bytes(
        movie[stsd.data_start + 4..stsd.data_start + 8]
            .try_into()
            .unwrap(),
    );
    let entries = parse_boxes(movie, stsd.data_start + 8..stsd.data_end).unwrap();
    assert_eq!(entries.len(), count as usize, "stsd entry count");
    entries
        .into_iter()
        .map(|entry| {
            let mut fourcc = [0_u8; 4];
            fourcc.copy_from_slice(entry.kind.as_bytes());
            fourcc
        })
        .collect()
}

fn still_time_track(movie: &[u8]) -> BoxHeader {
    movie_tracks(movie)
        .into_iter()
        .find(|track| sample_entry_fourccs(movie, track).contains(b"mebx"))
        .expect("still-image-time mebx track")
}

/// Assert ASCII tag 17 is stored out of line with the exact identifier payload.
fn assert_makernote_out_of_line(still: &[u8], id: &str) {
    let tiff = if still.starts_with(&[0xff, 0xd8]) {
        liblivephoto_format::jpeg_exif_tiff(still)
    } else {
        liblivephoto_format::heif_exif_tiff(still)
    }
    .unwrap()
    .expect("generated still EXIF");
    let note = liblivephoto_format::exif_makernote(&tiff)
        .unwrap()
        .expect("generated still MakerNote");
    assert!(
        note.starts_with(APPLE_MAKERNOTE_PREFIX),
        "Apple MakerNote prefix"
    );
    let entry_count = u16::from_be_bytes(note[14..16].try_into().unwrap());
    assert_eq!(entry_count, 1, "single Apple pairing entry");
    let entry = &note[16..28];
    assert_eq!(
        u16::from_be_bytes(entry[0..2].try_into().unwrap()),
        APPLE_IDENTIFIER_TAG,
        "MakerApple tag 17"
    );
    assert_eq!(
        u16::from_be_bytes(entry[2..4].try_into().unwrap()),
        APPLE_ASCII_TYPE,
        "tag 17 ASCII type"
    );
    let count = u32::from_be_bytes(entry[4..8].try_into().unwrap());
    assert_eq!(
        usize::try_from(count).unwrap(),
        id.len() + 1,
        "tag 17 component count includes the NUL"
    );
    assert!(
        count > 4,
        "a conformant writer must not store {id:?} inline (count {count})"
    );
    assert_eq!(
        u32::from_be_bytes(note[28..32].try_into().unwrap()),
        0,
        "single MakerNote IFD"
    );
    let offset = usize::try_from(u32::from_be_bytes(entry[8..12].try_into().unwrap())).unwrap();
    let end = offset + usize::try_from(count).unwrap();
    assert!(offset >= 32 && end <= note.len(), "out-of-line value range");
    assert_eq!(
        &note[offset..offset + id.len()],
        id.as_bytes(),
        "tag 17 value"
    );
    assert_eq!(note[offset + id.len()], 0, "tag 17 value NUL terminator");
}

/// Build a still whose tag 17 value is inline, as an external writer may.
fn still_with_inline_apple_identifier(id: &str) -> Vec<u8> {
    assert!(
        !id.is_empty() && id.len() < 4,
        "inline helper needs a 1-3 byte id"
    );
    let mut note = APPLE_MAKERNOTE_PREFIX.to_vec();
    note.extend_from_slice(&1_u16.to_be_bytes());
    note.extend_from_slice(&APPLE_IDENTIFIER_TAG.to_be_bytes());
    note.extend_from_slice(&APPLE_ASCII_TYPE.to_be_bytes());
    note.extend_from_slice(&u32::try_from(id.len() + 1).unwrap().to_be_bytes());
    let mut inline = [0_u8; 4];
    inline[..id.len()].copy_from_slice(id.as_bytes());
    note.extend_from_slice(&inline);
    note.extend_from_slice(&0_u32.to_be_bytes());
    let tiff = liblivephoto_format::replace_exif_makernote(None, &note).unwrap();
    let payload = [b"Exif\0\0".as_slice(), tiff.as_slice()].concat();
    [JPEG[..2].to_vec(), app(0xe1, &payload), vec![0xff, 0xd9]].concat()
}

/// Assert the movie meta keys/ilst carry the exact content identifier bytes.
fn assert_movie_identifier_bytes(movie: &[u8], id: &str) {
    let moov = movie_moov(movie);
    let meta = require_child(movie, &moov, b"meta");
    let children = meta_children(movie, &meta);
    let keys = children
        .iter()
        .find(|child| child.kind.as_bytes() == b"keys")
        .expect("keys box");
    let key_count = u32::from_be_bytes(
        movie[keys.data_start + 4..keys.data_start + 8]
            .try_into()
            .unwrap(),
    );
    assert_eq!(key_count, 1, "single mdta key");
    let key_boxes = parse_boxes(movie, keys.data_start + 8..keys.data_end).unwrap();
    assert_eq!(key_boxes.len(), 1, "single mdta key atom");
    assert_eq!(key_boxes[0].kind.as_bytes(), b"mdta", "mdta key atom kind");
    assert_eq!(
        &movie[key_boxes[0].data_start..key_boxes[0].data_end],
        CONTENT_IDENTIFIER_KEY,
        "exact mdta key name"
    );
    let ilst = children
        .iter()
        .find(|child| child.kind.as_bytes() == b"ilst")
        .expect("ilst box");
    let items = parse_boxes(movie, ilst.data_start..ilst.data_end).unwrap();
    assert_eq!(items.len(), 1, "single metadata value");
    assert_eq!(
        items[0].kind.as_bytes(),
        &[0, 0, 0, 1],
        "content identifier item"
    );
    let values = parse_boxes(movie, items[0].data_start..items[0].data_end).unwrap();
    assert_eq!(values.len(), 1, "single data box");
    assert_eq!(
        &movie[values[0].data_start..values[0].data_start + 4],
        &[0, 0, 0, 1],
        "data type 1 (UTF-8)"
    );
    assert_eq!(
        &movie[values[0].data_start + 4..values[0].data_start + 8],
        &[0, 0, 0, 0],
        "empty locale"
    );
    assert_eq!(
        &movie[values[0].data_start + 8..values[0].data_end],
        id.as_bytes(),
        "content identifier value"
    );
}

/// Assert the still-image-time mebx sample entry and its exact key bytes.
fn assert_still_time_entry_bytes(movie: &[u8]) {
    let track = still_time_track(movie);
    let entries = sample_entry_fourccs(movie, &track);
    assert_eq!(entries, vec![*b"mebx"], "mebx sample entry");
    let raw = &movie[track.box_range()];
    let occurrences = raw
        .windows(STILL_IMAGE_TIME_KEY.len())
        .filter(|window| *window == STILL_IMAGE_TIME_KEY)
        .count();
    assert_eq!(occurrences, 1, "exact still-image-time key bytes");
}

/// Assert the version-0 edit list duration/media_time words of the marker track.
fn assert_still_time_elst_bytes(movie: &[u8], empty_ticks: u32, marker_ticks: u32) {
    let track = still_time_track(movie);
    let edts = require_child(movie, &track, b"edts");
    let elst = require_child(movie, &edts, b"elst");
    assert_eq!(movie[elst.data_start], 0, "elst version 0");
    let count = u32::from_be_bytes(
        movie[elst.data_start + 4..elst.data_start + 8]
            .try_into()
            .unwrap(),
    );
    assert_eq!(count, 2, "empty edit plus the still-image edit");
    let empty = elst.data_start + 8;
    let marker = empty + 12;
    assert_eq!(
        u32::from_be_bytes(movie[empty..empty + 4].try_into().unwrap()),
        empty_ticks,
        "empty-edit duration"
    );
    assert_eq!(
        i32::from_be_bytes(movie[empty + 4..empty + 8].try_into().unwrap()),
        -1,
        "empty-edit media_time"
    );
    assert_eq!(
        u32::from_be_bytes(movie[marker..marker + 4].try_into().unwrap()),
        marker_ticks,
        "still-image-edit duration"
    );
    assert_eq!(
        i32::from_be_bytes(movie[marker + 4..marker + 8].try_into().unwrap()),
        0,
        "still-image-edit media_time"
    );
    assert_eq!(
        &movie[empty + 8..empty + 12],
        &[0, 1, 0, 0],
        "empty-edit rate"
    );
    assert_eq!(
        &movie[marker + 8..marker + 12],
        &[0, 1, 0, 0],
        "still-image-edit rate"
    );
    assert_eq!(elst.data_end - empty, 24, "exactly two version-0 entries");
}

fn still_time_chunk(movie: &[u8], track: &BoxHeader) -> (usize, usize) {
    let mdia = require_child(movie, track, b"mdia");
    let minf = require_child(movie, &mdia, b"minf");
    let stbl = require_child(movie, &minf, b"stbl");
    let tables = parse_boxes(movie, stbl.data_start..stbl.data_end).unwrap();
    let stsz = tables
        .iter()
        .find(|table| table.kind.as_bytes() == b"stsz")
        .expect("stsz");
    assert_eq!(
        u32::from_be_bytes(
            movie[stsz.data_start + 8..stsz.data_start + 12]
                .try_into()
                .unwrap()
        ),
        1,
        "single metadata sample"
    );
    let size = u32::from_be_bytes(
        movie[stsz.data_start + 4..stsz.data_start + 8]
            .try_into()
            .unwrap(),
    ) as usize;
    let offsets = tables
        .iter()
        .find(|table| table.kind.as_bytes() == b"stco" || table.kind.as_bytes() == b"co64")
        .expect("chunk offset table");
    assert_eq!(
        u32::from_be_bytes(
            movie[offsets.data_start + 4..offsets.data_start + 8]
                .try_into()
                .unwrap()
        ),
        1,
        "single metadata chunk"
    );
    let offset = if offsets.kind.as_bytes() == b"stco" {
        u32::from_be_bytes(
            movie[offsets.data_start + 8..offsets.data_start + 12]
                .try_into()
                .unwrap(),
        ) as usize
    } else {
        let raw: [u8; 8] = movie[offsets.data_start + 8..offsets.data_start + 16]
            .try_into()
            .unwrap();
        usize::try_from(u64::from_be_bytes(raw)).unwrap()
    };
    (offset, size)
}

/// A HEIF still with a primary image item and a primary XMP mime item.
fn heif_still_with_xmp(xmp: &[u8]) -> Vec<u8> {
    let ftyp = make_box(FourCC::new(*b"ftyp"), b"heic\0\0\0\0mif1heic").unwrap();
    let hdlr = make_full_box(
        FourCC::new(*b"hdlr"),
        0,
        0,
        &[vec![0; 4], b"pict".to_vec(), vec![0; 13]].concat(),
    )
    .unwrap();
    let pitm = make_full_box(FourCC::new(*b"pitm"), 0, 0, &1_u16.to_be_bytes()).unwrap();
    let image_infe = make_infe_box(1, FourCC::new(*b"hvc1"), 0).unwrap();
    let mut xmp_infe_payload = 2_u16.to_be_bytes().to_vec();
    xmp_infe_payload.extend_from_slice(&0_u16.to_be_bytes());
    xmp_infe_payload.extend_from_slice(b"mime");
    xmp_infe_payload.extend_from_slice(b"application/rdf+xml\0");
    let xmp_infe = make_full_box(FourCC::new(*b"infe"), 2, 0, &xmp_infe_payload).unwrap();
    let iinf = make_iinf_box(0, &[image_infe, xmp_infe]).unwrap();
    let iref = make_iref_box(
        0,
        &[IrefEntry {
            kind: FourCC::new(*b"cdsc"),
            from_item_id: 2,
            to_item_ids: vec![1],
        }],
    )
    .unwrap();
    let ipco = make_box(FourCC::new(*b"ipco"), &[]).unwrap();
    let ipma = make_full_box(FourCC::new(*b"ipma"), 0, 0, &0_u32.to_be_bytes()).unwrap();
    let iprp = make_box(FourCC::new(*b"iprp"), &[ipco, ipma].concat()).unwrap();
    let image_payload = b"synthetic-hevc-primary";
    let build_meta = |image_offset: u64, xmp_offset: u64| {
        let iloc = make_iloc_box(
            0,
            4,
            4,
            0,
            0,
            &[
                IlocEntry {
                    item_id: 1,
                    construction_method: 0,
                    data_reference_index: 0,
                    base_offset: 0,
                    extents: vec![IlocExtent {
                        index: None,
                        offset: image_offset,
                        length: image_payload.len() as u64,
                    }],
                },
                IlocEntry {
                    item_id: 2,
                    construction_method: 0,
                    data_reference_index: 0,
                    base_offset: 0,
                    extents: vec![IlocExtent {
                        index: None,
                        offset: xmp_offset,
                        length: xmp.len() as u64,
                    }],
                },
            ],
        )
        .unwrap();
        make_full_box(
            FourCC::new(*b"meta"),
            0,
            0,
            &[
                hdlr.clone(),
                pitm.clone(),
                iinf.clone(),
                iref.clone(),
                iprp.clone(),
                iloc,
            ]
            .concat(),
        )
        .unwrap()
    };
    let provisional = build_meta(0, 0);
    let image_offset = (ftyp.len() + provisional.len() + 8) as u64;
    let meta = build_meta(image_offset, image_offset + image_payload.len() as u64);
    let mdat = make_box(
        FourCC::new(*b"mdat"),
        &[image_payload.as_slice(), xmp].concat(),
    )
    .unwrap();
    [ftyp, meta, mdat].concat()
}

/// Read the primary XMP payload of a HEIF still through its item location.
fn heif_primary_xmp(still: &[u8]) -> Vec<u8> {
    let top = parse_boxes(still, 0..still.len()).unwrap();
    let metas: Vec<_> = top
        .into_iter()
        .filter(|item| item.kind.as_bytes() == b"meta")
        .collect();
    assert_eq!(metas.len(), 1, "single top-level meta box");
    let parsed = parse_meta_box(still, &metas[0]).unwrap();
    let mime = parsed
        .iinf
        .entries
        .iter()
        .find(|item| {
            item.item_type == Some(FourCC::new(*b"mime"))
                && still[item.box_range.clone()]
                    .windows(b"application/rdf+xml\0".len())
                    .any(|window| window == b"application/rdf+xml\0")
        })
        .expect("primary XMP mime item");
    let entry = parsed
        .iloc
        .entries
        .iter()
        .find(|entry| entry.item_id == mime.item_id)
        .expect("primary XMP item location");
    liblivephoto_format::exif::read_item_payload(still, entry, parsed.idat.as_ref()).unwrap()
}

/// Rename a mebx sample entry to junk without changing any byte count.
fn rename_mebx_to_junk(movie: &[u8]) -> Vec<u8> {
    let mut renamed = movie.to_vec();
    let positions: Vec<_> = renamed
        .windows(b"mebx".len())
        .enumerate()
        .filter(|(_, window)| *window == b"mebx")
        .map(|(index, _)| index)
        .collect();
    assert_eq!(positions.len(), 1, "one mebx sample entry");
    renamed[positions[0]..positions[0] + 4].copy_from_slice(b"junk");
    renamed
}

/// Locate the meta-handler track that looks like a marker but is not one.
fn junk_marker_track(movie: &[u8]) -> BoxHeader {
    movie_tracks(movie)
        .into_iter()
        .find(|track| {
            let raw = &movie[track.box_range()];
            !sample_entry_fourccs(movie, track).contains(b"mebx")
                && raw
                    .windows(STILL_IMAGE_TIME_KEY.len())
                    .any(|window| window == STILL_IMAGE_TIME_KEY)
        })
        .expect("retained non-mebx marker-looking track")
}

fn build_apple_pair(still: &[u8], movie: &[u8], id: &str, time: MediaTime) -> (Vec<u8>, Vec<u8>) {
    let source = MotionPhoto::parse(
        Input::Parts {
            still,
            movie,
            presentation: Some(time),
        },
        ParseOptions::strict(),
    )
    .unwrap();
    let out = source
        .plan(
            TargetProfile::ApplePair,
            WritePolicy {
                pairing: PairingPolicy::Set(id.into()),
                unmapped: UnmappedPolicy::PreserveSidecars,
            },
        )
        .execute()
        .unwrap();
    (out.files[0].bytes.clone(), out.files[1].bytes.clone())
}

fn minimal_heif_still() -> Vec<u8> {
    let ftyp = make_box(FourCC::new(*b"ftyp"), b"heic\0\0\0\0mif1heic").unwrap();
    let hdlr = make_full_box(
        FourCC::new(*b"hdlr"),
        0,
        0,
        &[vec![0; 4], b"pict".to_vec(), vec![0; 13]].concat(),
    )
    .unwrap();
    let pitm = make_full_box(FourCC::new(*b"pitm"), 0, 0, &1_u16.to_be_bytes()).unwrap();
    let infe = make_full_box(FourCC::new(*b"infe"), 2, 0, b"\0\x01\0\0hvc1\0").unwrap();
    let iinf = make_iinf_box(0, &[infe]).unwrap();
    let ipco = make_box(FourCC::new(*b"ipco"), &[]).unwrap();
    let ipma = make_full_box(FourCC::new(*b"ipma"), 0, 0, &0_u32.to_be_bytes()).unwrap();
    let iprp = make_box(FourCC::new(*b"iprp"), &[ipco, ipma].concat()).unwrap();
    let image_payload = b"synthetic-hevc-primary";
    let build_meta = |offset: u64| {
        let iloc = make_iloc_box(
            0,
            4,
            4,
            0,
            0,
            &[IlocEntry {
                item_id: 1,
                construction_method: 0,
                data_reference_index: 0,
                base_offset: 0,
                extents: vec![IlocExtent {
                    index: None,
                    offset,
                    length: image_payload.len() as u64,
                }],
            }],
        )
        .unwrap();
        make_full_box(
            FourCC::new(*b"meta"),
            0,
            0,
            &[hdlr.clone(), pitm.clone(), iinf.clone(), iprp.clone(), iloc].concat(),
        )
        .unwrap()
    };
    let provisional = build_meta(0);
    let mdat_payload_offset = (ftyp.len() + provisional.len() + 8) as u64;
    let meta = build_meta(mdat_payload_offset);
    let mdat = make_box(FourCC::new(*b"mdat"), image_payload).unwrap();
    [ftyp, meta, mdat].concat()
}

fn synthetic_ultrahdr_android_jpeg(movie: &[u8], time_us: i64) -> Vec<u8> {
    let gainmap_jpeg = b"\xff\xd8\xff\xfe\x00\x0aGAINMAP!\xff\xd9";
    let gainmap_item = format!(
        r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="GainMap" Item:Length="{}" Item:Padding="0"/></rdf:li>"#,
        gainmap_jpeg.len()
    );
    let xmp_xml = common::xmp(movie.len(), time_us, &gainmap_item).replace(
        "Camera:MotionPhoto=\"1\"",
        "xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\" hdrgm:Version=\"1.0\" Camera:MotionPhoto=\"1\"",
    );
    let xmp_seg = app(0xe1, &[ADOBE, xmp_xml.as_bytes()].concat());
    let build_mpf = |primary_len: u32, gainmap_rel_offset: u32| {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"MM\0*\0\0\0\x08");
        tiff.extend_from_slice(&3_u16.to_be_bytes());
        tiff.extend_from_slice(&[0xb0, 0x00, 0, 7, 0, 0, 0, 4]);
        tiff.extend_from_slice(b"0100");
        tiff.extend_from_slice(&[0xb0, 0x01, 0, 4, 0, 0, 0, 1, 0, 0, 0, 2]);
        tiff.extend_from_slice(&[0xb0, 0x02, 0, 7, 0, 0, 0, 32, 0, 0, 0, 50]);
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        // Entry 0: Primary
        tiff.extend_from_slice(&0x0003_0000_u32.to_be_bytes());
        tiff.extend_from_slice(&primary_len.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        // Entry 1: GainMap
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        tiff.extend_from_slice(&(gainmap_jpeg.len() as u32).to_be_bytes());
        tiff.extend_from_slice(&gainmap_rel_offset.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        app(0xe2, &[b"MPF\0".as_slice(), &tiff].concat())
    };
    let provisional_mpf = build_mpf(0, 0);
    let mpf_tiff_base = 2 + xmp_seg.len() + 4 + 4;
    let primary_len = 2 + xmp_seg.len() + provisional_mpf.len() + 2;
    let gainmap_rel_offset = (primary_len - mpf_tiff_base) as u32;
    let mpf_seg = build_mpf(primary_len as u32, gainmap_rel_offset);
    let still = [
        b"\xff\xd8".as_slice(),
        &xmp_seg,
        &mpf_seg,
        b"\xff\xd9",
        gainmap_jpeg,
    ]
    .concat();
    [still.as_slice(), movie].concat()
}

fn upgrade_mebx_to_elst_v1_and_co64(movie: &[u8]) -> Vec<u8> {
    let top = parse_boxes(movie, 0..movie.len()).unwrap();
    let moov = top.iter().find(|b| b.kind.as_bytes() == b"moov").unwrap();
    let mut new_moov_body = Vec::new();
    for child in parse_boxes(movie, moov.data_start..moov.data_end).unwrap() {
        let raw = &movie[child.box_range()];
        if child.kind.as_bytes() != b"trak"
            || !raw
                .windows(b"com.apple.quicktime.still-image-time".len())
                .any(|w| w == b"com.apple.quicktime.still-image-time")
        {
            new_moov_body.extend_from_slice(raw);
            continue;
        }
        let mut trak_body = Vec::new();
        for tchild in parse_boxes(movie, child.data_start..child.data_end).unwrap() {
            if tchild.kind.as_bytes() == b"edts" {
                let elst = parse_boxes(movie, tchild.data_start..tchild.data_end)
                    .unwrap()
                    .remove(0);
                let count = u32::from_be_bytes(
                    movie[elst.data_start + 4..elst.data_start + 8]
                        .try_into()
                        .unwrap(),
                );
                let mut v1_payload = count.to_be_bytes().to_vec();
                for i in 0..count as usize {
                    let e = elst.data_start + 8 + i * 12;
                    let dur = u64::from(u32::from_be_bytes(movie[e..e + 4].try_into().unwrap()));
                    let mtime =
                        i64::from(i32::from_be_bytes(movie[e + 4..e + 8].try_into().unwrap()));
                    v1_payload.extend_from_slice(&dur.to_be_bytes());
                    v1_payload.extend_from_slice(&mtime.to_be_bytes());
                    v1_payload.extend_from_slice(&movie[e + 8..e + 12]);
                }
                let elst_v1 = make_full_box(FourCC::new(*b"elst"), 1, 0, &v1_payload).unwrap();
                trak_body.extend_from_slice(&make_box(FourCC::new(*b"edts"), &elst_v1).unwrap());
            } else if tchild.kind.as_bytes() == b"mdia" {
                let mut mdia_body = Vec::new();
                for mchild in parse_boxes(movie, tchild.data_start..tchild.data_end).unwrap() {
                    if mchild.kind.as_bytes() != b"minf" {
                        mdia_body.extend_from_slice(&movie[mchild.box_range()]);
                        continue;
                    }
                    let mut minf_body = Vec::new();
                    for ichild in parse_boxes(movie, mchild.data_start..mchild.data_end).unwrap() {
                        if ichild.kind.as_bytes() != b"stbl" {
                            minf_body.extend_from_slice(&movie[ichild.box_range()]);
                            continue;
                        }
                        let mut stbl_body = Vec::new();
                        for schild in
                            parse_boxes(movie, ichild.data_start..ichild.data_end).unwrap()
                        {
                            if schild.kind.as_bytes() == b"stco" {
                                let off = u64::from(u32::from_be_bytes(
                                    movie[schild.data_start + 8..schild.data_start + 12]
                                        .try_into()
                                        .unwrap(),
                                ));
                                let mut co64_payload = 1_u32.to_be_bytes().to_vec();
                                co64_payload.extend_from_slice(&off.to_be_bytes());
                                stbl_body.extend_from_slice(
                                    &make_full_box(FourCC::new(*b"co64"), 0, 0, &co64_payload)
                                        .unwrap(),
                                );
                            } else {
                                stbl_body.extend_from_slice(&movie[schild.box_range()]);
                            }
                        }
                        minf_body.extend_from_slice(
                            &make_box(FourCC::new(*b"stbl"), &stbl_body).unwrap(),
                        );
                    }
                    mdia_body
                        .extend_from_slice(&make_box(FourCC::new(*b"minf"), &minf_body).unwrap());
                }
                trak_body.extend_from_slice(&make_box(FourCC::new(*b"mdia"), &mdia_body).unwrap());
            } else {
                trak_body.extend_from_slice(&movie[tchild.box_range()]);
            }
        }
        new_moov_body.extend_from_slice(&make_box(FourCC::new(*b"trak"), &trak_body).unwrap());
    }
    let new_moov = make_box(FourCC::new(*b"moov"), &new_moov_body).unwrap();
    let mut out = Vec::new();
    for b in &top {
        if b.kind.as_bytes() == b"moov" {
            out.extend_from_slice(&new_moov);
        } else {
            out.extend_from_slice(&movie[b.box_range()]);
        }
    }
    out
}

fn pairing_identifier_recognition(_clause: &Value) {
    let movie = common::movie(1000, 1);
    let time = MediaTime::new(250, 1000).unwrap();
    let (still, mov) = build_apple_pair(JPEG, &movie, "APPLE-PAIR-001", time);
    let parsed = MotionPhoto::parse(
        Input::ApplePair {
            still: &still,
            movie: &mov,
        },
        ParseOptions::strict(),
    )
    .unwrap();
    assert_eq!(parsed.presentation_time(), Some(time));

    let (_, other_mov) = build_apple_pair(JPEG, &movie, "DIFFERENT-PAIR", time);
    assert!(MotionPhoto::parse(
        Input::ApplePair {
            still: &still,
            movie: &other_mov,
        },
        ParseOptions::strict(),
    )
    .is_err());
}

fn mebx_still_time_track_required(clause: &Value) {
    let handler = string(clause, "handler");
    let sample_entry = string(clause, "sample_entry");
    let still_time_key = string(clause, "still_time_key");
    assert_eq!(handler, "meta");
    assert_eq!(sample_entry, "mebx");
    assert_eq!(still_time_key.as_bytes(), STILL_IMAGE_TIME_KEY);

    let movie = common::movie(1000, 1);
    let time = MediaTime::new(300, 1000).unwrap();
    let valid = apple::remux_movie(&movie, "PAIR-CASE", time).unwrap();
    assert_eq!(apple::read_presentation(&valid).unwrap(), Some(time));

    // A size-preserving rename of the declared key must not resolve a still time.
    let mut renamed_key = valid.clone();
    let pos = renamed_key
        .windows(still_time_key.len())
        .position(|window| window == still_time_key.as_bytes())
        .expect("still-image-time key bytes");
    let mut replacement = still_time_key.as_bytes().to_vec();
    replacement[0] = b'X';
    renamed_key[pos..pos + still_time_key.len()].copy_from_slice(&replacement);
    assert_eq!(renamed_key.len(), valid.len(), "size-preserving key rename");
    assert_eq!(
        apple::read_presentation(&renamed_key).unwrap(),
        None,
        "renamed still-image-time key is not recognized"
    );

    // Mutate the metadata track's handler from "meta" to "text" (mirrors wrong-handler probe).
    let mut wrong_handler = valid.clone();
    let pos = wrong_handler
        .windows(b"mhlrmetaappl".len())
        .position(|w| w == b"mhlrmetaappl")
        .unwrap();
    wrong_handler[pos + 4..pos + 8].copy_from_slice(b"text");
    assert_eq!(apple::read_presentation(&wrong_handler).unwrap(), None);

    // Base movie without any mebx marker track yields None.
    assert_eq!(apple::read_presentation(&movie).unwrap(), None);
}

fn exact_elst_media_time_read(clause: &Value) {
    let ticks = number(clause, "ticks") as i64;
    let timescale = number(clause, "timescale") as u32;
    let time = MediaTime::new(ticks, timescale).unwrap();
    let movie = common::movie(1000, 1);
    // elst v0 + stco
    let remuxed = apple::remux_movie(&movie, "PAIR-CASE", time).unwrap();
    assert_eq!(apple::read_presentation(&remuxed).unwrap(), Some(time));
    // elst v1 + co64
    let v1_co64 = upgrade_mebx_to_elst_v1_and_co64(&remuxed);
    assert!(v1_co64.windows(4).any(|w| w == b"co64"));
    assert_eq!(apple::read_presentation(&v1_co64).unwrap(), Some(time));
}

fn makernote_inline_and_out_of_line_ids(clause: &Value) {
    let movie = common::movie(1000, 1);
    let time = MediaTime::new(100, 1000).unwrap();
    // The reader still decodes inline values that conformant external writers
    // may produce, even though the platform decoder mis-reads them.
    for id in param(clause, "inline_ids").as_array().unwrap() {
        let id = id.as_str().unwrap();
        let still = still_with_inline_apple_identifier(id);
        assert_eq!(
            apple::read_still_identifier(&still).unwrap().as_deref(),
            Some(id),
            "inline MakerApple ID {id}"
        );
    }
    // Generated pairs must decode out-of-line identifiers exactly.
    for id in param(clause, "out_of_line_ids").as_array().unwrap() {
        let id = id.as_str().unwrap();
        let (still, _) = build_apple_pair(JPEG, &movie, id, time);
        assert_makernote_out_of_line(&still, id);
        assert_eq!(
            apple::read_still_identifier(&still).unwrap().as_deref(),
            Some(id),
            "out-of-line MakerApple ID {id}"
        );
    }
    let source = MotionPhoto::parse(
        Input::Parts {
            still: JPEG,
            movie: &movie,
            presentation: Some(time),
        },
        ParseOptions::strict(),
    )
    .unwrap();
    for bad in ["", "é中"] {
        assert!(source
            .plan(
                TargetProfile::ApplePair,
                WritePolicy {
                    pairing: PairingPolicy::Set(bad.into()),
                    unmapped: UnmappedPolicy::PreserveSidecars,
                },
            )
            .execute()
            .is_err());
    }
}

fn exact_edited_timeline(clause: &Value) {
    let movie = common::movie(1000, 1);
    let time = MediaTime::new(215287, 500000).unwrap();
    let (still, valid) = build_apple_pair(JPEG, &movie, "PAIR-CASE", time);

    let mut no_edts = valid.clone();
    let edts_pos = no_edts.windows(4).position(|w| w == b"edts").unwrap();
    no_edts[edts_pos..edts_pos + 4].copy_from_slice(b"free");
    assert_eq!(
        apple::read_presentation(&no_edts).unwrap(),
        MediaTime::new(0, number(clause, "media_timescale") as u32)
    );

    let elst = valid.windows(4).position(|w| w == b"elst").unwrap();
    let mut empty_zero_rate = valid.clone();
    empty_zero_rate[elst + 20..elst + 24].fill(0);
    assert_eq!(
        apple::read_presentation(&empty_zero_rate).unwrap(),
        Some(time)
    );

    let mut zero_rate = valid.clone();
    zero_rate[elst + 32..elst + 36].fill(0);
    assert!(apple::read_presentation(&zero_rate).is_err());

    let shifted_value = number(clause, "shifted_ticks") as i64;
    let shifted_scale = number(clause, "shifted_timescale") as u32;
    let mut shifted = valid.clone();
    shifted[elst + 28..elst + 32].copy_from_slice(&1_i32.to_be_bytes());
    assert_eq!(
        apple::read_presentation(&shifted).unwrap(),
        MediaTime::new(shifted_value, shifted_scale)
    );

    let track = still_time_track(&valid);
    let (offset, _) = still_time_chunk(&valid, &track);
    let mut broken = valid.clone();
    broken[offset + 4..offset + 8].copy_from_slice(&7_u32.to_be_bytes());
    assert!(apple::read_presentation(&broken).is_err());
    let mut no_video = valid;
    let pos = no_video
        .windows(b"vide".len())
        .position(|w| w == b"vide")
        .unwrap();
    no_video[pos..pos + 4].copy_from_slice(b"text");
    assert!(MotionPhoto::parse(
        Input::ApplePair {
            still: &still,
            movie: &no_video
        },
        ParseOptions::strict(),
    )
    .is_err());
}

fn remux_replaces_stale_still_time_track(clause: &Value) {
    let first_id = string(clause, "first_id");
    let second_id = string(clause, "second_id");
    let scale = number(clause, "timescale") as u32;
    let t1 = MediaTime::new(number(clause, "first_ticks") as i64, scale).unwrap();
    let t2 = MediaTime::new(number(clause, "second_ticks") as i64, scale).unwrap();

    let source = common::movie(1000, 1);
    let orig_media = apple::media_payloads(&source).unwrap();
    let first = apple::remux_movie(&source, first_id, t1).unwrap();
    let second = apple::remux_movie(&first, second_id, t2).unwrap();

    assert_eq!(count_still_time_tracks(&second), 1);
    assert_eq!(
        apple::read_movie_identifier(&second).unwrap().as_deref(),
        Some(second_id)
    );
    assert_eq!(apple::read_presentation(&second).unwrap(), Some(t2));
    assert_eq!(apple::media_payloads(&second).unwrap(), orig_media);

    // A meta-handler track that carries the still-image-time key with a non-mebx
    // sample entry is not a still-image-time track. Remux must neither remove the
    // track nor free the sample mdat that the retained chunk table references.
    let marker_source = apple::remux_movie(&common::movie(1000, 1), "PREDICATE-BASE", t1).unwrap();
    let marker_track = still_time_track(&marker_source);
    let (marker_offset, marker_size) = still_time_chunk(&marker_source, &marker_track);
    let marker_payload = marker_source[marker_offset..marker_offset + marker_size].to_vec();
    assert_eq!(
        marker_payload,
        vec![0, 0, 0, 9, 0, 0, 0, 1, 0],
        "writer marker sample"
    );
    let junk_source = rename_mebx_to_junk(&marker_source);
    let junk_track = junk_marker_track(&junk_source);
    let junk_bytes = junk_source[junk_track.box_range()].to_vec();
    let (junk_offset, junk_size) = still_time_chunk(&junk_source, &junk_track);
    assert_eq!((junk_offset, junk_size), (marker_offset, marker_size));
    let remuxed = apple::remux_movie(&junk_source, "PREDICATE-NEXT", t2).unwrap();
    let preserved = junk_marker_track(&remuxed);
    assert_eq!(
        remuxed[preserved.box_range()],
        junk_bytes[..],
        "non-mebx marker-looking track is retained intact"
    );
    let (offset, size) = still_time_chunk(&remuxed, &preserved);
    assert_eq!(
        (offset, size),
        (marker_offset, marker_size),
        "retained chunk offset is unchanged"
    );
    assert_eq!(
        &remuxed[offset..offset + size],
        &marker_payload[..],
        "referenced sample mdat payload is preserved"
    );
    assert!(apple::media_payloads(&remuxed)
        .unwrap()
        .contains(&marker_payload));
}

fn cross_format_roundtrip_preserves_time_and_media(clause: &Value) {
    let time_us = number(clause, "time_us") as i64;
    let expected_time = MediaTime::new(time_us, 1_000_000).unwrap();
    let movie = common::movie(1000, 1);
    let orig_media = apple::media_payloads(&movie).unwrap();

    // Test synthetic UltraHDR GainMap JPEG -> ApplePair -> AndroidJpeg round-trip.
    let uhdr_android = synthetic_ultrahdr_android_jpeg(&movie, time_us);
    let parsed_android = strict(&uhdr_android);
    let apple_out = parsed_android
        .plan(
            TargetProfile::ApplePair,
            WritePolicy {
                pairing: PairingPolicy::Set("ROUNDTRIP-PAIR".into()),
                unmapped: UnmappedPolicy::PreserveSidecars,
            },
        )
        .execute()
        .unwrap();
    let still_file = &apple_out.files[0];
    let mov_file = &apple_out.files[1];

    // GainMap MPF & XMP must survive Android -> ApplePair conversion.
    verify_gain_map_edit(parsed_android.still_bytes().unwrap(), &still_file.bytes);

    let parsed_apple = MotionPhoto::parse(
        Input::ApplePair {
            still: &still_file.bytes,
            movie: &mov_file.bytes,
        },
        ParseOptions::strict(),
    )
    .unwrap();
    assert!(parsed_apple
        .presentation_time()
        .unwrap()
        .equivalent(expected_time));
    assert_eq!(apple::media_payloads(&mov_file.bytes).unwrap(), orig_media);

    let back_android = write_android(&parsed_apple);
    let parsed_back = strict(&back_android);
    verify_gain_map_edit(
        parsed_android.still_bytes().unwrap(),
        parsed_back.still_bytes().unwrap(),
    );
    assert!(parsed_back
        .presentation_time()
        .unwrap()
        .equivalent(expected_time));
    assert_eq!(
        apple::media_payloads(parsed_back.motion_video_bytes().unwrap()).unwrap(),
        orig_media
    );
}

fn apple_pair_write_contract(clause: &Value) {
    let brand = string(clause, "brand");
    let timescale = number(clause, "timescale") as u32;
    let ticks = number(clause, "ticks") as u32;
    let marker_ticks = number(clause, "marker_ticks") as u32;
    let time = MediaTime::new(i64::from(ticks), timescale).unwrap();
    let movie = common::movie(timescale, 1);
    let heif = minimal_heif_still();
    for id in param(clause, "out_of_line_ids").as_array().unwrap() {
        let id = id.as_str().unwrap();
        for still_input in [JPEG, heif.as_slice()] {
            let (still, mov) = build_apple_pair(still_input, &movie, id, time);
            assert_eq!(&mov[8..12], brand.as_bytes(), "ftyp major brand");
            // Raw byte coverage: tag 17, mdta, mebx sample entry, and exact elst ticks.
            assert_makernote_out_of_line(&still, id);
            assert_movie_identifier_bytes(&mov, id);
            assert_still_time_entry_bytes(&mov);
            assert_still_time_elst_bytes(&mov, ticks, marker_ticks);
            assert_eq!(
                apple::read_still_identifier(&still).unwrap().as_deref(),
                Some(id)
            );
            assert_eq!(
                apple::read_movie_identifier(&mov).unwrap().as_deref(),
                Some(id)
            );
            assert_eq!(apple::read_presentation(&mov).unwrap(), Some(time));
            assert_eq!(count_still_time_tracks(&mov), 1);
        }
    }
    // A 1..=3 character identifier cannot be stored out-of-line (TIFF keeps at
    // most 4 bytes inline), and inline tag 17 values are mis-decoded by the
    // platform. The writer must reject them instead of emitting a broken pair.
    for id in param(clause, "rejected_ids").as_array().unwrap() {
        let id = id.as_str().unwrap();
        for still_input in [JPEG, heif.as_slice()] {
            let source = MotionPhoto::parse(
                Input::Parts {
                    still: still_input,
                    movie: &movie,
                    presentation: Some(time),
                },
                ParseOptions::strict(),
            )
            .unwrap();
            let error = source
                .plan(
                    TargetProfile::ApplePair,
                    WritePolicy {
                        pairing: PairingPolicy::Set(id.into()),
                        unmapped: UnmappedPolicy::PreserveSidecars,
                    },
                )
                .execute()
                .unwrap_err();
            assert!(
                matches!(&error, MotionPhotoReadError::ConversionBlocked(_)),
                "{id}: blocked Apple conversion: {error:?}"
            );
            assert!(
                error.to_string().contains("at least four ASCII characters"),
                "{id}: {error}"
            );
        }
    }
    assert_heif_container_directory_limitation();
}

/// Documented current behaviour: the HEIF ApplePair writer replaces the still
/// XMP description and does not regenerate Container:Directory, while the JPEG
/// writer rebuilds the directory from parsed motion items. This is a known
/// limitation; the assertion keeps the current behaviour from changing silently.
fn assert_heif_container_directory_limitation() {
    let movie = common::movie(1000, 1);
    let time = MediaTime::new(200, 1000).unwrap();
    let source_xmp = common::xmp(movie.len(), 200_000, "");
    assert!(source_xmp.contains("Container:Directory"), "source XMP");
    assert!(
        source_xmp.contains(r#"Vendor:opaque="retain &amp; verify""#),
        "source XMP vendor property"
    );
    let heif = heif_still_with_xmp(source_xmp.as_bytes());
    let source_packet = String::from_utf8(heif_primary_xmp(&heif)).unwrap();
    assert!(
        source_packet.contains("Container:Directory"),
        "source still XMP carries a directory"
    );
    let source = MotionPhoto::parse(
        Input::Parts {
            still: &heif,
            movie: &movie,
            presentation: Some(time),
        },
        ParseOptions::strict(),
    )
    .unwrap();
    let out = source
        .plan(
            TargetProfile::ApplePair,
            WritePolicy {
                pairing: PairingPolicy::Set("HEIF-XMP-LIMIT".into()),
                unmapped: UnmappedPolicy::PreserveSidecars,
            },
        )
        .execute()
        .unwrap();
    let still = &out.files[0].bytes;
    let packet = String::from_utf8(heif_primary_xmp(still)).unwrap();
    assert!(
        packet.contains("GCamera:MotionPhoto=\"0\""),
        "rewritten still XMP description"
    );
    assert!(
        !packet.contains("Container:Directory"),
        "HEIF ApplePair output currently drops Container:Directory"
    );
    assert!(
        packet.contains("Vendor:opaque"),
        "unrelated XMP properties are retained"
    );
    let pair = MotionPhoto::parse(
        Input::ApplePair {
            still,
            movie: &out.files[1].bytes,
        },
        ParseOptions::strict(),
    )
    .unwrap();
    assert_eq!(
        pair.asset().pairing.identifier.as_deref(),
        Some("HEIF-XMP-LIMIT")
    );
    assert!(pair.presentation_time().unwrap().equivalent(time));
}

fn repeated_remux_preserves_media_and_single_track(clause: &Value) {
    let ticks = number(clause, "ticks") as i64;
    let scale = number(clause, "timescale") as u32;
    let time = MediaTime::new(ticks, scale).unwrap();
    let source = common::movie(1000, 1);
    let orig_media = apple::media_payloads(&source).unwrap();

    let first = apple::remux_movie(&source, "REPEAT-PAIR", time).unwrap();
    let second = apple::remux_movie(&first, "REPEAT-PAIR", time).unwrap();

    assert!(first == second, "identical remux keeps the complete movie");
    assert_eq!(count_still_time_tracks(&first), 1);
    assert_eq!(count_still_time_tracks(&second), 1);
    assert_eq!(apple::read_presentation(&second).unwrap(), Some(time));
    assert_eq!(
        apple::read_movie_identifier(&second).unwrap().as_deref(),
        Some("REPEAT-PAIR")
    );
    assert_eq!(apple::media_payloads(&second).unwrap(), orig_media);
}

fn versioned_pvt_package(clause: &Value) {
    let time = MediaTime::new(215287, 500000).unwrap();
    let movie = common::movie(1000, 1);
    let (still, movie) = build_apple_pair(JPEG, &movie, "PAIR-PVT", time);
    let package =
        liblivephoto::pvt::package_pair("PVT", "image/jpeg", still.clone(), movie.clone()).unwrap();
    assert_eq!(package.still_name, "PVT.jpg");
    assert_eq!(package.movie_name, "PVT.mov");
    assert_eq!(package.metadata_name, "metadata.plist");
    let metadata = std::str::from_utf8(package.metadata).unwrap();
    assert!(metadata.contains(&format!(
        "<key>PFVideoComplementMetadataVersionKey</key><string>{}</string>",
        string(clause, "metadata_version"),
    )));
    liblivephoto::pvt::validate_metadata(package.metadata).unwrap();
    assert_eq!(package.content_identifier, "PAIR-PVT");
    assert_eq!(package.presentation, time);
    assert!(package.still == still && package.movie == movie);
}
