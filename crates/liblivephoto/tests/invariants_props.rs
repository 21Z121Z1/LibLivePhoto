mod common;

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use liblivephoto::{
    inspect_camera_album_footer, inspect_vivo_media_extensions, probe_reader, remux, ByteRange,
    ColorDescription, HdrTransfer, Input, MediaTime, MetadataBlock, MetadataCollection,
    MotionPhoto, MotionPhotoReadError, ParseOptions, ProbeOptions, TargetProfile, WritePolicy,
    XmpDocument,
};
use liblivephoto_format::{
    isobmff::parse_boxes, jpeg_image_end, jpeg_segments::jpeg_metadata_segments,
};

type Error = MotionPhotoReadError;

fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

struct ReadAudit<'a> {
    data: Cursor<&'a [u8]>,
    seen: Vec<bool>,
    read_limit: usize,
    interrupted: bool,
}

impl<'a> ReadAudit<'a> {
    fn new(data: &'a [u8], read_limit: usize) -> Self {
        Self {
            data: Cursor::new(data),
            seen: vec![false; data.len()],
            read_limit,
            interrupted: true,
        }
    }
}

impl Read for ReadAudit<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.interrupted {
            self.interrupted = false;
            return Err(io::ErrorKind::Interrupted.into());
        }
        let start = self.data.position() as usize;
        let length = buffer.len().min(self.read_limit);
        let read = self.data.read(&mut buffer[..length])?;
        self.seen[start..start + read].fill(true);
        Ok(read)
    }
}

impl Seek for ReadAudit<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.data.seek(pos)
    }
}

#[test]
fn probe_counts_the_union_of_bytes_read_even_with_partial_reads() {
    let mut seed = 0x514c_6bd7_ffed_33a7;
    for frame_count in 1..33 {
        let time = (next(&mut seed) % u64::from(frame_count) * 1000) as i64;
        let movie = common::many_frame_movie(frame_count, 1);
        let still = common::jpeg(&common::xmp(movie.len(), time, ""));
        let data = [still, movie].concat();
        let mut contiguous = Cursor::new(data.as_slice());
        let expected = probe_reader(&mut contiguous, ProbeOptions::compatible()).unwrap();
        assert!(expected.is_motion_photo);
        assert_eq!(expected.presentation_time, MediaTime::new(time, 1_000_000));
        for chunk in [1, 2, 7, 11, 63, (next(&mut seed) % 271 + 1) as usize] {
            let mut reader = ReadAudit::new(&data, chunk);
            let actual = probe_reader(&mut reader, ProbeOptions::compatible()).unwrap();
            assert_eq!(actual, expected, "frames {frame_count}, chunk {chunk}");
            let distinct = reader.seen.iter().filter(|&&seen| seen).count() as u64;
            assert_eq!(actual.bytes_read, distinct);
            assert!(distinct <= actual.file_size);
        }
        let mut reader = ReadAudit::new(&data, 7);
        let options = ProbeOptions {
            max_input_bytes: data.len() as u64 - 1,
            ..ProbeOptions::compatible()
        };
        assert!(matches!(
            probe_reader(&mut reader, options),
            Err(Error::InputLimit)
        ));
        assert!(!reader.seen.iter().any(|seen| *seen));
    }
}

#[test]
fn pair_input_limit_is_inclusive_and_aggregate() {
    for count in 1..=32 {
        let still = common::heif(b"heic");
        let movie = common::many_frame_movie(count, 1);
        let input = Input::Parts {
            still: &still,
            movie: &movie,
            presentation: None,
        };
        let mut options = ParseOptions {
            max_input_bytes: still.len() + movie.len(),
            ..ParseOptions::strict()
        };
        let photo = MotionPhoto::parse(input, options).unwrap();
        assert_eq!(photo.still_bytes().unwrap(), still);
        assert_eq!(photo.motion_video_bytes().unwrap(), movie);
        assert!(matches!(
            photo.strip_to_still(),
            Err(Error::UnsupportedLayout("demux of a caller-declared pair"))
        ));
        options.max_input_bytes -= 1;
        assert!(matches!(
            MotionPhoto::parse(input, options),
            Err(Error::InputLimit)
        ));
    }
}

#[test]
fn media_times_cross_multiply_and_only_rescale_exactly() {
    let mut seed = 0x40ad_f489_66a3_5f0e;
    for _ in 0..256 {
        let ticks = next(&mut seed) as i32 as i64;
        let original_scale = (next(&mut seed) % 100_000 + 1) as u32;
        let ratio = (next(&mut seed) % 1024 + 1) as u32;
        let original = MediaTime::new(ticks, original_scale).unwrap();
        let new_scale = original_scale * ratio;
        let rescaled = original.rescale_exact(new_scale).unwrap();
        assert_eq!(rescaled.value, ticks * i64::from(ratio));
        assert!(original.equivalent(rescaled) && rescaled.equivalent(original));
        assert_eq!(rescaled.rescale_exact(original_scale), Some(original));
        let off_by_one = MediaTime::new(rescaled.value + 1, new_scale).unwrap();
        assert!(!original.equivalent(off_by_one));
        if ratio > 1 {
            assert_eq!(off_by_one.rescale_exact(original_scale), None);
        }
    }
    assert!(MediaTime::new(1, 0).is_none());
    assert!(MediaTime::new(i64::MAX, 1)
        .unwrap()
        .rescale_exact(2)
        .is_none());
    assert!(MediaTime::new(i64::MIN, 1)
        .unwrap()
        .rescale_exact(2)
        .is_none());
}

#[test]
fn metadata_block_preflights_every_extent_and_counts_repeated_bytes() {
    let mut seed = 0x1a8e_ffe9_bbd2_220d;
    let source: Vec<_> = (0..512).map(|_| next(&mut seed) as u8).collect();
    let mut collection = MetadataCollection {
        source_length: source.len() as u64,
        blocks: vec![MetadataBlock {
            kind: "opaque".into(),
            format_identifier: "test".into(),
            extents: Vec::new(),
            header_extents: Vec::new(),
            raw_bytes: vec![0],
            raw_complete: false,
        }],
        decoded: Vec::new(),
        diagnostics: Vec::new(),
        verified_motion: false,
    };
    for length in 1..=64 {
        let a = next(&mut seed) % 128;
        let b = next(&mut seed) % 128 + 256;
        let range = |start| ByteRange::new(start, start + length).unwrap();
        collection.blocks[0].extents = vec![range(b), range(a), range(b)];
        let mut output = Vec::new();
        assert_eq!(
            collection
                .extract_block(0, &source, &mut output, 3 * length)
                .unwrap(),
            3 * length
        );
        let slice = |start| &source[start as usize..(start + length) as usize];
        assert_eq!(output, [slice(b), slice(a), slice(b)].concat());
        output.clear();
        assert!(matches!(
            collection.extract_block(0, &source, &mut output, 3 * length - 1),
            Err(Error::InputLimit)
        ));
        assert!(output.is_empty());
        for invalid in [
            ByteRange {
                lower_bound: 1,
                upper_bound: 0,
            },
            ByteRange {
                lower_bound: 2,
                upper_bound: source.len() as u64 + 1,
            },
        ] {
            collection.blocks[0].extents[2] = invalid;
            assert!(matches!(
                collection.extract_block(0, &source, &mut output, u64::MAX),
                Err(Error::InvalidResource)
            ));
            assert!(output.is_empty());
        }
    }
}

#[test]
fn xmp_rewrite_keeps_xml_values_and_prints_padding_only_on_primary() {
    for step in 0i64..32 {
        let old = common::xmp(200, 0, "").replace(
            "Vendor:opaque=\"retain &amp; verify\"",
            "Vendor:opaque='a \"quote\" &amp; b'",
        );
        let original = XmpDocument::parse(old.as_bytes()).unwrap();
        let mut fields = original.fields().clone();
        fields
            .camera_values
            .insert("MotionPhotoPresentationTimestampUs".to_owned(), step);
        fields.directory[0].padding = step as u64;
        let rewritten = original.rewrite(&fields).unwrap();
        assert_eq!(rewritten.fields(), &fields);
        let text = std::str::from_utf8(rewritten.as_bytes()).unwrap();
        assert_eq!(text.matches("Item:Padding").count(), 1);
        assert!(text.contains(&format!("Item:Padding=\"{step}\"")));
        assert!(text.contains("Vendor:opaque=\"a &quot;quote&quot; &amp; b\""));
        fields.directory[1].padding = 1;
        assert!(matches!(
            original.rewrite(&fields),
            Err(Error::MetadataMismatch(
                "padding on a secondary directory item"
            ))
        ));
    }
}

fn app(marker: u8, payload: &[u8]) -> Vec<u8> {
    let size = u16::try_from(payload.len() + 2).unwrap().to_be_bytes();
    [&[0xff, marker], size.as_slice(), payload].concat()
}

fn mpf(primary_end: u32, gainmap_len: u32, tiff_start: u32, little: bool) -> Vec<u8> {
    let u16 = |n: u16| {
        if little {
            n.to_le_bytes()
        } else {
            n.to_be_bytes()
        }
    };
    let u32 = |n: u32| {
        if little {
            n.to_le_bytes()
        } else {
            n.to_be_bytes()
        }
    };
    let mut mpf = if little {
        b"MPF\0II".to_vec()
    } else {
        b"MPF\0MM".to_vec()
    };
    mpf.extend(u16(42));
    mpf.extend(u32(8));
    mpf.extend(u16(3));
    for (tag, kind, count, value) in [
        (0xb000, 7, 4, *b"0100"),
        (0xb001, 4, 1, u32(2)),
        (0xb002, 7, 32, u32(50)),
    ] {
        mpf.extend(u16(tag));
        mpf.extend(u16(kind));
        mpf.extend(u32(count));
        mpf.extend(value);
    }
    for value in [
        0,
        0x0003_0000,
        primary_end,
        0,
        0,
        0,
        gainmap_len,
        primary_end - tiff_start,
        0,
    ] {
        mpf.extend(u32(value));
    }
    app(0xe2, &mpf)
}

fn assert_mpf(jpeg: &[u8], encoded: &[u8], gainmap: &[u8], little: bool) {
    let segments = jpeg_metadata_segments(jpeg).unwrap();
    let hdr = segments
        .iter()
        .find(|s| jpeg[s.payload.clone()].starts_with(b"MPF\0"))
        .unwrap();
    let tiff_start = hdr.payload.start + 4;
    let bytes = &jpeg[tiff_start..hdr.payload.end];
    let read = |at| {
        let raw = bytes[at..at + 4].try_into().unwrap();
        if little {
            u32::from_le_bytes(raw)
        } else {
            u32::from_be_bytes(raw)
        }
    };
    let primary_end = jpeg_image_end(jpeg, 0).unwrap();
    assert_eq!(read(54) as usize, primary_end);
    assert_eq!(read(70) as usize, gainmap.len());
    assert_eq!(tiff_start + read(74) as usize, primary_end);
    assert_eq!(&jpeg[primary_end..][..gainmap.len()], gainmap);
    assert!(jpeg[..primary_end].ends_with(encoded));
}

#[test]
fn jpeg_rewrites_remap_mpf_relative_offsets_and_preserve_hdr_payloads() {
    let mut seed = 0xca3b_143e_5da8_09a1;
    let movie = common::movie(1000, 1);
    for length in 4usize..36 {
        let data: Vec<_> = (0..length).map(|_| next(&mut seed) as u8).collect();
        let gainmap = [vec![0xff, 0xd8], app(0xfe, &data), vec![0xff, 0xd9]].concat();
        let encoded = [
            app(0xfe, &data),
            vec![0xff, 0xda, 0, 2, 0xff, 0, 5, 0xff, 0xd9],
        ]
        .concat();
        let directory = format!(
            r#"<rdf:li><Container:Item Item:Mime="image/jpeg" Item:Semantic="GainMap" Item:Length="{}"/></rdf:li>"#,
            gainmap.len()
        );
        let packet = common::xmp(movie.len(), length as i64, &directory).replace(
            "Camera:MotionPhoto=\"1\"",
            "xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\" hdrgm:Version=\"1.0\" Camera:MotionPhoto=\"1\"",
        );
        let xmp = app(
            0xe1,
            &[
                b"http://ns.adobe.com/xap/1.0/\0".as_slice(),
                packet.as_bytes(),
            ]
            .concat(),
        );
        let iso = app(0xe2, b"urn:iso:std:iso:ts:21496:-1\0\0\0\0\0");
        let little = length.is_multiple_of(2);
        let tiff_start = (2 + xmp.len() + 8) as u32;
        let provisional = mpf(tiff_start, gainmap.len() as u32, tiff_start, little);
        let end = (2 + xmp.len() + provisional.len() + iso.len() + encoded.len()) as u32;
        let mp = mpf(end, gainmap.len() as u32, tiff_start, little);
        let jpeg = [
            &[0xff, 0xd8],
            xmp.as_slice(),
            &mp,
            &iso,
            &encoded,
            &gainmap,
            &movie,
        ]
        .concat();

        let photo = MotionPhoto::parse(Input::SingleFile(&jpeg), ParseOptions::strict()).unwrap();
        let demuxed = photo.demux().unwrap();
        let stripped = photo.strip_to_still().unwrap();
        let built = photo
            .plan(TargetProfile::AndroidJpeg, WritePolicy::default())
            .execute()
            .unwrap();
        assert_eq!(demuxed.still, stripped);
        assert_eq!(demuxed.video.as_deref(), Some(movie.as_slice()));
        assert!(matches!(
            MotionPhoto::parse(Input::SingleFile(&stripped), ParseOptions::compatible()),
            Err(Error::Unrecognized)
        ));
        for bytes in [&stripped, &built.files[0].bytes] {
            assert_mpf(bytes, &encoded, &gainmap, little);
            let headers = jpeg_metadata_segments(bytes).unwrap();
            assert!(headers.iter().any(|s| bytes[s.range.clone()] == iso));
            assert!(headers
                .iter()
                .any(|s| bytes[s.payload.clone()].windows(5).any(|w| w == b"hdrgm")));
        }
    }
}

#[test]
fn camera_album_offsets_are_absolute_and_duplicate_decoded_keys_fail() {
    let id = b"synthetic-camera-id-00000000";
    for length in 0..=32 {
        for long_tail in [false, true] {
            let prefix = vec![b'Q'; length];
            let json = format!("{{\"version\":2202,\"com.android.camera.imageTime\":{length}}}");
            let envelope = common::camera_album_envelope(b"vivo", json.as_bytes(), id, long_tail);
            let bytes = [prefix.as_slice(), &envelope].concat();
            let footer = inspect_camera_album_footer(&bytes).unwrap().unwrap();
            assert_eq!(footer.extent.lower_bound, length as u64);
            assert_eq!(footer.extent.upper_bound, bytes.len() as u64);
            let range = footer.json_extent;
            assert_eq!(
                &bytes[range.lower_bound as usize..range.upper_bound as usize],
                json.as_bytes()
            );
            assert_eq!(footer.image_time, Some(length as i64));
            assert!(inspect_camera_album_footer(&bytes[..bytes.len() - 1])
                .unwrap()
                .is_none());
            let aliased = format!(r#"{{"version":0,"\u0076ersion":{length}}}"#);
            let bad = common::camera_album_envelope(b"vivo", aliased.as_bytes(), id, long_tail);
            assert!(matches!(
                inspect_camera_album_footer(&bad),
                Err(Error::MetadataMismatch("duplicate CameraAlbum JSON key"))
            ));
        }
    }
}

#[test]
fn vivo_framing_preserves_duplicate_keys_and_preflights_all_lengths() {
    let mut seed = 0x94b0_b83b_2309_d76e;
    let base = common::movie(1000, 1);
    for length in 1..32 {
        let payload: Vec<_> = (0..length).map(|_| next(&mut seed) as u8).collect();
        let key = next(&mut seed) as u32;
        let tag = next(&mut seed) as u8;
        let records = [(key, tag, payload.as_slice()), (key, !tag, b"\0opaque&")];
        let uuid = common::vivo_stream_box(&records);
        let mut input = [base.as_slice(), &uuid].concat();
        let frames = inspect_vivo_media_extensions(&input).unwrap().unwrap();
        assert!(frames.duplicate_keys);
        assert_eq!(frames.streams.len(), records.len());
        for (stream, (key, tag, bytes)) in frames.streams.iter().zip(records) {
            assert_eq!(
                (stream.key, stream.encoding, stream.raw_payload),
                (key, tag, bytes)
            );
            let range = stream.payload_extent;
            assert_eq!(
                &input[range.lower_bound as usize..range.upper_bound as usize],
                bytes
            );
        }
        let last_length = input.len() - 13 - 4;
        input[last_length..last_length + 4].copy_from_slice(&(16 * 1024 * 1024u32).to_be_bytes());
        assert!(matches!(
            inspect_vivo_media_extensions(&input),
            Err(Error::InputLimit)
        ));
    }
}

#[test]
fn only_explicit_cicp_transfer_codes_count_as_hdr() {
    for transfer in 0..=255 {
        let description = ColorDescription::Cicp {
            primaries: 9,
            transfer,
            matrix: 9,
            full_range: None,
        };
        assert_eq!(
            description.hdr_transfer(),
            match transfer {
                16 => Some(HdrTransfer::Pq),
                18 => Some(HdrTransfer::Hlg),
                _ => None,
            }
        );
    }
    assert_eq!(
        ColorDescription::Icc {
            kind: *b"prof",
            profile: vec![16, 18]
        }
        .hdr_transfer(),
        None
    );
}

#[test]
fn remux_keeps_unreferenced_mdat_bytes_without_explicit_compaction() {
    let mut seed = 0x728f_4695_1d81_0e54;
    for count in 1..=24 {
        let mut movie = common::many_frame_movie(count, 1);
        let tail: Vec<_> = (0..count).map(|_| next(&mut seed) as u8).collect();
        movie.extend([0, 0, 0, 0, b'm', b'd', b'a', b't']);
        movie.extend(&tail);
        let kept = remux::optimize(&movie, remux::OptimizeOptions::default()).unwrap();
        let compact = remux::optimize(
            &movie,
            remux::OptimizeOptions {
                compact_unreferenced_media: true,
            },
        )
        .unwrap();
        let media = |movie: &[u8]| {
            parse_boxes(movie, 0..movie.len())
                .unwrap()
                .iter()
                .filter(|item| item.kind.as_bytes() == b"mdat")
                .flat_map(|item| movie[item.payload_range()].iter().copied())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            media(&kept.bytes),
            [vec![0x55; count as usize], tail].concat()
        );
        assert_eq!(media(&compact.bytes), vec![0x55; count as usize]);
        assert_eq!(
            kept.report.retained_unreferenced_media_bytes,
            u64::from(count)
        );
        assert_eq!(
            compact.report.discarded_unreferenced_media_bytes,
            u64::from(count)
        );
    }
}

#[cfg(feature = "experimental-vendors")]
#[test]
fn oplus_tagflag_merge_preserves_hdr_bits_and_token_format() {
    use liblivephoto::experimental_oplus::{
        merge_olive_tagflag, parse_oplus_tagflags, OPLUS_TAGFLAG_OLIVE, OPLUS_TAGFLAG_PREFIXES,
    };
    let mut seed = 0x7682_8743_ae9a_98db;
    for (index, prefix) in OPLUS_TAGFLAG_PREFIXES.iter().enumerate() {
        for width in [0, 12, 21] {
            let hdr = (1u64 << 18) | (1 << 21) | (1 << 29);
            let flags = (next(&mut seed) | hdr) & !OPLUS_TAGFLAG_OLIVE;
            let lead = if index.is_multiple_of(2) {
                "ASCII\0\0\0more "
            } else {
                "more "
            };
            let original = format!("{lead}{prefix}{flags:0width$}\0 tail");
            let merged = merge_olive_tagflag(Some(original.as_bytes()));
            let expected_flags = flags | (1 << 23);
            assert_eq!(
                merged,
                format!("{lead}{prefix}{expected_flags:0width$}\0 tail").as_bytes()
            );
            assert_eq!(parse_oplus_tagflags(&merged).unwrap().flags, expected_flags);
            assert_eq!(merge_olive_tagflag(Some(&merged)), merged);
        }
    }
}

#[cfg(feature = "xdremux-compat")]
#[test]
fn lpex_and_ftyp_recovery_preserve_precedence_bounds_and_exact_offsets() {
    use liblivephoto::compat::{ftyp_box_offsets, parse_first_lpex_object};
    for alignment in 0..64 {
        let mut source = vec![0x10; alignment];
        source.extend(b"LivePhotoExtension {\"version\":1}");
        source.extend(br#"lpexLivePhotoExtension {"version":2,"note":"{ } \" ","coverFramePts":9007199254740993}"#);
        let lpex = parse_first_lpex_object(&source).unwrap();
        assert_eq!(lpex.version, 2);
        assert_eq!(lpex.cover_frame_pts_us, Some(9_007_199_254_740_993));
        let gap = vec![b'x'; 33];
        let none = [b"lpexLivePhotoExtension".as_slice(), &gap, b"{}"].concat();
        assert!(parse_first_lpex_object(&none).is_none());

        let offset = source.len();
        let valid = common::boxed(b"ftyp", b"isom\0\0\0\0");
        source.extend(&valid);
        source.extend(common::boxed(b"ftyp", b"\0\0\0\0xxxx"));
        let last = source.len();
        source.extend(&valid);
        assert_eq!(
            ftyp_box_offsets(
                &source,
                ByteRange::new(alignment as u64, source.len() as u64).unwrap(),
                64
            )
            .unwrap(),
            [offset as u64, last as u64]
        );
        assert_eq!(
            ftyp_box_offsets(
                &source,
                ByteRange::new(offset as u64, source.len() as u64 - 1).unwrap(),
                64
            )
            .unwrap(),
            [offset as u64]
        );
    }
}

#[test]
fn jpeg_writer_keeps_exif_xmp_synchronized_or_removes_the_stale_entry() {
    let movie = common::movie(1000, 1);
    let packet = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description/></rdf:RDF></x:xmpmeta>"#;
    for padding in [0, 17, 31, 65_195, 65_244, 65_280] {
        let mut tiff = b"II*\0\x08\0\0\0\x01\0\xbc\x02\x01\0".to_vec();
        tiff.extend((packet.len() as u32).to_le_bytes());
        tiff.extend(26u32.to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(packet);
        tiff.resize(tiff.len() + padding, 0xa5);
        let exif = app(0xe1, &[b"Exif\0\0".as_slice(), &tiff].concat());
        let still = [&[0xff, 0xd8], exif.as_slice(), &[0xff, 0xd9]].concat();
        let photo = MotionPhoto::parse(
            Input::Parts {
                still: &still,
                movie: &movie,
                presentation: MediaTime::new(1, 2),
            },
            ParseOptions::strict(),
        )
        .unwrap();
        let out = photo
            .plan(TargetProfile::AndroidJpeg, WritePolicy::default())
            .execute()
            .unwrap();
        let built = &out.files[0].bytes;
        let photo = MotionPhoto::parse(Input::SingleFile(built), ParseOptions::strict()).unwrap();
        let exif = liblivephoto_format::jpeg_exif_tiff(built).unwrap().unwrap();
        let xmp = liblivephoto_format::exif_xmp(&exif).unwrap();
        if padding < 1_000 {
            assert_eq!(xmp.as_deref(), photo.xmp_bytes().unwrap().as_deref());
        } else {
            assert!(xmp.is_none());
        }
        assert_eq!(photo.motion_video_bytes().unwrap(), movie);
    }
}
