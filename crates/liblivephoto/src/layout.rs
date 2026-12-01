//! Single-file layout invariants for Motion Photo hosts.
//!
//! Host apps that read an embedded movie with an EOF-relative offset
//! (`fileSize - Item:Length`) depend on the movie ending at end of file. This
//! module reports the facts; it does not reject vendor files that declare
//! auxiliary resources after the movie. Validation only adds the
//! `LayoutInvariants` evidence check when the strict output layout holds.
use crate::{MotionPhoto, MotionPhotoReadError, ResourceRole, XmpDocument};

/// Observed single-file layout facts. Fields describe bytes, not acceptance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutInvariantReport {
    /// True when the still and the movie share one source byte sequence.
    pub single_file: bool,
    /// Length of the still's source byte sequence.
    pub file_bytes: u64,
    /// First byte of the primary motion video.
    pub video_start: u64,
    /// One past the last byte of the primary motion video.
    pub video_end: u64,
    /// `video_end == file_bytes` for a single-file package.
    pub video_at_end_of_file: bool,
    /// Bytes after the highest declared resource extent in the still source.
    pub trailing_undeclared_bytes: u64,
    /// All auxiliary images end before the video starts.
    pub auxiliary_before_video: bool,
    /// The JPEG MPF segment ends before the video starts.
    pub mpf_before_video: bool,
    /// The XMP declares `MotionPhoto` with a numeric value.
    pub motion_photo_fields: bool,
    /// The XMP declares any legacy `MicroVideo` field.
    pub legacy_micro_video_fields: bool,
    /// Both Motion Photo 1.0 and legacy MicroVideo fields are declared.
    pub mixed_motion_generations: bool,
    /// A declared directory `MotionPhoto` item length equals the movie length.
    /// `None` when the XMP has no directory MotionPhoto item.
    pub motion_item_length_matches: Option<bool>,
}

impl LayoutInvariantReport {
    /// JSON projection for operation reports and the CLI.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "singleFile": self.single_file,
            "fileBytes": self.file_bytes.to_string(),
            "videoStart": self.video_start.to_string(),
            "videoEnd": self.video_end.to_string(),
            "videoAtEndOfFile": self.video_at_end_of_file,
            "trailingUndeclaredBytes": self.trailing_undeclared_bytes.to_string(),
            "auxiliaryBeforeVideo": self.auxiliary_before_video,
            "mpfBeforeVideo": self.mpf_before_video,
            "motionPhotoFields": self.motion_photo_fields,
            "legacyMicroVideoFields": self.legacy_micro_video_fields,
            "mixedMotionGenerations": self.mixed_motion_generations,
            "motionItemLengthMatches": self.motion_item_length_matches,
            "canonicalSingleFile": self.is_canonical_single_file(),
        })
    }

    /// Strict output layout used by the `llp check` LayoutInvariants evidence.
    pub fn is_canonical_single_file(&self) -> bool {
        self.single_file
            && self.video_at_end_of_file
            && self.trailing_undeclared_bytes == 0
            && self.auxiliary_before_video
            && self.mpf_before_video
            && !self.mixed_motion_generations
            && self.motion_item_length_matches == Some(true)
    }
}

impl MotionPhoto<'_> {
    /// Report the single-file layout facts without changing any byte.
    ///
    /// A missing or malformed XMP is reported as absent fields rather than an
    /// error because the layout question concerns resource extents. A failed
    /// source read is an error.
    pub fn layout_invariants(&self) -> Result<LayoutInvariantReport, MotionPhotoReadError> {
        let still = self.still();
        let video = self.motion_video();
        let single_file = still.source_index == video.source_index;
        let file_bytes = self
            .source_bytes(still.source_index)
            .map(|bytes| bytes.len() as u64)
            .ok_or(MotionPhotoReadError::InvalidResource)?;
        let video_start = video
            .extents
            .iter()
            .map(|extent| extent.lower_bound)
            .min()
            .ok_or(MotionPhotoReadError::InvalidResource)?;
        let video_end = video
            .extents
            .iter()
            .map(|extent| extent.upper_bound)
            .max()
            .ok_or(MotionPhotoReadError::InvalidResource)?;
        let video_length = video_end.saturating_sub(video_start);

        let mut declared_end = 0u64;
        let mut auxiliary_before_video = true;
        let mut mpf_before_video = true;
        for resource in self.resources() {
            if resource.source_index != still.source_index {
                continue;
            }
            for extent in &resource.extents {
                declared_end = declared_end.max(extent.upper_bound);
            }
            if resource.source_index == video.source_index {
                let ends_after_video = resource
                    .extents
                    .iter()
                    .any(|extent| extent.upper_bound > video_start);
                match (resource.role, resource.vendor_role.as_deref()) {
                    (ResourceRole::AuxiliaryImage, _) if ends_after_video => {
                        auxiliary_before_video = false;
                    }
                    (ResourceRole::ContainerMetadata, Some("JPEG MPF")) if ends_after_video => {
                        mpf_before_video = false;
                    }
                    _ => {}
                }
            }
        }
        let trailing_undeclared_bytes = file_bytes.saturating_sub(declared_end);
        let video_at_end_of_file = single_file && video_end == file_bytes;

        let (motion_photo_fields, legacy_micro_video_fields, directory_motion_length) =
            match self.xmp_bytes() {
                Ok(Some(packet)) => match XmpDocument::parse(packet.as_ref()) {
                    Ok(document) => {
                        let fields = document.fields();
                        let motion = fields.camera_values.contains_key("MotionPhoto");
                        let legacy = fields.camera_values.keys().any(|key| {
                            key == "MicroVideo"
                                || key == "MicroVideoVersion"
                                || key == "MicroVideoOffset"
                                || key == "MicroVideoPresentationTimestampUs"
                        });
                        let directory_length = fields
                            .directory
                            .iter()
                            .find(|item| item.semantic.eq_ignore_ascii_case("MotionPhoto"))
                            .map(|item| item.length);
                        (motion, legacy, directory_length)
                    }
                    Err(_) => (false, false, None),
                },
                _ => (false, false, None),
            };
        let motion_item_length_matches =
            directory_motion_length.map(|length| length == video_length);

        Ok(LayoutInvariantReport {
            single_file,
            file_bytes,
            video_start,
            video_end,
            video_at_end_of_file,
            trailing_undeclared_bytes,
            auxiliary_before_video,
            mpf_before_video,
            motion_photo_fields,
            legacy_micro_video_fields,
            mixed_motion_generations: motion_photo_fields && legacy_micro_video_fields,
            motion_item_length_matches,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, ParseOptions};

    #[test]
    fn demo_motion_photo_is_canonical_single_file() {
        let bytes = include_bytes!("../tests/data/web/public/demo/motion-photo.jpg");
        let photo =
            MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::compatible()).unwrap();
        let report = photo.layout_invariants().unwrap();
        assert!(report.single_file);
        assert_eq!(report.video_end, bytes.len() as u64);
        assert!(report.video_at_end_of_file);
        assert_eq!(report.trailing_undeclared_bytes, 0);
        assert!(report.auxiliary_before_video);
        assert!(report.mpf_before_video);
        assert!(!report.mixed_motion_generations);
        assert!(report.is_canonical_single_file(), "{report:?}");
        assert_eq!(report.motion_item_length_matches, Some(true));
    }

    #[test]
    fn apple_pair_is_not_single_file_layout() {
        let still = include_bytes!("../tests/data/web/public/demo/apple-still.jpg");
        let movie = include_bytes!("../tests/data/web/public/demo/apple-paired.mov");
        let photo =
            MotionPhoto::parse(Input::ApplePair { still, movie }, ParseOptions::strict()).unwrap();
        let report = photo.layout_invariants().unwrap();
        assert!(!report.single_file);
        assert!(!report.video_at_end_of_file);
        assert!(!report.is_canonical_single_file());
    }
}
