use crate::bytes::*;
use crate::{Oracle, BYTE};
use liblivephoto::{Input, MediaTime, MotionPhoto, ParseOptions};
use serde_json::Value;

const VIVO: &str = "http://ns.vivo.com/photos/1.0/camera/";

pub(super) const STANDARD: &[Oracle] = &[
    ("VIVO-REC-004", BYTE, heif_image_collision),
    ("VIVO-READ-001", BYTE, s60_and_sdr_layout),
];

fn heif_image_collision(clause: &Value) {
    for (expected, bytes) in fixtures(clause) {
        let start = expected["heif_start"].as_u64().unwrap() as usize;
        assert_eq!(&bytes[start + 4..start + 12], b"ftypheic");
        assert!(bytes.ends_with(b"cameralbum!"));
        for options in [ParseOptions::compatible(), ParseOptions::forensic()] {
            assert!(MotionPhoto::parse(Input::SingleFile(&bytes), options).is_err());
        }
    }
}

fn s60_and_sdr_layout(clause: &Value) {
    for (expected, bytes) in fixtures(clause) {
        let asset = strict(&bytes);
        let still_end = expected["video_start"].as_u64().unwrap() as usize;
        let video_size = expected["video_length"].as_u64().unwrap() as usize;
        let video = asset.motion_video_bytes().unwrap();
        assert_eq!(asset.still_bytes().unwrap(), &bytes[..still_end]);
        assert_eq!(video, &bytes[still_end..][..video_size]);
        assert_eq!(
            asset.presentation_time(),
            MediaTime::new(expected["cover_us"].as_i64().unwrap(), 1_000_000)
        );
        let xmp = xmp(asset.still_bytes().unwrap());
        let kit = expected["media_kit"].as_str().unwrap();
        assert_eq!(xmp.property(VIVO, "VMediaKitVersion"), Some(kit));
        let ext = expected["uuid"].as_object().unwrap();
        for (marker, spec) in ext {
            let start = spec[0].as_u64().unwrap() as usize;
            let size = spec[1].as_u64().unwrap() as usize;
            assert_eq!(&bytes[start..start + 4], &(size as u32).to_be_bytes());
            assert_eq!(&bytes[start + 4..start + 8], b"uuid");
            assert_eq!(&bytes[start + 8..start + 24], marker.as_bytes());
            assert!(start >= still_end && start + size <= bytes.len());
        }
    }
}

#[cfg(feature = "experimental-vendors")]
mod experimental {
    use super::*;
    use crate::{common, ALGEBRA};
    use liblivephoto::experimental_oplus::{write_oplus_jpeg, OplusJpegOptions};
    use liblivephoto::experimental_vivo::{
        extract_hdr_gain_map, extract_original_cover, frame_index_to_ms, ms_to_frame_index,
        parse_vivo_pair, resolve_cover_time, still_media_end, write_vivo_pair_minimal,
        write_vivo_single_file, VivoCoverTimeSource, VivoExtendStream, VivoExtendStreamEntry,
        VivoFooter, VivoSingleFileOptions, VivoWriteOptions,
    };
    use liblivephoto::UnmappedPolicy;
    use serde_json::json;

    pub(super) const CASES: &[Oracle] = &[
        ("VIVO-REC-001", BYTE, pair_id),
        ("VIVO-READ-002", BYTE, footer_layout),
        ("VIVO-READ-003", BYTE, stream_layout),
        ("VIVO-READ-004", ALGEBRA, timing),
        ("VIVO-READ-006", BYTE, best_moment_tail),
        ("VIVO-EDIT-001", BYTE, transfer_priority),
        ("VIVO-EDIT-002", ALGEBRA, reboxed_offsets),
        ("VIVO-EDIT-003", BYTE, replace_compound_jpeg),
        ("VIVO-EDIT-005", ALGEBRA, cross_vendor_remux),
        ("VIVO-SAVE-001", BYTE, single_file_fields),
        ("VIVO-SAVE-002", BYTE, tag700_in_sync),
        ("VIVO-SAVE-003", ALGEBRA, stable_writers),
        ("VIVO-SAVE-004", BYTE, json_limits),
    ];

    const ID_KEY: &str = "com.android.camera.livephoto";
    const INFO: &[u8] = b"vivoMediaExtInfo";
    const STREAM: &[u8] = b"vivoMediaEStream";
    const ID: &str = "1234567890123456789012345678";

    fn footer(identifier: &str, boxed: bool) -> VivoFooter {
        VivoFooter {
            fields: json!({(ID_KEY): identifier, "version": 2203})
                .as_object()
                .unwrap()
                .clone(),
            identifier: identifier.into(),
            prefix: if boxed {
                b"vivoMediaExtInfovivo".to_vec()
            } else {
                b"vivo".to_vec()
            },
            refocus_algo_source: None,
            legacy_tail_only: false,
            start: 0,
        }
    }

    fn write(photo: &MotionPhoto<'_>, options: &VivoSingleFileOptions) -> Vec<u8> {
        write_vivo_single_file(photo, options, UnmappedPolicy::PreserveSidecars)
            .unwrap()
            .files
            .remove(0)
            .bytes
    }

    fn pair_id(clause: &Value) {
        let width = number(clause, "identifier_bytes") as usize;
        let movie = common::movie(1000, 1);
        for (still_id, movie_id, matches) in
            [(ID, ID, true), (ID, "2111111111222222222233333333", false)]
        {
            assert_eq!(still_id.len(), width);
            assert_eq!(movie_id.len(), width);
            let jpg = [JPEG, &footer(still_id, false).encode().unwrap()].concat();
            let mp4 = [
                movie.as_slice(),
                &common::boxed(b"uuid", &footer(movie_id, true).encode().unwrap()),
            ]
            .concat();
            let pair = parse_vivo_pair(&jpg, &mp4, None);
            assert_eq!(pair.is_ok(), matches);
            if let Ok(pair) = pair {
                assert_eq!(pair.identifier, still_id);
            }
        }
    }

    fn footer_layout(clause: &Value) {
        let magic: Vec<_> = param(clause, "magic")
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u8)
            .collect();
        let base = number(clause, "tail_bytes") as usize;
        let extra = number(clause, "refocus_bytes") as usize;
        for refocus in [None, Some(1), Some(254)] {
            let input = VivoFooter {
                refocus_algo_source: refocus,
                ..footer(ID, false)
            };
            let bytes = input.encode().unwrap();
            let end_length = base + if refocus.is_some() { extra } else { 0 };
            let begin = bytes.len() - end_length;
            assert!(bytes[..begin].ends_with(string(clause, "json_marker").as_bytes()));
            // The 12-byte refocus block, when present, is [0, 0, 0, source, 0..]
            // immediately before the 47-byte tail. Assert the content, so moving
            // the block in both encoder and parser is detected.
            let tail_start = match refocus {
                Some(source) => {
                    let mut expected = [0u8; 12];
                    expected[3] = source;
                    assert_eq!(&bytes[begin..begin + extra], &expected, "refocus block");
                    assert_eq!(source, bytes[begin + 3]);
                    assert_eq!(&bytes[begin..begin + 3], &[0u8, 0, 0]);
                    assert_eq!(&bytes[begin + 4..begin + extra], &[0u8; 8]);
                    begin + extra
                }
                None => begin,
            };
            let tail = &bytes[tail_start..];
            assert_eq!(&tail[..4], &47u32.to_be_bytes(), "tail length");
            assert_eq!(&tail[4..32], ID.as_bytes(), "tail ID");
            assert_eq!(&tail[32..36], &[255; 4], "tail separator");
            assert_eq!(&tail[36..], magic.as_slice(), "tail magic");
            assert_eq!(tail.len(), base);
            let n = u32::from_be_bytes(bytes[begin - 15..begin - 11].try_into().unwrap()) as usize;
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes[begin - 15 - n..begin - 15]).unwrap()
                    [ID_KEY],
                ID
            );
            assert!(bytes.ends_with(&magic));
            assert_eq!(VivoFooter::parse(&bytes).unwrap(), input);

            let bare_tail = &bytes[begin..];
            let legacy = VivoFooter {
                legacy_tail_only: true,
                ..input
            };
            assert_eq!(legacy.encode().unwrap(), bare_tail);
            let legacy_jpeg = [JPEG, bare_tail].concat();
            let parsed = VivoFooter::parse(&legacy_jpeg).unwrap();
            assert!(parsed.legacy_tail_only);
            assert_eq!(parsed.identifier, ID);
            assert_eq!(parsed.refocus_algo_source, refocus);
            assert_eq!(parsed.start, JPEG.len());
            assert!((0..bytes.len()).all(|end| VivoFooter::parse(&bytes[..end]).is_err()));

            let mut bad = bytes;
            let length_position = bad.len() - base;
            bad[length_position..length_position + 4].copy_from_slice(&48u32.to_be_bytes());
            assert!(VivoFooter::parse(&bad).is_err());
        }
        let mut invalid = footer(ID, false);
        invalid.refocus_algo_source = Some(0);
        assert!(invalid.encode().is_err());
        invalid.refocus_algo_source = None;
        invalid.fields.insert(ID_KEY.into(), json!("different"));
        assert!(invalid.encode().is_err());
    }

    fn best_moment_tail(clause: &Value) {
        let suffix: Vec<u8> = param(clause, "suffix")
            .as_array()
            .unwrap()
            .iter()
            .map(|byte| byte.as_u64().unwrap() as u8)
            .collect();
        assert_eq!(suffix.len() as u64, number(clause, "tail_bytes"));
        let video = common::movie(1200, 1);
        for refocus in [None, Some(17)] {
            let still_tail = VivoFooter {
                refocus_algo_source: refocus,
                ..footer(ID, false)
            };
            let jpg = [JPEG, &still_tail.encode().unwrap(), &suffix].concat();
            let boxed = common::boxed(
                b"uuid",
                &[footer(ID, true).encode().unwrap(), suffix.clone()].concat(),
            );
            let mp4 = [video.as_slice(), &boxed].concat();
            let pair = parse_vivo_pair(&jpg, &mp4, None).unwrap();
            assert_eq!(pair.still_footer.identifier, ID);
            assert_eq!(pair.still_footer.refocus_algo_source, refocus);
            assert_eq!(pair.still_footer.start, JPEG.len());
            assert_eq!(pair.movie_footer.start, video.len() + 8);
            assert_eq!(still_media_end(&jpg).unwrap(), JPEG.len());
            let mut invalid = jpg;
            let length_offset = invalid.len() - suffix.len() + 7;
            invalid[length_offset] = 30;
            assert!(VivoFooter::parse(&invalid).is_err());
        }
        assert!(VivoFooter::parse(&[JPEG, &suffix].concat()).is_err());
    }

    fn stream_layout(clause: &Value) {
        let entries = vec![
            VivoExtendStreamEntry {
                key: 0x10001,
                stream_type: 1,
                data: b"cover".to_vec(),
            },
            VivoExtendStreamEntry {
                key: 0x30001,
                stream_type: 0,
                data: b"gain".to_vec(),
            },
        ];
        let bytes = VivoExtendStream::encode_raw(&entries).unwrap();
        let count_width = number(clause, "count_bytes") as usize;
        let item_width = number(clause, "entry_bytes") as usize;
        let count_start = bytes.len() - count_width;
        assert_eq!(&bytes[count_start..count_start + 11], b"streamcount");
        assert_eq!(&bytes[count_start + 11..], &2u16.to_be_bytes());
        let index_start = count_start - entries.len() * item_width;
        assert!(bytes[..index_start].starts_with(b"streamdata"));
        for (i, entry) in entries.iter().enumerate() {
            let start = index_start + i * item_width;
            let item = &bytes[start..start + item_width];
            assert_eq!(&item[..10], b"streaminfo");
            assert_eq!(&item[10..14], &entry.key.to_be_bytes());
            assert_eq!(item[14], entry.stream_type);
            assert_eq!(
                u32::from_be_bytes(item[15..19].try_into().unwrap()) as usize,
                entry.data.len()
            );
        }
        let parsed = VivoExtendStream::parse(&bytes, bytes.len(), false)
            .unwrap()
            .unwrap();
        assert_eq!(parsed.entries, entries);
        let jpeg = [JPEG, &bytes, &footer(ID, false).encode().unwrap()].concat();
        assert_eq!(still_media_end(&jpeg).unwrap(), JPEG.len());
        assert_eq!(
            extract_hdr_gain_map(&jpeg).unwrap().as_deref(),
            Some(b"gain".as_slice())
        );
        let mut invalid = bytes;
        invalid[index_start + 15..index_start + 19].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(VivoExtendStream::parse(&invalid, invalid.len(), false).is_err());
    }

    fn timing(clause: &Value) {
        let frame_bias = number(clause, "frame_to_ms_bias");
        let ms_bias = number(clause, "ms_to_frame_bias");
        for fps in [30, 60] {
            for frame in [0, 1, 2, 29, 30, 59, 100001] {
                let expected = (u64::from(frame) * 1000 + frame_bias) / u64::from(fps);
                assert_eq!(u64::from(frame_index_to_ms(frame, fps).unwrap()), expected);
                let inverse = (expected * u64::from(fps) + ms_bias) / 1000;
                assert_eq!(
                    u64::from(ms_to_frame_index(expected as u32, fps).unwrap()),
                    inverse
                );
            }
        }
        assert!(frame_index_to_ms(u32::MAX, 1).is_err());
        assert!(ms_to_frame_index(u32::MAX, u32::MAX).is_err());

        // At 30 fps these frames give (frame * 1000) mod fps == 20. The +15
        // numerator bias then changes the rounded millisecond, so the bias is
        // pinned rather than inferred from one arbitrary frame.
        for frame in [2u32, 5, 8, 11] {
            let residue = (u64::from(frame) * 1000) % 30;
            assert_eq!(residue, 20, "frame {frame} residue");
            let biased = u64::from(frame_index_to_ms(frame, 30).unwrap());
            let unbiased = u64::from(frame) * 1000 / 30;
            assert_eq!(biased, (u64::from(frame) * 1000 + 15) / 30);
            assert_ne!(biased, unbiased, "frame {frame} must expose the 15 bias");
        }
        // The +500 bias changes the rounded frame index at these inputs.
        for (ms, fps) in [(25u32, 60u32), (50, 30), (150, 30)] {
            let residue = (u64::from(ms) * u64::from(fps)) % 1000;
            assert_eq!(residue, 500, "({ms}, {fps}) residue");
            let biased = u64::from(ms_to_frame_index(ms, fps).unwrap());
            let unbiased = u64::from(ms) * u64::from(fps) / 1000;
            assert_eq!(biased, (u64::from(ms) * u64::from(fps) + 500) / 1000);
            assert_ne!(biased, unbiased, "({ms}, {fps}) must expose the 500 bias");
        }
        let mut keys = json!({
            "com.android.camera.imageTime": 200,
            "com.vivo.gallery.livePhoto.newCoverTime": 905,
            "com.vivo.gallery.livePhoto.iosVersion": 1,
        })
        .as_object()
        .unwrap()
        .clone();
        let time = resolve_cover_time(&keys, Some(60)).unwrap().unwrap();
        assert_eq!(time.time.value, 0);
        assert_eq!(time.source, VivoCoverTimeSource::IosVersionZero);
        keys.remove("com.vivo.gallery.livePhoto.iosVersion");
        let time = resolve_cover_time(&keys, Some(60)).unwrap().unwrap();
        assert_eq!(time.time.value, 905_000);
        assert_eq!(time.source, VivoCoverTimeSource::NewCoverTimeMs);
        keys.remove("com.vivo.gallery.livePhoto.newCoverTime");
        let time = resolve_cover_time(&keys, Some(60)).unwrap().unwrap();
        assert_eq!(time.time.value, 3_333_000);
        assert_eq!(
            time.source,
            VivoCoverTimeSource::ImageTimeFrameIndex {
                frame_index: 200,
                fps: 60,
            }
        );
    }

    fn stream(key: u32, value: &[u8]) -> VivoExtendStreamEntry {
        VivoExtendStreamEntry {
            key,
            stream_type: 0,
            data: value.to_vec(),
        }
    }

    fn transfer_priority(clause: &Value) {
        let key = number(clause, "duplicate_key") as u32;
        let still_streams =
            VivoExtendStream::encode_raw(&[stream(key, b"old still"), stream(7, b"keep still")])
                .unwrap();
        let mut still_footer = footer(ID, false);
        still_footer
            .fields
            .insert("com.android.camera.hdr".into(), json!(1));
        still_footer
            .fields
            .insert("com.vivo.xdr.maxGain".into(), json!(3.5));
        let jpeg = [JPEG, &still_streams, &still_footer.encode().unwrap()].concat();
        let movie_streams =
            VivoExtendStream::encode_box(&[stream(key, b"new movie"), stream(8, b"keep movie")])
                .unwrap();
        let mut movie_footer = footer(ID, true);
        let cleared = param(clause, "clear").as_array().unwrap();
        for field in cleared {
            movie_footer
                .fields
                .insert(field.as_str().unwrap().to_owned(), json!(123));
        }
        let movie = [
            common::movie(1000, 1),
            movie_streams,
            common::boxed(b"uuid", &movie_footer.encode().unwrap()),
        ]
        .concat();
        let output = write(&parts(&jpeg, &movie, 620_000), &Default::default());
        let candidate = strict(&output);
        let output_movie = candidate.motion_video_bytes().unwrap();
        let parsed_footer = VivoFooter::parse(output_movie).unwrap();
        assert_eq!(parsed_footer.fields["com.android.camera.hdr"], 1);
        assert_eq!(parsed_footer.fields["com.vivo.xdr.maxGain"], 3.5);
        for field in cleared {
            assert!(!parsed_footer.fields.contains_key(field.as_str().unwrap()));
        }
        let streams = VivoExtendStream::parse(output_movie, parsed_footer.start - 8, true)
            .unwrap()
            .unwrap();
        assert_eq!(streams.get(key).unwrap().data, b"new movie");
        assert_eq!(streams.get(7).unwrap().data, b"keep still");
        assert_eq!(streams.get(8).unwrap().data, b"keep movie");
        assert!(!candidate
            .still_bytes()
            .unwrap()
            .windows(11)
            .any(|w| w == b"streamcount"));
    }

    fn reboxed_offsets(clause: &Value) {
        let video = common::movie(1200, 1);
        let batch = footer(ID, true).encode().unwrap();
        let padding = common::boxed(b"free", b"independent retained atom");
        let compound = [
            video.as_slice(),
            &common::boxed(b"uuid", &batch),
            &padding,
            &common::boxed(b"uuid", &batch),
        ]
        .concat();
        let result = write(&parts(JPEG, &compound, 700_000), &Default::default());
        let result_photo = strict(&result);
        let new_video = result_photo.motion_video_bytes().unwrap();
        assert_eq!(&new_video[..video.len()], video);
        let boxes =
            liblivephoto_format::isobmff::parse_boxes(new_video, 0..new_video.len()).unwrap();
        let last = boxes.last().unwrap();
        assert_eq!(last.kind.as_bytes(), b"uuid");
        assert!(new_video[last.data_start..last.data_end].starts_with(INFO));
        assert_eq!(
            boxes
                .iter()
                .filter(|b| b.kind.as_bytes() == b"uuid")
                .count() as u64,
            number(clause, "active_ext_info_boxes")
        );
        let patch = &new_video[video.len() + 4..video.len() + 8];
        assert_eq!(patch, b"free");
        let end_of_old = video.len() + batch.len() + 8;
        assert_eq!(&new_video[end_of_old..end_of_old + padding.len()], padding);
        assert_eq!(write(&result_photo, &Default::default()), result);
    }

    fn replace_compound_jpeg(clause: &Value) {
        let time = number(clause, "new_cover_us") as i64;
        let original = common::movie(1100, 1);
        let replacement = common::movie(2100, 1);
        let orig_streams = VivoExtendStream::encode_box(&[stream(33, b"old movie only")]).unwrap();
        let orig_mp4 = [
            original,
            orig_streams,
            common::boxed(b"uuid", &footer(ID, true).encode().unwrap()),
        ]
        .concat();
        for old_still in [
            write_android(&parts(JPEG, &orig_mp4, 720_000)),
            write(&parts(JPEG, &orig_mp4, 720_000), &Default::default()),
        ] {
            let result = write(&parts(&old_still, &replacement, time), &Default::default());
            let parsed = strict(&result);
            assert_eq!(parsed.presentation_time(), MediaTime::new(time, 1_000_000));
            let actual_movie = parsed.motion_video_bytes().unwrap();
            assert!(actual_movie.starts_with(&replacement));
            assert!(!actual_movie.windows(STREAM.len()).any(|w| w == STREAM));
            assert!(parsed.still_bytes().unwrap().ends_with(&JPEG[2..]));
        }
    }

    fn cross_vendor_remux(clause: &Value) {
        let oplus_camera = string(clause, "oplus_namespace");
        for (_, data) in fixtures(clause) {
            let xiaomi = strict(&data);
            let oplus = write_oplus_jpeg(
                &xiaomi,
                &OplusJpegOptions::default(),
                UnmappedPolicy::PreserveSidecars,
            )
            .unwrap()
            .files
            .remove(0)
            .bytes;
            let oplus_photo = read(&oplus);
            let vivo = write(&oplus_photo, &Default::default());
            let vivo_photo = strict(&vivo);
            verify_gain_map_edit(&data, &oplus);
            verify_gain_map_edit(&oplus, &vivo);
            assert_eq!(vivo_photo.presentation_time(), xiaomi.presentation_time());
            assert_eq!(
                liblivephoto::apple::media_payloads(vivo_photo.motion_video_bytes().unwrap())
                    .unwrap(),
                liblivephoto::apple::media_payloads(xiaomi.motion_video_bytes().unwrap()).unwrap(),
            );
            let meta = xmp(&vivo);
            for tag in ["OLivePhotoVersion", "VideoLength"] {
                assert!(xmp(&oplus).property(oplus_camera, tag).is_some());
                assert_eq!(meta.property(oplus_camera, tag), None);
            }
            assert_eq!(write(&vivo_photo, &Default::default()), vivo);
        }
    }

    fn single_file_fields(clause: &Value) {
        let video = common::movie(1000, 1);
        let result = write(&parts(JPEG, &video, 930_000), &Default::default());
        let sample = strict(&result);
        let meta = xmp(&result);
        assert_eq!(meta.property(CAMERA, "MotionPhoto"), Some("1"));
        assert_eq!(
            meta.property(VIVO, "VMotionPhotoVersion"),
            Some(string(clause, "vivo_version"))
        );
        assert_eq!(
            meta.property(VIVO, "VMotionPhotoSource"),
            Some(string(clause, "vivo_source"))
        );
        assert_eq!(
            meta.property(VIVO, "VMediaKitVersion"),
            Some(string(clause, "media_kit"))
        );
        let video = sample.motion_video_bytes().unwrap();
        assert_eq!(
            attr(meta.motion_item().unwrap(), ITEM, "Length")
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            video.len()
        );
        assert_eq!(
            VivoFooter::parse(video).unwrap().identifier,
            string(clause, "default_identifier")
        );
    }

    fn tag700(exif_xmp: &[u8]) -> Vec<u8> {
        // Independent TIFF fixture with an IFD0 XMP entry and little-endian offsets.
        let mut tiff = b"II*\0\x08\0\0\0\x01\0\xbc\x02\x01\0".to_vec();
        tiff.extend_from_slice(&(exif_xmp.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&26u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(exif_xmp);
        [
            &JPEG[..2],
            app(0xe1, &[b"Exif\0\0".as_slice(), tiff.as_slice()].concat()).as_slice(),
            &JPEG[2..],
        ]
        .concat()
    }

    fn tag700_in_sync(clause: &Value) {
        let length = number(clause, "payload_padding") as usize;
        let movie = common::movie(1000, 1);
        let base = packet_with_description("c:MicroVideo=\"0\"", "");
        for padding in [0, length] {
            let original = [base.as_bytes(), &vec![b' '; padding]].concat();
            let before = tag700(&original);
            let bytes = write(&parts(&before, &movie, 610_000), &Default::default());
            let candidate = strict(&bytes);
            let still = candidate.still_bytes().unwrap();
            let exif = liblivephoto_format::jpeg_exif_tiff(still).unwrap().unwrap();
            let actual = liblivephoto_format::exif_xmp(&exif).unwrap();
            if padding == 0 {
                assert_eq!(actual.as_deref(), Some(packet(still)));
            } else {
                assert_eq!(actual, None);
            }
            assert_eq!(write(&candidate, &Default::default()), bytes);
        }
    }

    fn stable_writers(clause: &Value) {
        let video = common::movie(1000, 1);
        let original = parts(JPEG, &video, 669_000);
        let options = VivoWriteOptions {
            embed_original_cover: true,
            ..Default::default()
        };
        let dual = write_vivo_pair_minimal(
            &original,
            string(clause, "pair_identifier"),
            &options,
            UnmappedPolicy::Reject,
        )
        .unwrap();
        let expected_identifier = string(clause, "pair_identifier");
        let first_pair =
            parse_vivo_pair(&dual.files[0].bytes, &dual.files[1].bytes, Some(30)).unwrap();
        assert_eq!(first_pair.identifier, expected_identifier);
        assert_eq!(first_pair.still_footer.identifier, expected_identifier);
        assert_eq!(first_pair.movie_footer.identifier, expected_identifier);
        let embedded_cover = extract_original_cover(&dual.files[1].bytes)
            .unwrap()
            .unwrap();
        assert_eq!(
            embedded_cover,
            dual.files[0].bytes[..first_pair.still_footer.start]
        );
        assert_eq!(
            liblivephoto_format::jpeg_image_end(&embedded_cover, 0).unwrap(),
            embedded_cover.len()
        );
        let input = parts(&dual.files[0].bytes, &dual.files[1].bytes, 669_000);
        let repeat = write_vivo_pair_minimal(
            &input,
            expected_identifier,
            &options,
            UnmappedPolicy::Reject,
        )
        .unwrap();
        assert_eq!(dual.files, repeat.files);
        let repeated_pair =
            parse_vivo_pair(&repeat.files[0].bytes, &repeat.files[1].bytes, Some(30)).unwrap();
        assert_eq!(repeated_pair.identifier, expected_identifier);
        assert_eq!(repeated_pair.still_footer.identifier, expected_identifier);
        assert_eq!(repeated_pair.movie_footer.identifier, expected_identifier);
        for (_, data) in fixtures(clause) {
            let one = write(&strict(&data), &Default::default());
            assert_eq!(one, write(&strict(&one), &Default::default()));
        }
    }

    fn json_limits(clause: &Value) {
        let maximum = number(clause, "json_max_read") as usize;
        let mut footer = footer(ID, false);
        footer.fields.insert("pad".into(), json!(""));
        let overhead = serde_json::to_vec(&footer.fields).unwrap().len();
        footer
            .fields
            .insert("pad".into(), json!("x".repeat(maximum - overhead - 1)));
        let allowed = footer.encode().unwrap();
        assert!(VivoFooter::parse(&allowed).is_ok());
        let position = allowed.len() - 47 - 11 - 4;
        assert_eq!(
            u32::from_be_bytes(allowed[position..position + 4].try_into().unwrap()) as usize,
            maximum - 1
        );

        footer
            .fields
            .insert("pad".into(), json!("x".repeat(maximum - overhead)));
        assert!(footer.encode().is_err());
        let fields = serde_json::to_vec(&footer.fields).unwrap();
        let at_read_limit = [
            b"vivo".as_slice(),
            &fields,
            &(maximum as u32).to_be_bytes(),
            &allowed[position + 4..],
        ]
        .concat();
        assert!(VivoFooter::parse(&at_read_limit).is_ok());
        let mut too_large = at_read_limit;
        let at = too_large.len() - 47 - 11 - 4;
        too_large[at..at + 4].copy_from_slice(&((maximum + 1) as u32).to_be_bytes());
        assert!(VivoFooter::parse(&too_large).is_err());
    }
}

#[cfg(feature = "experimental-vendors")]
pub(super) const EXPERIMENTAL: &[Oracle] = experimental::CASES;
