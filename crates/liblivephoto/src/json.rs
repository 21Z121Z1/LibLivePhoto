//! Versioned JSON contracts. Large time/range integers are decimal strings.
use crate::{MotionPhoto, MotionPhotoReadError};
use serde_json::{json, Value};

pub const REPORT_SCHEMA_VERSION: u32 = 1;

macro_rules! decimal {
    ($name:ident, $ty:ty) => {
        pub(crate) mod $name {
            use serde::{Deserialize, Deserializer, Serializer};
            pub fn serialize<S: Serializer>(value: &$ty, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&value.to_string())
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<$ty, D::Error> {
                String::deserialize(d)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }
    };
}
decimal!(decimal_i64, i64);
decimal!(decimal_u64, u64);
decimal!(decimal_i128, i128);

impl MotionPhoto<'_> {
    /// Structural inspection only; this never certifies a target application.
    pub fn inspect_json(&self) -> Value {
        json!({
            "schema_version": REPORT_SCHEMA_VERSION,
            "library_version": env!("CARGO_PKG_VERSION"),
            "asset": self.asset(), "diagnostics": self.diagnostics(),
            "android_media": self.android_capabilities(),
            "target_consumer": "unverified"
        })
    }
}

impl MotionPhotoReadError {
    /// Stable machine-readable category. Human messages are not API identifiers.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Parse(_) => "parse_error",
            Self::Movie(_) => "invalid_movie",
            Self::Still(_) | Self::InvalidStill => "invalid_still",
            Self::Io(_) => "io_error",
            Self::Unrecognized => "unrecognized",
            Self::InputLimit => "input_limit",
            Self::ScanLimit => "scan_limit",
            Self::AmbiguousRecovery => "ambiguous_recovery",
            Self::InvalidResource => "invalid_resource",
            Self::InvalidPresentation => "invalid_time",
            Self::IdentifierMismatch => "identifier_mismatch",
            Self::MissingPairMetadata => "missing_pair_metadata",
            Self::StrictViolation => "strict_violation",
            Self::ConversionBlocked(_) => "conversion_blocked",
            Self::InvalidContract(_) => "invalid_contract",
        }
    }
    pub fn to_json(&self) -> Value {
        json!({"schema_version": REPORT_SCHEMA_VERSION, "error": {"code": self.code(), "message": self.to_string()}})
    }
}
