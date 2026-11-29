#![no_main]
use liblivephoto::*;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let mut reader = RangeReader::new(std::io::Cursor::new(data)).unwrap();
    if let Ok(index) = MotionPhotoIndex::read(
        &mut reader,
        IndexOptions {
            max_file_bytes: 1_048_576,
            max_metadata_bytes: 262_144,
            max_boxes: 4096,
        },
    ) {
        assert!(index.movie.upper_bound <= data.len() as u64);
        assert!(index.extract_movie(&mut reader, std::io::sink()).is_ok());
    }
    let _ = ResourceBundle::load(
        data,
        BundleLimits {
            max_manifest_bytes: 262_144,
            max_total_bytes: 1_048_576,
            max_files: 16,
        },
        |_, limit| {
            if data.len() as u64 > limit {
                return Err(MotionPhotoReadError::InputLimit);
            }
            Ok(data.to_vec())
        },
    );
    if let Ok(case) = serde_json::from_slice::<ConsumerCase>(data) {
        let _ = case.review();
    }
    let _ = experimental_vivo::VivoFooter::parse(data);
    if data.len() >= 12 {
        let value = i64::from_le_bytes(data[..8].try_into().unwrap());
        let scale = u32::from_le_bytes(data[8..12].try_into().unwrap());
        if let Some(time) = MediaTime::new(value, scale) {
            for policy in [
                TimePolicy::Exact,
                TimePolicy::NearestMicrosecond {
                    max_error_nanoseconds: 500,
                },
            ] {
                if let Ok(adjustment) = policy.apply(time) {
                    assert!(adjustment.written.value >= 0);
                    assert!(
                        adjustment.error_nanoseconds_numerator.abs()
                            <= 500 * i128::from(adjustment.error_nanoseconds_denominator)
                    );
                }
            }
        }
    }
});
