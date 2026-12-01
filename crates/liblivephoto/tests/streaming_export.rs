//! Streaming export contracts.
//!
//! Every streaming export is compared byte-for-byte with the in-memory API, a
//! synthetic large file proves the reader stays bounded, and malformed probe
//! results return deterministic errors instead of panicking.
mod common;

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use liblivephoto::*;

const ADOBE: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const GAINMAP: &[u8] = b"\xff\xd8\xff\xfe\x00\x0aGAINMAP!\xff\xd9";
const LARGE_MDAT_BYTES: usize = 40 * 1024 * 1024;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A uniquely named temporary file removed when the test ends.
struct TempPath(PathBuf);

impl TempPath {
    fn new(bytes: &[u8]) -> Self {
        let mut path = std::env::temp_dir();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        path.push(format!(
            "liblivephoto-stream-{}-{}-{nanos}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, bytes).expect("temporary file is writable");
        Self(path)
    }

    fn open(&self) -> File {
        File::open(&self.0).expect("temporary file opens")
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Build the shared probe result from a parsed single-file asset. The
/// streaming module never parses the file itself, so tests supply the same
/// recognized ranges and metadata a real probe reports.
fn probe_from_single_file(photo: &MotionPhoto<'_>) -> ProbeResult {
    let asset = photo.asset();
    assert_eq!(
        asset.still.source_index, asset.motion.source_index,
        "streaming export expects one shared source"
    );
    let source = photo
        .source_bytes(asset.still.source_index)
        .expect("the parsed photo owns its source");
    ProbeResult {
        is_motion_photo: true,
        format: Some(asset.format),
        dialect: Some(asset.dialect),
        layout: Some(asset.layout),
        still_mime: Some(asset.still.mime.clone()),
        movie_mime: Some(asset.motion.mime.clone()),
        still_range: asset.still.extents.first().copied(),
        video_range: asset.motion.extents.first().copied(),
        presentation_time: photo.presentation_time(),
        xmp: photo
            .xmp_bytes()
            .expect("XMP read")
            .map(|packet| packet.into_owned()),
        hdr_summary: photo.hdr_summary().ok(),
        file_size: source.len() as u64,
        bytes_read: 0,
    }
}

struct StreamedBytes {
    still: Vec<u8>,
    video: Vec<u8>,
}

/// Exercise every export on one file and compare it with the in-memory API.
fn compare_stream_exports(bytes: &[u8], photo: &MotionPhoto<'_>) -> StreamedBytes {
    let expected_video = photo.motion_video_bytes().unwrap().to_vec();
    let expected_still = photo.strip_to_still().unwrap();
    let probe = probe_from_single_file(photo);
    let temp = TempPath::new(bytes);
    let mut stream = MotionPhotoStream::new(temp.open(), probe, StreamingLimits::default());

    let mut video = Vec::new();
    let copied = stream.extract_video_to(&mut video).unwrap();
    assert_eq!(copied, video.len() as u64);
    assert_eq!(video, expected_video);

    let mut still = Vec::new();
    let copied = stream.strip_to_still_to(&mut still).unwrap();
    assert_eq!(copied, still.len() as u64);
    assert_eq!(still, expected_still);

    let mut demuxed_still = Vec::new();
    let mut demuxed_video = Vec::new();
    let report = stream
        .demux_to(&mut demuxed_still, &mut demuxed_video)
        .unwrap();
    assert_eq!(demuxed_still, expected_still);
    assert_eq!(demuxed_video, expected_video);
    assert_eq!(report.still_bytes, expected_still.len() as u64);
    assert_eq!(report.video_bytes, expected_video.len() as u64);
    assert_eq!(report.still_mime, photo.still().mime);
    assert_eq!(report.video_mime, photo.motion_video().mime);
    assert_eq!(report.presentation_time, photo.presentation_time());

    let video_range = photo.motion_video().extents[0];
    let mut ranged = Vec::new();
    assert_eq!(
        stream.extract_range_to(video_range, &mut ranged).unwrap(),
        expected_video.len() as u64
    );
    assert_eq!(ranged, expected_video);

    // The in-memory and streaming summaries must report the same declared facts.
    let streamed_summary = stream.embedded_video_summary().unwrap();
    let in_memory_summary = photo.embedded_video_summary().unwrap();
    assert_eq!(streamed_summary, in_memory_summary);

    StreamedBytes { still, video }
}

#[test]
fn demo_jpeg_exports_match_the_in_memory_api() {
    let bytes: &[u8] = include_bytes!("data/web/public/demo/motion-photo.jpg");
    let photo = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::compatible()).unwrap();
    let compared = compare_stream_exports(bytes, &photo);
    assert!(!compared.still.is_empty());
    // The demo fixture embeds the same movie as the standalone demo asset.
    assert_eq!(
        compared.video,
        include_bytes!("data/web/public/demo/motion.mp4")
    );
}

#[test]
fn heif_and_avif_single_file_exports_match_the_in_memory_api() {
    let movie = common::movie(1000, 1);
    for (brand, target) in [
        (*b"heic", TargetProfile::AndroidHeif),
        (*b"avif", TargetProfile::AndroidAvif),
    ] {
        let still = common::heif(&brand);
        let composed = MotionPhoto::parse(
            Input::Parts {
                still: &still,
                movie: &movie,
                presentation: MediaTime::new(812_500, 1_000_000),
            },
            ParseOptions::strict(),
        )
        .unwrap();
        let bytes = composed
            .plan(target, WritePolicy::default())
            .execute()
            .unwrap()
            .files[0]
            .bytes
            .clone();
        let photo =
            MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::compatible()).unwrap();
        assert!(matches!(
            photo.asset().layout,
            PhysicalLayout::AppendedResources | PhysicalLayout::BmffVideoBox
        ));
        let compared = compare_stream_exports(&bytes, &photo);
        assert_eq!(compared.video, movie);
    }
}

fn app(marker: u8, payload: &[u8]) -> Vec<u8> {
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

/// Android Ultra HDR still with an appended gain map, an MPF directory that
/// references it, and a trailing Motion Photo movie.
fn synthetic_ultrahdr_android_jpeg(movie: &[u8], time_us: i64) -> Vec<u8> {
    let gainmap_item = format!(
        r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="GainMap" Item:Length="{}" Item:Padding="0"/></rdf:li>"#,
        GAINMAP.len()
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
        // Entry 0: primary image; offset zero, size is the absolute end.
        tiff.extend_from_slice(&0x0003_0000_u32.to_be_bytes());
        tiff.extend_from_slice(&primary_len.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        // Entry 1: gain map.
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        tiff.extend_from_slice(&(GAINMAP.len() as u32).to_be_bytes());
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
        GAINMAP,
    ]
    .concat();
    [still.as_slice(), movie].concat()
}

#[test]
fn gain_map_jpeg_exports_match_the_in_memory_strip() {
    let movie = common::movie(1000, 1);
    let bytes = synthetic_ultrahdr_android_jpeg(&movie, 500_000);
    let photo = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::compatible()).unwrap();
    assert_eq!(photo.motion_video_bytes().unwrap(), movie.as_slice());
    let compared = compare_stream_exports(&bytes, &photo);
    // The gain map survives immediately after the still EOI; the movie does not.
    let eoi = liblivephoto_format::jpeg_image_end(&compared.still, 0).unwrap();
    assert_eq!(&compared.still[eoi..], GAINMAP);
}

#[derive(Debug, Clone, Default)]
struct ReadStats {
    calls: u64,
    bytes: u64,
    max_single: usize,
}

struct CountingReader {
    file: File,
    stats: Rc<RefCell<ReadStats>>,
}

impl CountingReader {
    fn open(temp: &TempPath) -> (Self, Rc<RefCell<ReadStats>>) {
        let stats = Rc::new(RefCell::new(ReadStats::default()));
        (
            Self {
                file: temp.open(),
                stats: Rc::clone(&stats),
            },
            stats,
        )
    }
}

impl Read for CountingReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read(buffer)?;
        let mut stats = self.stats.borrow_mut();
        stats.calls += 1;
        stats.bytes += read as u64;
        stats.max_single = stats.max_single.max(read);
        Ok(read)
    }
}

impl Seek for CountingReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

fn reset_stats(stats: &Rc<RefCell<ReadStats>>) {
    *stats.borrow_mut() = ReadStats::default();
}

fn snapshot(stats: &Rc<RefCell<ReadStats>>) -> ReadStats {
    stats.borrow().clone()
}

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

struct HashingWriter {
    hash: u64,
    bytes: u64,
}

impl HashingWriter {
    fn new() -> Self {
        Self {
            hash: FNV_OFFSET_BASIS,
            bytes: 0,
        }
    }
}

impl Write for HashingWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        for byte in buffer {
            self.hash ^= u64::from(*byte);
            self.hash = self.hash.wrapping_mul(FNV_PRIME);
        }
        self.bytes += buffer.len() as u64;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn large_movie_is_streamed_in_bounded_reads() {
    // A valid small movie header plus a 40 MiB mdat payload.
    let mut movie = common::movie(1000, 1);
    movie.extend(common::boxed(b"mdat", &vec![0x5a; LARGE_MDAT_BYTES]));
    let xmp = common::xmp(movie.len(), 812_500, "");
    let still = common::jpeg(&xmp);
    let mut bytes = Vec::with_capacity(still.len() + movie.len());
    bytes.extend_from_slice(&still);
    bytes.extend_from_slice(&movie);
    assert!(bytes.len() > LARGE_MDAT_BYTES);

    let photo = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::compatible()).unwrap();
    let expected_still = photo.strip_to_still().unwrap();
    let movie_bytes = photo.motion_video_bytes().unwrap();
    let video_len = movie_bytes.len() as u64;
    let expected_info = liblivephoto_format::isobmff::parse_movie_info(movie_bytes).unwrap();
    let probe = probe_from_single_file(&photo);

    let temp = TempPath::new(&bytes);
    let (reader, stats) = CountingReader::open(&temp);
    let limits = StreamingLimits::default();
    let mut stream = MotionPhotoStream::new(reader, probe, limits);

    // The still export only touches the still range.
    reset_stats(&stats);
    let mut stripped = Vec::new();
    stream.strip_to_still_to(&mut stripped).unwrap();
    let still_stats = snapshot(&stats);
    assert_eq!(stripped, expected_still);
    assert!(stripped.len() < still.len() + 4096);
    assert!(
        still_stats.bytes <= still.len() as u64 + 1024 * 1024,
        "still export read {} bytes of a {}-byte file",
        still_stats.bytes,
        bytes.len()
    );

    // The video export copies chunk-sized blocks and never the whole movie.
    reset_stats(&stats);
    let mut hashing = HashingWriter::new();
    let copied = stream.extract_video_to(&mut hashing).unwrap();
    let video_stats = snapshot(&stats);
    let chunk = limits.chunk_bytes;
    assert_eq!(copied, video_len);
    assert_eq!(hashing.bytes, video_len);
    assert_eq!(hashing.hash, fnv1a(&movie));
    assert_eq!(video_stats.bytes, video_len);
    assert!(
        video_stats.max_single <= chunk,
        "single read of {} bytes exceeds chunk {chunk}",
        video_stats.max_single
    );
    let chunk_reads = video_len.div_ceil(chunk as u64);
    assert!(
        video_stats.calls >= chunk_reads && video_stats.calls <= chunk_reads + 8,
        "{} reads for {video_len} bytes in {chunk}-byte chunks",
        video_stats.calls
    );

    // Metadata parsing reads only ftyp and moov, not the mdat payload.
    reset_stats(&stats);
    let info = stream.parse_movie_info().unwrap();
    let metadata_stats = snapshot(&stats);
    assert_eq!(info, expected_info);
    assert!(info.moov_before_mdat);
    assert!(
        metadata_stats.bytes < 1024 * 1024,
        "metadata parse read {} bytes",
        metadata_stats.bytes
    );
}

#[test]
fn malformed_probe_results_fail_deterministically() {
    let movie = common::movie(1000, 1);
    let bytes = [
        common::jpeg(&common::xmp(movie.len(), 0, "")),
        movie.clone(),
    ]
    .concat();
    let photo = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::compatible()).unwrap();
    let probe = probe_from_single_file(&photo);
    let temp = TempPath::new(&bytes);
    let limits = StreamingLimits::default();

    // A video range beyond the declared file size is rejected before any copy.
    let mut bad_video = probe.clone();
    bad_video.video_range = Some(ByteRange::new(0, bytes.len() as u64 + 16).unwrap());
    let mut stream = MotionPhotoStream::new(temp.open(), bad_video, limits);
    assert!(matches!(
        stream.extract_video_to(&mut Vec::new()),
        Err(MotionPhotoReadError::InvalidInputRange)
    ));

    // A still range above the still budget refuses to materialize the still.
    let mut limited = limits;
    limited.max_still_bytes = 8;
    let mut stream = MotionPhotoStream::new(temp.open(), probe.clone(), limited);
    assert!(matches!(
        stream.strip_to_still_to(&mut Vec::new()),
        Err(MotionPhotoReadError::InputLimit)
    ));

    // A declared file above the whole-file budget is rejected everywhere.
    let mut budget = limits;
    budget.max_file_bytes = 16;
    let mut stream = MotionPhotoStream::new(temp.open(), probe.clone(), budget);
    assert!(matches!(
        stream.demux_to(&mut Vec::new(), &mut Vec::new()),
        Err(MotionPhotoReadError::InputLimit)
    ));

    // A zero chunk size cannot silently copy without a buffer.
    let mut no_chunk = limits;
    no_chunk.chunk_bytes = 0;
    let mut stream = MotionPhotoStream::new(temp.open(), probe.clone(), no_chunk);
    assert!(matches!(
        stream.extract_video_to(&mut Vec::new()),
        Err(MotionPhotoReadError::InputLimit)
    ));

    // A file shorter than the declared size is a truncated input and is
    // rejected before any export starts.
    let truncated = TempPath::new(&bytes[..bytes.len() - 4]);
    let mut stream = MotionPhotoStream::new(truncated.open(), probe.clone(), limits);
    assert!(matches!(
        stream.extract_video_to(&mut Vec::new()),
        Err(MotionPhotoReadError::InvalidResource)
    ));
    assert!(matches!(
        stream.parse_movie_info(),
        Err(MotionPhotoReadError::InvalidResource)
    ));

    // The same check covers a file truncated inside the still range.
    let truncated_still = TempPath::new(&bytes[..64]);
    let mut stream = MotionPhotoStream::new(truncated_still.open(), probe, limits);
    assert!(matches!(
        stream.strip_to_still_to(&mut Vec::new()),
        Err(MotionPhotoReadError::InvalidResource)
    ));
}
