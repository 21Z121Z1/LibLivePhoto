mod common;
use liblivephoto::*;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::PathBuf;

struct ShortReader<'a> {
    inner: Cursor<&'a [u8]>,
    max_chunk: usize,
}

impl Read for ShortReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let limit = self.max_chunk.min(buf.len());
        self.inner.read(&mut buf[..limit])
    }
}

impl Seek for ShortReader<'_> {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        self.inner.seek(target)
    }
}

#[test]
fn short_reads_do_not_change_streaming_probe_results() {
    let mut corpus = Vec::new();
    let syntax_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/syntax");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&syntax_dir)
        .expect("tracked syntax fixture directory exists")
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e != "json")
                    .unwrap_or(false)
        })
        .collect();
    paths.sort();
    assert!(
        paths.len() >= 20,
        "expected tracked syntax fixtures, got {}",
        paths.len()
    );
    for path in paths {
        if let Ok(bytes) = std::fs::read(&path) {
            corpus.push((
                path.file_name().unwrap().to_string_lossy().into_owned(),
                bytes,
            ));
        }
    }
    corpus.push(("synthetic-motion".into(), common::input(1_234_567, 2)));
    corpus.push(("synthetic-heif".into(), common::heif(b"heic")));
    corpus.push((
        "synthetic-sef".into(),
        common::sef(&[(1, "MotionPhoto", vec![0x42; 512])]),
    ));

    for mode in [ParseMode::Strict, ParseMode::Compatible] {
        let mut options = ProbeOptions::compatible();
        options.mode = mode;
        for (label, bytes) in &corpus {
            let mut normal = Cursor::new(bytes.as_slice());
            let expected: std::result::Result<ProbeResult, String> =
                probe_reader(&mut normal, options).map_err(|e| format!("{e:?}"));
            for chunk in [1usize, 2, 3, 7, 64] {
                let mut short = ShortReader {
                    inner: Cursor::new(bytes.as_slice()),
                    max_chunk: chunk,
                };
                let actual: std::result::Result<ProbeResult, String> =
                    probe_reader(&mut short, options).map_err(|e| format!("{e:?}"));
                assert_eq!(expected, actual, "{label} mode={mode:?} chunk={chunk}");
            }
        }
    }
}
