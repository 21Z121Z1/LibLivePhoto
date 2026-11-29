//! Explicit, bounded time quantization. The default remains exact.
use crate::{MediaTime, MotionPhotoReadError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TimePolicy {
    #[default]
    Exact,
    /// Nearest integer microsecond, ties away from zero. The error bound is mandatory.
    NearestMicrosecond { max_error_nanoseconds: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeAdjustment {
    pub original: MediaTime,
    pub written: MediaTime,
    /// Signed error in nanoseconds: numerator / denominator. No float rounding.
    #[serde(with = "crate::json::decimal_i128")]
    pub error_nanoseconds_numerator: i128,
    pub error_nanoseconds_denominator: u64,
}

impl TimePolicy {
    pub fn apply(self, source: MediaTime) -> Result<TimeAdjustment, MotionPhotoReadError> {
        if source.timescale == 0 || source.value < 0 {
            return Err(MotionPhotoReadError::InvalidPresentation);
        }
        let written = if let Some(exact) = source.rescale_exact(1_000_000) {
            exact
        } else {
            let Self::NearestMicrosecond {
                max_error_nanoseconds,
            } = self
            else {
                return Err(MotionPhotoReadError::InvalidPresentation);
            };
            let denominator = i128::from(source.timescale);
            let scaled = i128::from(source.value) * 1_000_000;
            let rounded = (scaled + denominator / 2) / denominator;
            let error = (rounded * denominator - scaled) * 1_000;
            if error.abs() > i128::from(max_error_nanoseconds) * denominator {
                return Err(MotionPhotoReadError::InvalidPresentation);
            }
            MediaTime::new(
                i64::try_from(rounded).map_err(|_| MotionPhotoReadError::InvalidPresentation)?,
                1_000_000,
            )
            .ok_or(MotionPhotoReadError::InvalidPresentation)?
        };
        Ok(TimeAdjustment {
            original: source,
            written,
            error_nanoseconds_numerator: (i128::from(written.value) * i128::from(source.timescale)
                - i128::from(source.value) * 1_000_000)
                * 1_000,
            error_nanoseconds_denominator: u64::from(source.timescale),
        })
    }
}
