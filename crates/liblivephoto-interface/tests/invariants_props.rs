mod common;

use std::io::{self, Cursor, Write};

use liblivephoto::{Input, MotionPhoto, ParseOptions, RelationshipKind};
use liblivephoto_interface::{
    process, process_streaming_reader, OperationFile, OperationResult, MAX_INPUT,
};
use serde_json::{json, Value};

fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

struct Wire<'a>(&'a [u8]);

impl<'a> Wire<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (field, rest) = self.0.split_at(n);
        self.0 = rest;
        field
    }

    fn count(&mut self) -> usize {
        u32::from_be_bytes(self.take(4).try_into().unwrap()) as usize
    }

    fn field(&mut self) -> &'a [u8] {
        let n = self.count();
        self.take(n)
    }

    fn read_envelope(mut self) -> (Value, Vec<OperationFile>) {
        assert_eq!(self.take(4), b"LLP1");
        let metadata = serde_json::from_slice(self.field()).unwrap();
        let count = self.count();
        let mut files = Vec::with_capacity(count);
        for _ in 0..count {
            let mime = std::str::from_utf8(self.field()).unwrap().into();
            let name = std::str::from_utf8(self.field()).unwrap().into();
            let id = i64::from_be_bytes(self.take(8).try_into().unwrap());
            assert!(id >= -1);
            let resource_id = usize::try_from(id).ok();
            let bytes = self.field().to_vec();
            files.push(OperationFile {
                name,
                mime,
                resource_id,
                bytes,
            });
        }
        assert!(self.0.is_empty());
        (metadata, files)
    }
}

#[test]
fn envelope_counts_utf8_bytes_wrappers_and_raw_payloads_exactly() {
    let mut seed = 0xd472_e770_2c99_3b13;
    for count in 0..64 {
        let files: Vec<_> = (0..count)
            .map(|i| {
                let width = next(&mut seed) as usize % 128;
                OperationFile {
                    name: format!("影像-{i}.bin"),
                    mime: "application/octet-stream".into(),
                    resource_id: (i % 3 != 0).then_some(i),
                    bytes: (0..width).map(|_| next(&mut seed) as u8).collect(),
                }
            })
            .collect();
        let time = (next(&mut seed) as i64).to_string();
        let result = OperationResult {
            success: count % 2 == 0,
            metadata: json!({"presentationTime": {"value": time, "timescale": 601}, "note": "原始字节"}),
            files,
        };
        let wanted_metadata = json!({"success": result.success, "metadata": result.metadata});
        let calculated = 12
            + serde_json::to_vec(&wanted_metadata).unwrap().len()
            + result
                .files
                .iter()
                .map(|file| 20 + file.name.len() + file.mime.len() + file.bytes.len())
                .sum::<usize>();
        let data = result.clone().into_envelope().unwrap();
        assert_eq!(data.len(), calculated);
        assert_eq!(Wire(&data).read_envelope(), (wanted_metadata, result.files));
    }
}

#[test]
fn request_and_file_count_caps_are_inclusive() {
    let mut exact = r#"{"action":"version"}"#.to_owned();
    const REQUEST_CAP: usize = 1024 * 1024;
    exact.extend(std::iter::repeat_n(' ', REQUEST_CAP - exact.len()));
    assert!(process(&exact, &[], &[]).success);
    exact.push(' ');
    assert_eq!(
        process(&exact, &[], &[]).metadata["error"]["code"],
        "inputLimit"
    );

    let shared = vec![0; MAX_INPUT / 2 + 1];
    let request = r#"{"action":"version"}"#;
    let exact = process(request, &shared, &shared[..shared.len() - 2]);
    assert_eq!(
        exact.metadata["error"]["message"],
        "this operation accepts one input"
    );
    let too_large = process(request, &shared, &shared[..shared.len() - 1]);
    assert!(!too_large.success);
    assert!(too_large.files.is_empty());
    assert_eq!(too_large.metadata["error"]["code"], "inputLimit");

    let mut result = OperationResult {
        success: true,
        metadata: json!({}),
        files: Vec::new(),
    };
    for count in [4095, 4096, 4097] {
        result.files.resize_with(count, || OperationFile {
            name: String::new(),
            mime: String::new(),
            resource_id: None,
            bytes: Vec::new(),
        });
        let encoded = result.clone().into_envelope();
        if count == 4097 {
            assert_eq!(encoded.unwrap_err(), "response budget exceeded");
        } else {
            assert_eq!(Wire(&encoded.unwrap()).read_envelope().1.len(), count);
        }
    }
}

#[test]
fn extraction_keeps_distinct_shared_ids_in_arbitrary_request_order() {
    let mut seed = 0x99f2_76b9_29ed_9bb7;
    let video = common::movie(1000, 1);
    for count in 2..17 {
        let directory: String = (0..count).map(|i| format!(
            r#"<rdf:li><Container:Item Item:Mime="application/octet-stream" Item:Semantic="Opaque{i}" Item:Length="0"/></rdf:li>"#
        )).collect();
        let still = common::jpeg(&common::xmp(video.len(), 0, &directory));
        let input = [still, video.clone()].concat();
        let photo =
            MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::compatible()).unwrap();
        let mut ids: Vec<_> = photo
            .resources()
            .filter(|r| {
                r.relationship
                    .as_ref()
                    .is_some_and(|rel| rel.kind == RelationshipKind::SharedData)
            })
            .map(|r| r.id.0)
            .collect();
        assert_eq!(ids.len(), count);
        for i in (1..ids.len()).rev() {
            ids.swap(i, next(&mut seed) as usize % (i + 1));
        }
        let result = process(
            &json!({"action": "extract", "resourceIds": ids}).to_string(),
            &input,
            &[],
        );
        assert!(result.success, "{}", result.metadata);
        assert_eq!(result.files.len(), ids.len());
        for (&id, file) in ids.iter().zip(&result.files) {
            assert_eq!(file.resource_id, Some(id));
            assert_eq!(&file.bytes, photo.still_bytes().unwrap());
        }
        let (_, files) = Wire(&result.clone().into_envelope().unwrap()).read_envelope();
        assert_eq!(files, result.files);
        ids.push(ids[0]);
        assert_rejected_selection(&ids, &input, "invalid/duplicate resource ID");
        *ids.last_mut().unwrap() = 10_000;
        assert_rejected_selection(&ids, &input, "resource ID missing");
    }
}

fn assert_rejected_selection(ids: &[usize], data: &[u8], error: &str) {
    let result = process(
        &json!({"action": "extract", "resourceIds": ids}).to_string(),
        data,
        &[],
    );
    assert!(!result.success);
    assert!(result.files.is_empty());
    assert_eq!(result.metadata["error"]["code"], "invalidRequest");
    assert_eq!(result.metadata["error"]["message"], error);
    assert!(Wire(&result.into_envelope().unwrap())
        .read_envelope()
        .1
        .is_empty());
}

struct FailAfter {
    remaining: usize,
    prefix: Vec<u8>,
}

impl Write for FailAfter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.remaining == 0 {
            return Err(io::Error::other("injected output limit"));
        }
        let n = self.remaining.min(bytes.len());
        self.prefix.extend_from_slice(&bytes[..n]);
        self.remaining -= n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn streamed_demux_and_buffered_demux_preserve_payloads_and_report_write_errors() {
    let mut seed = 0x85d5_cb59_0d05_5fb1;
    let request = r#"{"action":"demux"}"#;
    for n in 1..33 {
        let time = (next(&mut seed) % u64::from(n)) as i64 * 1000;
        let movie = common::many_frame_movie(n, 1);
        let still = common::jpeg(&common::xmp(movie.len(), time, ""));
        let input = [still, movie].concat();
        let buffered = process(request, &input, &[]);
        assert!(buffered.success);
        let mut output = Vec::new();
        process_streaming_reader(request, &mut Cursor::new(input.as_slice()), &mut output).unwrap();
        let (metadata, files) = Wire(&output).read_envelope();
        assert_eq!(metadata["success"], true);
        assert_eq!(
            metadata["metadata"]["presentationTime"]["value"],
            time.to_string()
        );
        assert_eq!(files, buffered.files);
        for limit in [
            0,
            4,
            output.len() - 1,
            next(&mut seed) as usize % output.len(),
        ] {
            let mut writer = FailAfter {
                remaining: limit,
                prefix: Vec::new(),
            };
            assert!(process_streaming_reader(
                request,
                &mut Cursor::new(input.as_slice()),
                &mut writer
            )
            .is_err());
            assert_eq!(writer.prefix, output[..limit]);
        }
    }
}
