#![no_main]
use liblivephoto::*;
use liblivephoto_interface::process_streaming_reader;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

struct ChunkedReader<'a> {
    inner: Cursor<&'a [u8]>,
    max_chunk: usize,
}

impl Read for ChunkedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let limit = self.max_chunk.min(buf.len());
        self.inner.read(&mut buf[..limit])
    }
}

impl Seek for ChunkedReader<'_> {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        self.inner.seek(target)
    }
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let seed0 = data.first().copied().unwrap_or(0);
    let seed1 = data.get(1).copied().unwrap_or(1);
    let mut options = if seed0 & 1 == 1 { ProbeOptions::strict() } else { ProbeOptions::compatible() };
    options.max_input_bytes = 16 * 1024 * 1024;
    options.max_metadata_bytes = 4 * 1024 * 1024;
    options.max_tail_bytes = 256 * 1024;

    let mut full_reader = Cursor::new(data);
    let full = probe_reader(&mut full_reader, options);
    let full_cmp = full.as_ref().map(|v| v.clone()).map_err(|e| format!("{e:?}"));

    let chunk_size = (usize::from(seed1) % 64) + 1;
    let mut short_reader = ChunkedReader { inner: Cursor::new(data), max_chunk: chunk_size };
    let chunked = probe_reader(&mut short_reader, options);
    let chunked_cmp = chunked.as_ref().map(|v| v.clone()).map_err(|e| format!("{e:?}"));
    assert_eq!(full_cmp, chunked_cmp, "short reads ({chunk_size} byte chunks) changed probe outcome");

    let prefix = (usize::from(seed0) % (data.len() + 1)).min(data.len());
    let mut prefix_reader = Cursor::new(&data[..prefix]);
    let _ = probe_reader(&mut prefix_reader, options);

    if let Ok(info) = full {
        let limits = StreamingLimits {
            max_file_bytes: 16 * 1024 * 1024,
            max_still_bytes: 16 * 1024 * 1024,
            chunk_bytes: (usize::from(seed1) % 8192) + 1,
        };

        // Compare extract / strip / demux on fresh instances between contiguous and chunked readers:
        // identical semantic outcome and identical output bytes on Ok are the only valid invariants.
        let contiguous_extract = (|| {
            let mut s = MotionPhotoStream::new(Cursor::new(data), info.clone(), limits);
            let mut v = Vec::new();
            s.extract_video_to(&mut v).ok().map(|_| v)
        })();
        let chunked_extract = (|| {
            let r = ChunkedReader { inner: Cursor::new(data), max_chunk: chunk_size };
            let mut s = MotionPhotoStream::new(r, info.clone(), limits);
            let mut v = Vec::new();
            s.extract_video_to(&mut v).ok().map(|_| v)
        })();
        assert_eq!(contiguous_extract, chunked_extract, "short reads changed extract result");
        if let Some(ref v) = contiguous_extract {
            assert!(v.len() as u64 <= info.file_size);
        }

        let contiguous_strip = (|| {
            let mut s = MotionPhotoStream::new(Cursor::new(data), info.clone(), limits);
            let mut st = Vec::new();
            s.strip_to_still_to(&mut st).ok().map(|_| st)
        })();
        let chunked_strip = (|| {
            let r = ChunkedReader { inner: Cursor::new(data), max_chunk: chunk_size };
            let mut s = MotionPhotoStream::new(r, info.clone(), limits);
            let mut st = Vec::new();
            s.strip_to_still_to(&mut st).ok().map(|_| st)
        })();
        assert_eq!(contiguous_strip, chunked_strip, "short reads changed strip result");

        let demux_pair = |chunked: bool| -> Option<(Vec<u8>, Vec<u8>)> {
            if chunked {
                let r = ChunkedReader { inner: Cursor::new(data), max_chunk: chunk_size };
                let mut s = MotionPhotoStream::new(r, info.clone(), limits);
                let mut st = Vec::new();
                let mut vid = Vec::new();
                let report = s.demux_to(&mut st, &mut vid).ok()?;
                assert_eq!(st.len() as u64, report.still_bytes);
                assert_eq!(vid.len() as u64, report.video_bytes);
                Some((st, vid))
            } else {
                let mut s = MotionPhotoStream::new(Cursor::new(data), info.clone(), limits);
                let mut st = Vec::new();
                let mut vid = Vec::new();
                let report = s.demux_to(&mut st, &mut vid).ok()?;
                assert_eq!(st.len() as u64, report.still_bytes);
                assert_eq!(vid.len() as u64, report.video_bytes);
                Some((st, vid))
            }
        };
        assert_eq!(demux_pair(false), demux_pair(true), "short reads changed demux result");
    }

    // Exercise liblivephoto-interface's public streaming budget / dedup envelope path:
    // contiguous vs short-chunked readers must produce byte-identical LLP1 envelopes.
    let actions = ["probe", "parse", "check", "strip", "demux"];
    let action = actions[usize::from(seed0) % actions.len()];
    let strict = if seed0 & 0x80 != 0 { "true" } else { "false" };
    let request = format!("{{\"action\":\"{action}\",\"strict\":{strict}}}");

    let mut contiguous_reader = Cursor::new(data);
    let mut out_a = Vec::new();
    let res_a = process_streaming_reader(&request, &mut contiguous_reader, &mut out_a);

    let mut short_stream = ChunkedReader {
        inner: Cursor::new(data),
        max_chunk: (usize::from(seed1) % 4096) + 1,
    };
    let mut out_b = Vec::new();
    let res_b = process_streaming_reader(&request, &mut short_stream, &mut out_b);

    assert_eq!(res_a.is_ok(), res_b.is_ok(), "process_streaming_reader short-read status mismatch for {action}");
    assert_eq!(out_a, out_b, "process_streaming_reader short-read LLP1 envelope mismatch for {action}");
    if res_a.is_ok() {
        assert!(out_a.starts_with(b"LLP1"), "missing LLP1 magic in streaming envelope");
    }
});
