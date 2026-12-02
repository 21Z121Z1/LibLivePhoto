use liblivephoto::{Input, MediaTime, MotionPhoto, ParseOptions, TargetProfile, WritePolicy};
use liblivephoto_format::{
    isobmff::{
        make_iinf_box, make_iloc_box, make_infe_box, make_ipma_box, make_iref_box, make_ispe_box,
        make_pitm_box, IlocEntry, IlocExtent, IpmaAssociation, IpmaEntry, IrefEntry,
    },
    replace_exif_user_comment, FourCC,
};

use crate::common::{boxed, full, many_frame_movie, xmp};

const MIB: usize = 1024 * 1024;
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

pub fn motion_sample(id: &str) -> Vec<u8> {
    match id {
        "S1" => jpeg_motion(3 * MIB, 4 * MIB, false, false),
        "S2" => jpeg_motion(10 * MIB, 6 * MIB, true, false),
        "S3" => jpeg_motion(3 * MIB, 20 * MIB, false, true),
        "S4" => heif_motion(),
        _ => unreachable!("unknown synthetic workload {id}"),
    }
}

fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
    let length = u16::try_from(2 + payload.len()).unwrap();
    [&[0xff, marker], length.to_be_bytes().as_slice(), payload].concat()
}

fn random(state: &mut u32) -> u8 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    (*state >> 24) as u8
}

fn entropy(out: &mut Vec<u8>, len: usize, state: &mut u32) {
    out.extend(segment(0xda, &[1, 1, 0, 0, 63, 0]));
    let end = out.len() + len;
    for index in 0..len {
        if out.len() >= end {
            break;
        }
        if index % 4096 == 4095 && end - out.len() > 2 {
            out.extend([0xff, 0xd0 + ((index / 4096) % 8) as u8]);
        }
        let byte = random(state);
        out.push(if byte == 0xff && out.len() + 1 == end {
            0x7f
        } else {
            byte
        });
        if out.last() == Some(&0xff) {
            out.push(0);
        }
    }
}

fn image(segments: &[&[u8]], scan_bytes: usize, progressive: bool, seed: u32) -> Vec<u8> {
    let mut jpeg = Vec::with_capacity(scan_bytes + 4096);
    jpeg.extend([0xff, 0xd8]);
    for header in segments {
        jpeg.extend_from_slice(header);
    }
    jpeg.extend(segment(
        if progressive { 0xc2 } else { 0xc0 },
        &[8, 0, 8, 0, 8, 1, 1, 0x11, 0],
    ));
    let mut state = seed;
    entropy(
        &mut jpeg,
        if progressive {
            scan_bytes / 2
        } else {
            scan_bytes
        },
        &mut state,
    );
    if progressive {
        jpeg.extend(segment(0xeb, b"metadata between scans"));
        entropy(&mut jpeg, scan_bytes / 2, &mut state);
    }
    jpeg.extend([0xff, 0xd9]);
    jpeg
}

fn movie(length: usize) -> Vec<u8> {
    let small = many_frame_movie(180, 1);
    let ftyp = u32::from_be_bytes(small[..4].try_into().unwrap()) as usize;
    let old_mdat = u32::from_be_bytes(small[ftyp..ftyp + 4].try_into().unwrap()) as usize;
    let pad = length - small.len();
    let mut movie = Vec::with_capacity(length);
    movie.extend_from_slice(&small[..ftyp]);
    movie.extend_from_slice(&u32::try_from(old_mdat + pad).unwrap().to_be_bytes());
    movie.extend_from_slice(&small[ftyp + 4..ftyp + old_mdat]);
    let mut seed = 0x84b3_cdae;
    movie.extend((0..pad).map(|_| random(&mut seed)));
    movie.extend_from_slice(&small[ftyp + old_mdat..]);
    movie
}

fn mpf(primary_len: usize, gainmap_len: usize, tiff_start: usize) -> Vec<u8> {
    let mut tiff = b"MM\0*\0\0\0\x08\0\x03".to_vec();
    tiff.extend(b"\xb0\0\0\x07\0\0\0\x04\x30\x31\x30\x30");
    tiff.extend(b"\xb0\x01\0\x04\0\0\0\x01\0\0\0\x02");
    tiff.extend(b"\xb0\x02\0\x07\0\0\0\x20\0\0\0\x32\0\0\0\0");
    for value in [
        0x0003_0000,
        primary_len as u32,
        0,
        0,
        0,
        gainmap_len as u32,
        (primary_len - tiff_start) as u32,
        0,
    ] {
        tiff.extend(value.to_be_bytes());
    }
    segment(0xe2, &[b"MPF\0".as_slice(), &tiff].concat())
}

fn jpeg_motion(still_size: usize, movie_size: usize, hdr: bool, progressive: bool) -> Vec<u8> {
    let movie = movie(movie_size);
    if !hdr {
        let packet = xmp(movie.len(), 60_000, "");
        let xmp_segment = segment(0xe1, &[XMP, packet.as_bytes()].concat());
        let mut jpeg = image(&[&xmp_segment], still_size, progressive, 0xd945_57be);
        jpeg.extend(movie);
        return jpeg;
    }

    let iso_prefix: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";
    let iso_primary = segment(0xe2, &[iso_prefix, &[0, 0, 0, 0][..]].concat());
    let mut iso_gain = vec![0, 0, 0, 0, 0x48];
    for word in [1u32, 0, 1, 0, 1, 1, 0, 0] {
        iso_gain.extend(word.to_be_bytes());
    }
    let iso_aux = segment(0xe2, &[iso_prefix, &iso_gain].concat());
    let gainmap = image(&[&iso_aux], 500 * 1024, false, 0x9abf_4a7f);
    let gain_item = format!(
        r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="GainMap" Item:Length="{}"/></rdf:li>"#,
        gainmap.len()
    );
    let packet = xmp(movie.len(), 60_000, &gain_item).replace(
        r#"Camera:MotionPhoto="1""#,
        r#"xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0" Camera:MotionPhoto="1""#,
    );
    let xmp_segment = segment(0xe1, &[XMP, packet.as_bytes()].concat());
    let tiff = replace_exif_user_comment(None, b"ASCII\0\0\0oplus_0000008388615").unwrap();
    let exif = segment(0xe1, &[b"Exif\0\0".as_slice(), &tiff].concat());

    let tiff_start = 2 + exif.len() + 8;
    let initial_mpf = mpf(tiff_start, gainmap.len(), tiff_start);
    let mut jpeg = image(
        &[&exif, &initial_mpf, &xmp_segment, &iso_primary],
        still_size,
        false,
        0xd945_57be,
    );
    let directory = mpf(jpeg.len(), gainmap.len(), tiff_start);
    jpeg[2 + exif.len()..2 + exif.len() + initial_mpf.len()].copy_from_slice(&directory);
    jpeg.extend(gainmap);
    jpeg.extend(movie);
    jpeg
}

fn heif_motion() -> Vec<u8> {
    let ftyp = boxed(b"ftyp", b"heic\0\0\0\0mif1heic");
    let types = [*b"hvc1", *b"hvc1", *b"tmap"];
    let data = [vec![0x12; 2 * MIB], vec![0x23; 128 * 1024], vec![0; 32]];
    let mut bytes = Vec::new();
    let mut locations = Vec::new();
    let mut item_info = Vec::new();
    for (i, (kind, payload)) in types.into_iter().zip(data).enumerate() {
        let item_id = i as u32 + 1;
        locations.push(IlocEntry {
            item_id,
            construction_method: 0,
            data_reference_index: 0,
            base_offset: 0,
            extents: vec![IlocExtent {
                index: None,
                offset: bytes.len() as u64,
                length: payload.len() as u64,
            }],
        });
        item_info.push(make_infe_box(item_id, FourCC::new(kind), 0).unwrap());
        bytes.extend(payload);
    }
    let property = |property_index| IpmaAssociation {
        property_index,
        essential: true,
    };
    let props = [
        make_ispe_box(1920, 1080).unwrap(),
        make_ispe_box(480, 270).unwrap(),
        full(b"auxC", b"urn:com:photo:aux:hdrgainmap\0"),
    ]
    .concat();
    let associations = make_ipma_box(
        0,
        0,
        &[
            IpmaEntry {
                item_id: 1,
                associations: vec![property(1)],
            },
            IpmaEntry {
                item_id: 2,
                associations: vec![property(2), property(3)],
            },
            IpmaEntry {
                item_id: 3,
                associations: vec![property(1)],
            },
        ],
    )
    .unwrap();
    let relations = make_iref_box(
        0,
        &[
            IrefEntry {
                kind: FourCC::new(*b"auxl"),
                from_item_id: 2,
                to_item_ids: vec![1],
            },
            IrefEntry {
                kind: FourCC::new(*b"dimg"),
                from_item_id: 3,
                to_item_ids: vec![1, 2],
            },
        ],
    )
    .unwrap();
    let make_meta = |offset| {
        let mut locations = locations.clone();
        for entry in &mut locations {
            entry.base_offset = offset;
        }
        full(
            b"meta",
            &[
                make_pitm_box(0, 1).unwrap(),
                make_iinf_box(1, &item_info).unwrap(),
                make_iloc_box(1, 4, 4, 4, 0, &locations).unwrap(),
                boxed(
                    b"iprp",
                    &[boxed(b"ipco", &props), associations.clone()].concat(),
                ),
                relations.clone(),
            ]
            .concat(),
        )
    };
    let mdat_offset = ftyp.len() + make_meta(0).len() + 8;
    let still = [ftyp, make_meta(mdat_offset as u64), boxed(b"mdat", &bytes)].concat();
    let movie = movie(4 * MIB);
    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &still,
            movie: &movie,
            presentation: MediaTime::new(60, 1000),
        },
        ParseOptions::strict(),
    )
    .unwrap();
    photo
        .plan(TargetProfile::AndroidHeif, WritePolicy::default())
        .execute()
        .unwrap()
        .files
        .remove(0)
        .bytes
}
