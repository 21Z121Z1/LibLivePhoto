//! Streaming operation entry points for paths and file descriptors.
//!
//! The byte-array \`process\` API stays bounded by MAX_INPUT. These functions read
//! a local file or descriptor through Read + Seek and write one LLP1 envelope,
//! so a host can probe or export a file larger than the in-memory budget.
use liblivephoto::{
    probe_reader, ByteRange, MotionPhotoReadError, MotionPhotoStream, ProbeOptions, ProbeResult,
    StreamingLimits,
};
use serde_json::{json, Value};
use std::io::{Read, Seek, Write};

/// File-size budget for streaming readers. Metadata buffers inside the probe
/// and streaming export stay independently bounded.
pub const MAX_STREAM_INPUT: u64 = 2 * 1024 * 1024 * 1024;

fn probe_options(request: &Value) -> ProbeOptions {
    if request["strict"].as_bool() == Some(true) {
        ProbeOptions {
            max_input_bytes: MAX_STREAM_INPUT,
            ..ProbeOptions::strict()
        }
    } else {
        ProbeOptions {
            max_input_bytes: MAX_STREAM_INPUT,
            ..ProbeOptions::compatible()
        }
    }
}

fn write_field(writer: &mut impl Write, value: &[u8]) -> std::io::Result<()> {
    let length = u32::try_from(value.len())
        .map_err(|_| std::io::Error::other("streaming response field too large"))?;
    writer.write_all(&length.to_be_bytes())?;
    writer.write_all(value)
}

fn start_envelope(
    writer: &mut impl Write,
    success: bool,
    metadata: &Value,
    file_count: usize,
) -> std::io::Result<()> {
    let json = serde_json::to_vec(&json!({"success": success, "metadata": metadata}))
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let count = u32::try_from(file_count)
        .map_err(|_| std::io::Error::other("streaming file count too large"))?;
    writer.write_all(b"LLP1")?;
    write_field(writer, &json)?;
    writer.write_all(&count.to_be_bytes())
}

fn write_empty_envelope(
    writer: &mut impl Write,
    success: bool,
    metadata: &Value,
) -> std::io::Result<()> {
    start_envelope(writer, success, metadata, 0)?;
    writer.flush()
}

fn write_file_header(
    writer: &mut impl Write,
    mime: &str,
    name: &str,
    resource_id: i64,
    length: u32,
) -> std::io::Result<()> {
    write_field(writer, mime.as_bytes())?;
    write_field(writer, name.as_bytes())?;
    writer.write_all(&resource_id.to_be_bytes())?;
    writer.write_all(&length.to_be_bytes())
}

fn still_length(bytes: &[u8]) -> std::io::Result<u32> {
    u32::try_from(bytes.len()).map_err(|_| std::io::Error::other("streaming still too large"))
}

fn range_length(range: ByteRange) -> std::io::Result<u32> {
    u32::try_from(range.length()).map_err(|_| std::io::Error::other("streaming movie too large"))
}

fn error_metadata(error: &MotionPhotoReadError) -> Value {
    json!({"error": {"code": crate::code(error), "message": error.to_string()}})
}

fn stream_layout(info: &ProbeResult) -> Value {
    let video_at_end = info
        .video_range
        .is_some_and(|range| range.upper_bound == info.file_size);
    json!({
        "streamed": true,
        "videoAtEndOfFile": video_at_end,
        "fileBytes": info.file_size.to_string(),
        "videoStart": info.video_range.map(|range| range.lower_bound.to_string()),
        "videoEnd": info.video_range.map(|range| range.upper_bound.to_string()),
    })
}

enum PlannedFile {
    Bytes {
        mime: String,
        name: String,
        bytes: Vec<u8>,
    },
    Range {
        mime: String,
        name: String,
        range: ByteRange,
    },
}

impl PlannedFile {
    fn header(&self) -> std::io::Result<(&str, &str, u32)> {
        match self {
            Self::Bytes { mime, name, bytes } => {
                Ok((mime.as_str(), name.as_str(), still_length(bytes)?))
            }
            Self::Range { mime, name, range } => {
                Ok((mime.as_str(), name.as_str(), range_length(*range)?))
            }
        }
    }
}

/// Run one streaming action against a Read + Seek source and write the complete
/// LLP1 response envelope. The reader is never asked to load the whole file:
/// the probe reads bounded regions and streaming exports copy the movie in
/// fixed chunks.
pub fn process_streaming_reader<R: Read + Seek, W: Write>(
    request: &str,
    reader: &mut R,
    writer: &mut W,
) -> std::io::Result<()> {
    let value: Value = match serde_json::from_str(request) {
        Ok(value) => value,
        Err(error) => {
            return write_empty_envelope(
                writer,
                false,
                &json!({"error": {"code": "invalidRequest", "message": error.to_string()}}),
            );
        }
    };
    let action = value["action"].as_str().unwrap_or("probe");
    let info = match probe_reader(reader, probe_options(&value)) {
        Ok(info) => info,
        Err(error) => {
            return write_empty_envelope(writer, false, &error_metadata(&error));
        }
    };
    if action == "probe" {
        return write_empty_envelope(
            writer,
            true,
            &json!({"probe": info.json(), "streamed": true}),
        );
    }
    if !info.is_motion_photo {
        return write_empty_envelope(
            writer,
            false,
            &json!({"error": {"code": "invalidInput", "message": "input is not a supported motion asset"}, "probe": info.json()}),
        );
    }
    let mut stream = MotionPhotoStream::new(&mut *reader, info.clone(), StreamingLimits::default());
    match action {
        "parse" | "check" => {
            let summary = stream.embedded_video_summary();
            let metadata = match &summary {
                Ok(summary) => json!({
                    "streamed": true,
                    "probe": info.json(),
                    "videoSummary": summary.json(),
                    "layoutInvariants": stream_layout(&info),
                    "structuralChecks": if action == "check" { json!(["StreamingProbe", "VideoSummary"]) } else { json!(null) },
                    "valid": if action == "check" { json!(true) } else { json!(null) },
                }),
                Err(error) => json!({
                    "streamed": true,
                    "probe": info.json(),
                    "layoutInvariants": stream_layout(&info),
                    "structuralChecks": if action == "check" { json!(["StreamingProbe"]) } else { json!(null) },
                    "valid": false,
                    "error": error_metadata(error),
                }),
            };
            let success = action != "check" || summary.is_ok();
            write_empty_envelope(writer, success, &metadata)
        }
        "strip" => {
            let mut still = Vec::new();
            if let Err(error) = stream.strip_to_still_to(&mut still) {
                return write_empty_envelope(writer, false, &error_metadata(&error));
            }
            let mime = info
                .still_mime
                .clone()
                .unwrap_or_else(|| "application/octet-stream".into());
            let name = format!("still.{}", crate::ext(&mime));
            let length = still_length(&still)?;
            start_envelope(
                writer,
                true,
                &json!({"streamed": true, "probe": info.json(), "stillMime": mime}),
                1,
            )?;
            write_file_header(writer, &mime, &name, -1, length)?;
            writer.write_all(&still)?;
            writer.flush()
        }
        "demux" => {
            let mut still = Vec::new();
            if let Err(error) = stream.strip_to_still_to(&mut still) {
                return write_empty_envelope(writer, false, &error_metadata(&error));
            }
            let still_mime = info
                .still_mime
                .clone()
                .unwrap_or_else(|| "application/octet-stream".into());
            let movie_mime = info
                .movie_mime
                .clone()
                .unwrap_or_else(|| "video/mp4".into());
            let video = info
                .video_range
                .ok_or_else(|| std::io::Error::other("probe result has no movie range"))?;
            let still_len = still_length(&still)?;
            let video_len = range_length(video)?;
            let metadata = json!({
                "streamed": true,
                "probe": info.json(),
                "presentationTime": info.presentation_time.map(|time| json!({
                    "value": time.value.to_string(),
                    "timescale": time.timescale,
                })),
            });
            start_envelope(writer, true, &metadata, 2)?;
            write_file_header(
                writer,
                &still_mime,
                &format!("still.{}", crate::ext(&still_mime)),
                -1,
                still_len,
            )?;
            writer.write_all(&still)?;
            write_file_header(
                writer,
                &movie_mime,
                &format!("video.{}", crate::ext(&movie_mime)),
                -1,
                video_len,
            )?;
            if let Err(error) = stream.extract_video_to(writer) {
                return Err(std::io::Error::other(error.to_string()));
            }
            writer.flush()
        }
        "extract" => {
            if value.get("resourceIds").is_some() || value.get("blockIds").is_some() {
                return write_empty_envelope(
                    writer,
                    false,
                    &json!({"error": {"code": "unsupported", "message": "streaming extract supports still/video/xmp only"}}),
                );
            }
            let still_selected = value["still"].as_bool().unwrap_or(true);
            let video_selected = value["video"].as_bool().unwrap_or(true);
            let xmp_selected = value["xmp"].as_bool().unwrap_or(true);
            let mut planned: Vec<PlannedFile> = Vec::new();
            if still_selected {
                if let Some(range) = info.still_range {
                    let mut bytes = Vec::new();
                    if let Err(error) = stream.extract_range_to(range, &mut bytes) {
                        return write_empty_envelope(writer, false, &error_metadata(&error));
                    }
                    let mime = info
                        .still_mime
                        .clone()
                        .unwrap_or_else(|| "application/octet-stream".into());
                    planned.push(PlannedFile::Bytes {
                        name: format!("resource-0.{}", crate::ext(&mime)),
                        mime,
                        bytes,
                    });
                }
            }
            if video_selected {
                if let (Some(range), Some(mime)) = (info.video_range, info.movie_mime.clone()) {
                    planned.push(PlannedFile::Range {
                        name: format!("resource-1.{}", crate::ext(&mime)),
                        mime,
                        range,
                    });
                }
            }
            if xmp_selected {
                if let Some(xmp) = info.xmp.clone() {
                    planned.push(PlannedFile::Bytes {
                        mime: "application/rdf+xml".into(),
                        name: "resource-2.xmp".into(),
                        bytes: xmp,
                    });
                }
            }
            start_envelope(
                writer,
                true,
                &json!({"streamed": true, "probe": info.json()}),
                planned.len(),
            )?;
            for file in &planned {
                let (mime, name, length) = file.header()?;
                write_file_header(writer, mime, name, -1, length)?;
                match file {
                    PlannedFile::Bytes { bytes, .. } => writer.write_all(bytes)?,
                    PlannedFile::Range { range, .. } => {
                        if let Err(error) = stream.extract_range_to(*range, writer) {
                            return Err(std::io::Error::other(error.to_string()));
                        }
                    }
                }
            }
            writer.flush()
        }
        _ => write_empty_envelope(
            writer,
            false,
            &json!({"error": {"code": "unsupported", "message": "streaming action is not implemented"}}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, SeekFrom};

    #[test]
    fn streaming_probe_writes_a_valid_llp1_envelope() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/web/public/demo/motion-photo.jpg"
        ))
        .unwrap();
        let mut output = Vec::new();
        process_streaming_reader(
            r#"{"action":"probe"}"#,
            &mut Cursor::new(bytes),
            &mut output,
        )
        .unwrap();
        assert!(output.starts_with(b"LLP1"));
        assert!(output.len() > 16);
    }

    #[test]
    fn planned_file_header_rejects_u32_overflow_ranges() {
        let overflow = PlannedFile::Range {
            mime: "video/mp4".into(),
            name: "v.mp4".into(),
            range: ByteRange::new(0, 4_294_967_296).unwrap(),
        };
        assert!(
            overflow.header().is_err(),
            "4 GiB range length must be rejected, not wrapped to zero"
        );

        let exact_max = PlannedFile::Range {
            mime: "video/mp4".into(),
            name: "v.mp4".into(),
            range: ByteRange::new(0, u32::MAX as u64).unwrap(),
        };
        assert_eq!(exact_max.header().unwrap().2, u32::MAX);

        let small = PlannedFile::Bytes {
            mime: "image/jpeg".into(),
            name: "s.jpg".into(),
            bytes: vec![0xab; 37],
        };
        assert_eq!(small.header().unwrap().2, 37);
    }

    struct LogicalSizedReader {
        real: Vec<u8>,
        logical_size: u64,
        pos: u64,
        bytes_read: u64,
    }

    impl Read for LogicalSizedReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos >= self.logical_size || buf.is_empty() {
                return Ok(0);
            }
            let remaining = self.logical_size - self.pos;
            let count = remaining.min(buf.len() as u64).min(64 * 1024) as usize;
            for (index, slot) in buf[..count].iter_mut().enumerate() {
                let absolute = self.pos + index as u64;
                *slot = self
                    .real
                    .get(usize::try_from(absolute).unwrap_or(usize::MAX))
                    .copied()
                    .unwrap_or(0);
            }
            self.pos += count as u64;
            self.bytes_read += count as u64;
            Ok(count)
        }
    }

    impl Seek for LogicalSizedReader {
        fn seek(&mut self, target: SeekFrom) -> std::io::Result<u64> {
            let next = match target {
                SeekFrom::Start(offset) => i128::from(offset),
                SeekFrom::Current(delta) => i128::from(self.pos) + i128::from(delta),
                SeekFrom::End(delta) => i128::from(self.logical_size) + i128::from(delta),
            };
            if next < 0 || next > i128::from(u64::MAX) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "invalid seek",
                ));
            }
            self.pos = next as u64;
            Ok(self.pos)
        }
    }

    fn envelope_header(output: &[u8]) -> Value {
        assert!(output.starts_with(b"LLP1"), "envelope magic missing");
        let json_len = u32::from_be_bytes(output[4..8].try_into().unwrap()) as usize;
        serde_json::from_slice(&output[8..8 + json_len]).unwrap()
    }

    #[test]
    fn streaming_reader_enforces_exact_two_gib_budget_without_reading_whole_file() {
        let demo = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/web/public/demo/motion-photo.jpg"
        ))
        .unwrap();

        let mut over_reader = LogicalSizedReader {
            real: demo.clone(),
            logical_size: MAX_STREAM_INPUT + 1,
            pos: 0,
            bytes_read: 0,
        };
        let mut over_out = Vec::new();
        process_streaming_reader(r#"{"action":"probe"}"#, &mut over_reader, &mut over_out).unwrap();
        let over_header = envelope_header(&over_out);
        assert_eq!(over_header["success"], Value::Bool(false));
        assert_eq!(
            over_header["metadata"]["error"]["code"],
            Value::String("inputLimit".into())
        );
        let over_code = over_header["metadata"]["error"]["code"]
            .as_str()
            .expect("size-limit failure must have a structured error code")
            .to_owned();

        let mut exact_reader = LogicalSizedReader {
            real: demo,
            logical_size: MAX_STREAM_INPUT,
            pos: 0,
            bytes_read: 0,
        };
        let mut exact_out = Vec::new();
        process_streaming_reader(r#"{"action":"probe"}"#, &mut exact_reader, &mut exact_out)
            .unwrap();
        let exact_header = envelope_header(&exact_out);
        let exact_code = exact_header["metadata"]["error"]["code"].as_str();
        assert!(
            exact_header["success"] == Value::Bool(true) || exact_code != Some(over_code.as_str()),
            "exact 2 GiB boundary was rejected by the size budget: {exact_header} vs {over_code}"
        );
        assert!(
            over_reader.bytes_read < 1024 * 1024 && exact_reader.bytes_read < 64 * 1024 * 1024,
            "probe must not stream the whole 2 GiB file: exact_bytes_read={} over_bytes_read={}",
            exact_reader.bytes_read,
            over_reader.bytes_read
        );
    }

    #[test]
    fn streaming_unknown_action_returns_failure_envelope() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/web/public/demo/motion-photo.jpg"
        ))
        .unwrap();
        let mut output = Vec::new();
        process_streaming_reader(
            r#"{"action":"build"}"#,
            &mut Cursor::new(bytes),
            &mut output,
        )
        .unwrap();
        let text = String::from_utf8_lossy(&output);
        assert!(text.contains("unsupported"), "{text}");
    }
}
