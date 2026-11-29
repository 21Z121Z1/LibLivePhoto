mod common;
use liblivephoto::*;
use std::{
    cell::RefCell,
    io::{self, Cursor, Read, Seek, SeekFrom, Write},
    rc::Rc,
};

#[test]
fn indexed_ranges_match_parser_and_streamed_output_matches_buffered() {
    let input = common::input(321_000, 1);
    let p = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::strict()).unwrap();
    let mut reader = RangeReader::new(Cursor::new(&input)).unwrap();
    let index = MotionPhotoIndex::read(&mut reader, IndexOptions::default()).unwrap();
    assert_eq!(index.movie, p.motion_video().extents[0]);
    assert_eq!(index.presentation, p.presentation_time());
    let mut bytes = Vec::new();
    index.extract_movie(&mut reader, &mut bytes).unwrap();
    assert_eq!(bytes, p.motion_video_bytes().unwrap());
    #[derive(Clone)]
    struct Sink(Rc<RefCell<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    for target in [
        TargetProfile::PreserveSource,
        TargetProfile::AndroidJpeg,
        TargetProfile::ApplePair,
    ] {
        let plan = p.plan(
            target,
            WritePolicy {
                unmapped: UnmappedPolicy::PreserveSidecars,
                pairing: PairingPolicy::Set("IO-TEST".into()),
            },
        );
        let expected = plan.execute().unwrap();
        let mut sinks = Vec::new();
        let report = plan
            .execute_to(|info| {
                let sink = Sink(Rc::new(RefCell::new(Vec::new())));
                sinks.push((info.clone(), sink.clone()));
                Ok(sink)
            })
            .unwrap();
        assert_eq!(report, expected.report);
        assert_eq!(sinks.len(), expected.files.len());
        for ((info, sink), file) in sinks.iter().zip(&expected.files) {
            assert_eq!(*sink.0.borrow(), file.bytes);
            assert_eq!(info.length, file.bytes.len() as u64);
        }
    }
    let blocked = p.plan(TargetProfile::ApplePair, WritePolicy::default());
    assert!(blocked
        .execute_to(|_| -> io::Result<io::Sink> { panic!("blocked plan opened a sink") })
        .is_err());
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::WriteZero.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    assert!(p
        .plan(TargetProfile::AndroidJpeg, WritePolicy::default())
        .execute_to(|_| Ok(Broken))
        .is_err());
}

// A virtual 8 GiB file: reading its mdat or allocating its full size would fail.
struct Sparse {
    prefix: Vec<u8>,
    length: u64,
    pos: u64,
    read_bytes: u64,
}
impl Read for Sparse {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = (self.length.saturating_sub(self.pos)).min(b.len() as u64) as usize;
        self.read_bytes += n as u64;
        if self.read_bytes > 256 * 1024 {
            return Err(io::Error::other("index read too much payload"));
        }
        b[..n].fill(0);
        if self.pos < self.prefix.len() as u64 {
            let k = n.min(self.prefix.len() - self.pos as usize);
            b[..k].copy_from_slice(&self.prefix[self.pos as usize..self.pos as usize + k]);
        }
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for Sparse {
    fn seek(&mut self, s: SeekFrom) -> io::Result<u64> {
        self.pos = match s {
            SeekFrom::Start(p) => p,
            SeekFrom::Current(p) => (self.pos as i128 + p as i128).try_into().unwrap(),
            SeekFrom::End(p) => (self.length as i128 + p as i128).try_into().unwrap(),
        };
        Ok(self.pos)
    }
}
#[test]
fn sparse_multi_gigabyte_index_skips_movie_payload_and_enforces_limits() {
    let movie_len = 8u64 * 1024 * 1024 * 1024;
    let jpeg = common::jpeg(&common::xmp(movie_len as usize, -1, ""));
    let mut header = common::boxed(b"ftyp", b"isom\0\0\0\0isom");
    header.extend(common::boxed(b"moov", &[]));
    let mdat_size = movie_len - header.len() as u64;
    header.extend(
        [
            1u32.to_be_bytes().as_slice(),
            b"mdat",
            &mdat_size.to_be_bytes(),
        ]
        .concat(),
    );
    let sparse = Sparse {
        length: jpeg.len() as u64 + movie_len,
        prefix: [jpeg, header].concat(),
        pos: 0,
        read_bytes: 0,
    };
    let mut reader = RangeReader::new(sparse).unwrap();
    let idx = MotionPhotoIndex::read(&mut reader, IndexOptions::default()).unwrap();
    assert_eq!(idx.movie.length(), movie_len);
    assert_eq!(idx.validation_scope, "directory_and_container_headers");
    assert!(reader.read_range(idx.movie, 1024).is_err());
    assert!(MotionPhotoIndex::read(
        &mut reader,
        IndexOptions {
            max_file_bytes: 1024,
            ..Default::default()
        }
    )
    .is_err());
    let read = reader.into_inner().read_bytes;
    assert!(read < 128 * 1024, "index read {read} bytes");
    println!("8 GiB virtual source indexed with {read} bytes read");
}
#[test]
fn range_index_rejects_truncation_bad_directory_and_metadata_budget() {
    let data = common::input(0, 1);
    for end in [0, 1, 2, 12, data.len() - 1] {
        let mut reader = RangeReader::new(Cursor::new(&data[..end])).unwrap();
        assert!(MotionPhotoIndex::read(&mut reader, IndexOptions::default()).is_err());
    }
    let mut reader = RangeReader::new(Cursor::new(&data)).unwrap();
    assert!(MotionPhotoIndex::read(
        &mut reader,
        IndexOptions {
            max_metadata_bytes: 4,
            ..Default::default()
        }
    )
    .is_err());
    let bad = [common::jpeg(&common::xmp(3, 0, "")), common::movie(1000, 1)].concat();
    assert!(MotionPhotoIndex::read(
        &mut RangeReader::new(Cursor::new(bad)).unwrap(),
        IndexOptions::default()
    )
    .is_err());
    assert!(reader
        .copy_range(
            ByteRange {
                lower_bound: 10,
                upper_bound: 9
            },
            io::sink()
        )
        .is_err());
}
