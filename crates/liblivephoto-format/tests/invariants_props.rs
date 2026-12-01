use liblivephoto_format::{
    exif::read_item_payload,
    exif_makernote, exif_user_comment,
    isobmff::{make_box, parse_boxes, IlocEntry, IlocExtent},
    jpeg_icc_profile, jpeg_image_end,
    jpeg_segments::jpeg_metadata_segments,
    replace_exif_user_comment, Cursor, Endian, FormatError, FourCC,
};

fn next(seed: &mut u64) -> u8 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 32) as u8
}

fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
    let length = u16::try_from(payload.len() + 2).unwrap().to_be_bytes();
    [&[0xff, marker], length.as_slice(), payload].concat()
}

#[test]
fn jpeg_entropy_markers_follow_scan_escaping_at_every_alignment() {
    let mut seed = 0xf3ba_270e_6d8a_1143;
    for alignment in 0..64 {
        let prefix = vec![0x91; alignment % 16];
        let between_scans: Vec<_> = (0..alignment).map(|_| next(&mut seed)).collect();
        let app = segment(0xeb, &between_scans);
        let mut bytes = prefix.clone();
        bytes.extend([0xff, 0xd8]);
        bytes.extend(segment(0xc2, &[8, 0, 1, 0, 1, 1, 1, 0x11, 0]));
        bytes.extend(segment(0xda, &[1, 1, 0, 0, 0, 0]));
        bytes.extend((0..alignment).map(|_| next(&mut seed) & 0x7f));
        bytes.extend([0xff, 0, 0xd9, 0xff, 0xff, 0xd7]);
        let app_start = bytes.len() - prefix.len();
        bytes.extend(&app);
        bytes.extend(segment(0xda, &[1, 1, 0, 1, 63, 0]));
        bytes.extend((0..64 - alignment).map(|_| next(&mut seed) & 0x7f));
        bytes.extend([0xff, 0xff, 0xd9]);
        let end = bytes.len();
        bytes.extend([0xaa, 0xff, 0xd9]);

        assert_eq!(jpeg_image_end(&bytes, prefix.len()).unwrap(), end);
        let jpeg = &bytes[prefix.len()..];
        let metadata = jpeg_metadata_segments(jpeg).unwrap();
        assert_eq!(metadata.len(), 1);
        assert_eq!(metadata[0].marker, 0xeb);
        assert_eq!(metadata[0].range, app_start..app_start + app.len());
        assert_eq!(jpeg[metadata[0].payload.clone()], between_scans);

        for lost in 1..=3 {
            assert!(jpeg_image_end(&bytes[..end - lost], prefix.len()).is_err());
            assert!(jpeg_metadata_segments(&bytes[prefix.len()..end - lost]).is_err());
        }
        bytes[prefix.len() + app_start + 2..prefix.len() + app_start + 4]
            .copy_from_slice(&1u16.to_be_bytes());
        assert!(jpeg_image_end(&bytes, prefix.len()).is_err());
    }
}

#[test]
fn jpeg_metadata_limit_does_not_change_image_boundary_detection() {
    for count in [0, 1, 4095, 4096, 4097] {
        let mut image = vec![0xff, 0xd8];
        for index in 0..count {
            image.extend(segment(0xe0 + (index % 16) as u8, &[]));
        }
        image.extend([0xff, 0xd9, 0x5a]);
        assert_eq!(jpeg_image_end(&image, 0).unwrap(), image.len() - 1);
        match jpeg_metadata_segments(&image) {
            Ok(segments) => assert_eq!(segments.len(), count.min(4096)),
            Err(error) => {
                assert_eq!(count, 4097);
                assert!(error
                    .to_string()
                    .contains("too many JPEG metadata segments"));
            }
        }
    }
}

fn icc_chunk(sequence: u8, count: u8, data: &[u8]) -> Vec<u8> {
    segment(
        0xe2,
        &[b"ICC_PROFILE\0".as_slice(), &[sequence, count], data].concat(),
    )
}

#[test]
fn icc_chunks_require_a_complete_unique_sequence_in_the_header() {
    let mut seed = 0x67df_1127_2f60_3d39;
    for count in 2u8..=19 {
        let parts: Vec<Vec<_>> = (0..count)
            .map(|_| {
                let len = usize::from(next(&mut seed) % 31) + 1;
                (0..len).map(|_| next(&mut seed)).collect()
            })
            .collect();
        let mut reverse = vec![0xff, 0xd8];
        for index in (1..count).rev() {
            reverse.extend(icc_chunk(index + 1, count, &parts[usize::from(index)]));
        }
        let end = [0xff, 0xd9];
        assert!(jpeg_icc_profile(&[reverse.as_slice(), &end].concat()).is_err());
        for invalid in [
            icc_chunk(0, count, &parts[0]),
            icc_chunk(1, count + 1, &parts[0]),
        ] {
            let image = [reverse.as_slice(), &invalid, &end].concat();
            assert!(jpeg_icc_profile(&image).is_err());
        }
        reverse.extend(icc_chunk(1, count, &parts[0]));
        let first = icc_chunk(1, count, &parts[0]);
        assert!(jpeg_icc_profile(&[reverse.as_slice(), &first, &end].concat()).is_err());
        reverse.extend(end);
        reverse.extend(first);
        assert_eq!(jpeg_icc_profile(&reverse).unwrap().unwrap(), parts.concat());
    }
    let only_after_scan = [
        &[0xff, 0xd8],
        segment(0xda, &[]).as_slice(),
        &[0x12, 0xff, 0],
        icc_chunk(1, 1, b"late").as_slice(),
        &[0xff, 0xd9],
    ]
    .concat();
    assert_eq!(jpeg_icc_profile(&only_after_scan).unwrap(), None);
}

#[test]
fn bounded_cursor_never_consumes_bytes_after_an_unsuccessful_read() {
    let mut seed = 0xad16_e261_9ec2_a441;
    for length in 0..=8 {
        for endian in [Endian::Little, Endian::Big] {
            let mut data = vec![0x69];
            data.extend((0..length).map(|_| 1 + next(&mut seed) % 253));
            data.push(0);
            let mut cursor =
                Cursor::bounded(&data, 1..length + 1, endian, "bounded cursor").unwrap();
            assert!(cursor.read_uint(9).is_err());
            assert!(cursor.read_c_string().is_err());
            assert_eq!(cursor.position(), 1);
            let mut padded = [0; 8];
            let expected = match endian {
                Endian::Little => {
                    padded[..length].copy_from_slice(&data[1..length + 1]);
                    u64::from_le_bytes(padded)
                }
                Endian::Big => {
                    padded[8 - length..].copy_from_slice(&data[1..length + 1]);
                    u64::from_be_bytes(padded)
                }
            };
            assert_eq!(cursor.read_uint(length).unwrap(), expected);
            assert!(matches!(
                cursor.read_u8(),
                Err(FormatError::UnexpectedEof { .. })
            ));
            assert_eq!(cursor.position(), length + 1);
        }
    }
}

#[test]
fn bmff_box_sizes_are_checked_against_the_selected_region() {
    let mut seed = 0x9c1c_a7de_c283_9901;
    for length in 1..=79 {
        let payload: Vec<_> = (0..length).map(|_| next(&mut seed)).collect();
        let begin = 1 + length % 8;
        let mut bytes = vec![0xda; begin];
        bytes.extend(make_box(FourCC::new(*b"free"), b"prefix").unwrap());
        let start = bytes.len();

        bytes.extend([0, 0, 0, 1]);
        bytes.extend(b"mdat");
        bytes.extend(((16 + length) as u64).to_be_bytes());
        bytes.extend(&payload);
        let end = bytes.len();
        bytes.extend([0; 24]);

        let headers = parse_boxes(&bytes, begin..end).unwrap();
        assert_eq!(headers.len(), 2);
        assert_eq!(headers[1].box_range(), start..end);
        assert_eq!(bytes[headers[1].payload_range()], payload);
        assert!(parse_boxes(&bytes, begin..end - 1).is_err());
        bytes[start + 8..start + 16].fill(0);
        assert!(parse_boxes(&bytes, begin..end).is_err());

        bytes[start..start + 4].fill(0);
        let implicit = parse_boxes(&bytes, begin..end).unwrap().pop().unwrap();
        assert_eq!(implicit.payload_range(), start + 8..end);
    }
}

fn extent(offset: u64, length: u64) -> IlocExtent {
    IlocExtent {
        index: None,
        offset,
        length,
    }
}

#[test]
fn item_extents_are_ordered_idat_relative_and_count_repeated_bytes() {
    let mut seed = 0x8c65_2859_2409_f482;
    let data: Vec<_> = (0..4097).map(|_| next(&mut seed)).collect();
    let bytes = [
        make_box(FourCC::new(*b"idat"), &data).unwrap(),
        make_box(FourCC::new(*b"free"), &[9; 32]).unwrap(),
    ]
    .concat();
    let idat = &parse_boxes(&bytes, 0..bytes.len()).unwrap()[0];
    let mut entry = IlocEntry {
        item_id: 17,
        construction_method: 1,
        data_reference_index: 0,
        base_offset: 2,
        extents: Vec::new(),
    };
    for length in 1..=32 {
        let a = u64::from(next(&mut seed)) + 33;
        let b = u64::from(next(&mut seed));
        entry.extents = vec![extent(a, length), extent(b, length), extent(a, length)];
        let slice = |at| &data[at as usize + 2..(at + length) as usize + 2];
        assert_eq!(
            read_item_payload(&bytes, &entry, Some(idat)).unwrap(),
            [slice(a), slice(b), slice(a)].concat()
        );
        assert!(read_item_payload(&bytes, &entry, None).is_err());
        entry.extents.push(extent(4094, 2));
        assert!(read_item_payload(&bytes, &entry, Some(idat)).is_err());
    }

    entry.base_offset = 0;
    entry.extents = vec![extent(0, 4096); 4096];
    let exact = read_item_payload(&bytes, &entry, Some(idat)).unwrap();
    assert_eq!(exact.len(), 16 * 1024 * 1024);
    assert!(exact
        .as_chunks::<4096>()
        .0
        .iter()
        .all(|chunk| chunk == &data[..4096]));
    entry.extents[0].length = 4097;
    assert!(read_item_payload(&bytes, &entry, Some(idat)).is_err());
    entry.extents.push(extent(0, 0));
    assert!(read_item_payload(&bytes, &entry, Some(idat)).is_err());
}

fn maker_note_tiff(note: &[u8], order: Endian, field_type: u16) -> Vec<u8> {
    let u16 = |value: u16| match order {
        Endian::Little => value.to_le_bytes(),
        Endian::Big => value.to_be_bytes(),
    };
    let u32 = |value: u32| match order {
        Endian::Little => value.to_le_bytes(),
        Endian::Big => value.to_be_bytes(),
    };
    let header = match order {
        Endian::Little => b"II",
        Endian::Big => b"MM",
    };
    let mut tiff = header.to_vec();
    tiff.extend(u16(42));
    tiff.extend(u32(8));
    tiff.extend(u16(1));
    tiff.extend(u16(0x8769));
    tiff.extend(u16(4));
    tiff.extend(u32(1));
    tiff.extend(u32(26));
    tiff.extend(u32(0));
    tiff.extend(u16(1));
    tiff.extend(u16(0x927c));
    tiff.extend(u16(field_type));
    tiff.extend(u32(note.len() as _));
    if note.len() <= 4 {
        tiff.extend(note);
        tiff.extend(std::iter::repeat_n(0, 4 - note.len()));
        tiff.extend(u32(0));
    } else {
        tiff.extend(u32(44));
        tiff.extend(u32(0));
        tiff.extend(note);
    }
    tiff
}

#[test]
fn exif_accessors_use_active_tiff_entries_and_preserve_opaque_bytes() {
    let mut seed = 0x2d88_2983_6e1d_348a;
    for length in 1..=49 {
        let note: Vec<_> = (0..length).map(|_| next(&mut seed)).collect();
        for order in [Endian::Little, Endian::Big] {
            for field_type in [2, 7] {
                let tiff = maker_note_tiff(&note, order, field_type);
                assert_eq!(
                    exif_makernote(&tiff).unwrap().as_deref(),
                    Some(note.as_slice())
                );
                if length > 4 {
                    assert!(exif_makernote(&tiff[..tiff.len() - 1]).is_err());
                }
                let initial = replace_exif_user_comment(Some(&tiff), b"ASCII\0\0\0stale").unwrap();
                let rewritten = replace_exif_user_comment(Some(&initial), &note).unwrap();
                assert_eq!(
                    exif_user_comment(&rewritten).unwrap().as_deref(),
                    Some(note.as_slice())
                );
                assert_eq!(
                    exif_makernote(&rewritten).unwrap().as_deref(),
                    Some(note.as_slice())
                );
            }
        }
    }
}

#[test]
fn movie_reader_uses_relative_sizes_and_never_reads_media_payloads() {
    use liblivephoto_format::isobmff::{parse_movie_info, parse_movie_info_reader};
    use std::io::{self, Read, Seek, SeekFrom};

    struct ReadWindow<'a> {
        reader: io::Cursor<&'a [u8]>,
        media_start: u64,
        read_bytes: usize,
    }
    impl Read for ReadWindow<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            assert!(self.reader.position() + buf.len() as u64 <= self.media_start);
            let n = self.reader.read(buf)?;
            self.read_bytes += n;
            Ok(n)
        }
    }
    impl Seek for ReadWindow<'_> {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.reader.seek(position)
        }
    }

    let ftyp = make_box(FourCC::new(*b"ftyp"), b"isom\0\0\0\0isom").unwrap();
    for prefix_size in 0..24 {
        let mut mvhd = [0; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&(320 + prefix_size as u32).to_be_bytes());
        let moov = make_box(
            FourCC::new(*b"moov"),
            &make_box(FourCC::new(*b"mvhd"), &mvhd).unwrap(),
        )
        .unwrap();
        let media_len = 4096 * (prefix_size + 1);
        for size in [0, (media_len + 8) as u32] {
            let mut data = vec![0xa3; prefix_size];
            data.extend(&ftyp);
            data.extend(&moov);
            data.extend(size.to_be_bytes());
            data.extend(b"mdat");
            let media_start = data.len();
            data.resize(media_start + media_len, 0x4a);
            let base = ReadWindow {
                reader: io::Cursor::new(data.as_slice()),
                media_start: media_start as u64,
                read_bytes: 0,
            };
            let mut reader = base;
            reader.seek(SeekFrom::Start(prefix_size as u64)).unwrap();
            let expected = parse_movie_info(&data[prefix_size..]).unwrap();
            assert_eq!(
                parse_movie_info_reader(&mut reader, moov.len()).unwrap(),
                expected
            );
            assert_eq!(reader.read_bytes, ftyp.len() + moov.len() + 16);
            reader.seek(SeekFrom::Start(prefix_size as u64)).unwrap();
            assert!(matches!(
                parse_movie_info_reader(&mut reader, moov.len() - 1),
                Err(FormatError::Unsupported {
                    context: "moov box size",
                    ..
                })
            ));
        }
    }
}
