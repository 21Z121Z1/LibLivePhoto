use crate::conversion::{OutputFile, UnmappedPolicy};
use crate::{MediaTime, MotionPhoto, MotionPhotoReadError, PhysicalLayout, ResourceRole};
use serde_json::{json, Value};

/// Check the ColorOS 17024084 JPEG reader's XMP admission rule.
/// Other reader and device checks apply after this predicate.
pub fn oplus_gallery_jpeg_probe(data: &[u8]) -> Result<bool, MotionPhotoReadError> {
    use crate::android::parse_xmp;
    if !data.starts_with(b"\xff\xd8") {
        return Ok(false);
    }
    let Some(packet) = crate::jpeg_write::first_xmp(data)? else {
        return Ok(false);
    };
    let parsed = parse_xmp(packet)?;
    Ok(parsed.camera_values.get("Camera:MotionPhoto") == Some(&1)
        && !parsed
            .camera_values
            .contains_key("Camera:MicroVideoVersion"))
}

/// Check the Google-style XMP admitted by Xiaomi Gallery 4.3.1.15-global.
/// Its cover time is a nonnegative signed 32-bit integer in microseconds.
pub fn xiaomi_legacy_gallery_jpeg_probe(data: &[u8]) -> Result<bool, MotionPhotoReadError> {
    if !data.starts_with(b"\xff\xd8") {
        return Ok(false);
    }
    let Some(packet) = crate::jpeg_write::first_xmp(data)? else {
        return Ok(false);
    };
    let parsed = crate::android::parse_xmp(packet)?;
    let value = |name| parsed.camera_values.get(name).copied();
    Ok(value("Camera:MotionPhoto").is_some_and(|v| v > 0)
        && value("Camera:MotionPhotoVersion").is_some_and(|v| v > 0)
        && value("Camera:MotionPhotoPresentationTimestampUs")
            .is_some_and(|v| (0..=i64::from(i32::MAX)).contains(&v)))
}

/// Xiaomi Gallery 1.0 JPEG output plus a machine-readable report.
#[derive(Debug)]
pub(crate) struct ExperimentalXiaomiJpeg {
    pub files: Vec<OutputFile>,
    pub report: Value,
}

/// Resolve the Xiaomi timestamp policy.
///
/// A known time must rescale exactly to microseconds and land in
/// 0..=i32::MAX. Unknown time becomes a synthesized zero (never -1), and
/// negative or overflowing known times are rejected explicitly.
fn xiaomi_timestamp(
    time: Option<MediaTime>,
) -> std::result::Result<(MediaTime, bool), MotionPhotoReadError> {
    match time {
        Some(time) => {
            let scaled = i128::from(time.value)
                .checked_mul(1_000_000)
                .ok_or(MotionPhotoReadError::InvalidPresentation)?;
            if scaled % i128::from(time.timescale) != 0 {
                return Err(MotionPhotoReadError::InvalidPresentation);
            }
            let us = scaled / i128::from(time.timescale);
            if !(0..=i128::from(i32::MAX)).contains(&us) {
                return Err(MotionPhotoReadError::ConversionBlocked(vec![
                    "Xiaomi JPEG target requires a nonnegative signed 32-bit microsecond timestamp"
                        .into(),
                ]));
            }
            Ok((
                MediaTime {
                    value: i64::try_from(us)
                        .map_err(|_| MotionPhotoReadError::InvalidPresentation)?,
                    timescale: 1_000_000,
                },
                false,
            ))
        }
        None => Ok((
            MediaTime {
                value: 0,
                timescale: 1_000_000,
            },
            true,
        )),
    }
}

/// Write a Xiaomi Gallery-compatible Google Motion Photo 1.0 JPEG.
///
/// The output uses the standard GCamera directory with a positive
/// MotionPhoto/MotionPhotoVersion, a nonnegative signed 32-bit microsecond
/// timestamp and no legacy MicroVideo fields. A source without an exact
/// presentation time is written with a synthesized zero microsecond timestamp
/// and the report records timestampSynthesized: true; the writer never emits
/// the negative -1 placeholder. Negative or out-of-range source times are
/// rejected instead of being clamped.
pub(crate) fn write_xiaomi_jpeg(
    photo: &MotionPhoto<'_>,
    unmapped: UnmappedPolicy,
) -> std::result::Result<ExperimentalXiaomiJpeg, MotionPhotoReadError> {
    photo.validate()?;
    if photo.still().mime != "image/jpeg" {
        return Err(MotionPhotoReadError::ConversionBlocked(vec![
            "Xiaomi JPEG target requires a JPEG still".into(),
        ]));
    }
    let (source_still, items) = crate::jpeg_write::prepare_motion_still(photo.still_bytes()?)?;
    let video = photo.motion_video_bytes()?;
    let (time, timestamp_synthesized) = xiaomi_timestamp(photo.presentation_time())?;
    let description = crate::jpeg_write::android_jpeg_description(
        video.len(),
        &photo.motion_video().mime,
        Some(time),
        &items,
        "",
    )?;
    let still = crate::jpeg_write::write_xmp(
        source_still,
        &description,
        photo.asset().layout == PhysicalLayout::PairedFiles,
    )?;
    let mut bytes = Vec::with_capacity(still.len() + video.len());
    bytes.extend_from_slice(&still);
    bytes.extend_from_slice(video);

    let parsed = MotionPhoto::parse(
        crate::Input::SingleFile(&bytes),
        crate::ParseOptions::strict(),
    )?;
    if parsed.motion_video_bytes()? != video {
        return Err(MotionPhotoReadError::InvalidResource);
    }
    if !parsed.layout_invariants()?.is_canonical_single_file() {
        return Err(MotionPhotoReadError::UnsupportedLayout(
            "Xiaomi writer output is not a canonical single file",
        ));
    }
    if crate::jpeg_write::encoded_payload(source_still)?
        != crate::jpeg_write::encoded_payload(parsed.still_bytes()?)?
    {
        return Err(MotionPhotoReadError::InvalidStill);
    }
    if !xiaomi_legacy_gallery_jpeg_probe(&bytes)? {
        return Err(MotionPhotoReadError::UnsupportedLayout(
            "Xiaomi Gallery predicate rejected the written JPEG",
        ));
    }
    let mut files = vec![OutputFile {
        role: ResourceRole::PrimaryStill,
        mime: "image/jpeg".into(),
        bytes,
        sidecar_for: None,
    }];
    let extras = photo
        .resources()
        .filter(|r| {
            r.id != photo.still().id && r.id != photo.motion_video().id && r.parent.is_none()
        })
        .collect::<Vec<_>>();
    if !extras.is_empty() && unmapped == UnmappedPolicy::Reject {
        return Err(MotionPhotoReadError::ConversionBlocked(vec![
            "Xiaomi target requires an explicit policy for independent auxiliary resources".into(),
        ]));
    }
    let mut sidecars = Vec::new();
    let mut dropped = Vec::new();
    for resource in extras {
        if unmapped == UnmappedPolicy::PreserveSidecars {
            let mut bytes = Vec::new();
            photo.extract(resource, &mut bytes)?;
            sidecars.push(resource.id.0);
            files.push(OutputFile {
                role: resource.role,
                mime: resource.mime.clone(),
                bytes,
                sidecar_for: Some(resource.id),
            });
        } else {
            dropped.push(resource.id.0);
        }
    }
    let report = json!({
        "target": "xiaomi-jpeg",
        "timestampUs": time.value,
        "timestampSynthesized": timestamp_synthesized,
        "videoBytes": video.len(),
        "stillBytes": still.len(),
        "unmappedSidecars": sidecars,
        "droppedResources": dropped,
    });
    Ok(ExperimentalXiaomiJpeg { files, report })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, ParseOptions};

    const DEMO: &[u8] = include_bytes!("../../tests/data/web/public/demo/motion-photo.jpg");

    fn parts<'a>(still: &'a [u8], movie: &'a [u8], time: Option<MediaTime>) -> MotionPhoto<'a> {
        MotionPhoto::parse(
            Input::Parts {
                still,
                movie,
                presentation: time,
            },
            ParseOptions::compatible(),
        )
        .unwrap()
    }

    fn demo_still_movie() -> (Vec<u8>, Vec<u8>) {
        let photo =
            MotionPhoto::parse(Input::SingleFile(DEMO), ParseOptions::compatible()).unwrap();
        (
            photo.still_bytes().unwrap().to_vec(),
            photo.motion_video_bytes().unwrap().to_vec(),
        )
    }

    #[test]
    fn writes_a_canonical_xiaomi_jpeg_with_the_source_time() {
        let photo =
            MotionPhoto::parse(Input::SingleFile(DEMO), ParseOptions::compatible()).unwrap();
        let source_time = photo.presentation_time();
        let written = write_xiaomi_jpeg(&photo, UnmappedPolicy::Reject).unwrap();
        assert_eq!(written.files.len(), 1);
        assert_eq!(written.report["timestampSynthesized"], false);
        let bytes = &written.files[0].bytes;
        let parsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict()).unwrap();
        assert_eq!(parsed.presentation_time(), source_time);
        assert!(parsed
            .layout_invariants()
            .unwrap()
            .is_canonical_single_file());
        assert!(xiaomi_legacy_gallery_jpeg_probe(bytes).unwrap());
        let xmp = crate::jpeg_write::first_xmp(bytes).unwrap().unwrap();
        let parsed_xmp = crate::android::parse_xmp(xmp).unwrap();
        for legacy in [
            "Camera:MicroVideo",
            "Camera:MicroVideoVersion",
            "Camera:MicroVideoOffset",
        ] {
            assert!(!parsed_xmp.camera_values.contains_key(legacy), "{legacy}");
        }
        assert_eq!(parsed_xmp.camera_values.get("Camera:MotionPhoto"), Some(&1));
        assert_eq!(
            parsed_xmp.camera_values.get("Camera:MotionPhotoVersion"),
            Some(&1)
        );
    }

    #[test]
    fn missing_time_synthesizes_zero_instead_of_minus_one() {
        let (still, movie) = demo_still_movie();
        let photo = parts(&still, &movie, None);
        let written = write_xiaomi_jpeg(&photo, UnmappedPolicy::Reject).unwrap();
        assert_eq!(written.report["timestampSynthesized"], true);
        assert_eq!(written.report["timestampUs"], 0);
        let bytes = &written.files[0].bytes;
        let parsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict()).unwrap();
        assert_eq!(
            parsed.presentation_time(),
            Some(MediaTime {
                value: 0,
                timescale: 1_000_000
            })
        );
        assert!(xiaomi_legacy_gallery_jpeg_probe(bytes).unwrap());
        let xmp = crate::jpeg_write::first_xmp(bytes).unwrap().unwrap();
        let text = String::from_utf8_lossy(xmp);
        assert!(
            !text.contains("MotionPhotoPresentationTimestampUs=\"-1\""),
            "{text}"
        );
    }

    #[test]
    fn timestamp_policy_rejects_negative_and_overflowing_values() {
        for time in [
            MediaTime {
                value: -5,
                timescale: 1_000_000,
            },
            MediaTime {
                value: i64::from(i32::MAX) + 1,
                timescale: 1_000_000,
            },
        ] {
            let error = xiaomi_timestamp(Some(time)).unwrap_err();
            assert!(
                matches!(error, MotionPhotoReadError::ConversionBlocked(_)),
                "{error}"
            );
        }
        let error = xiaomi_timestamp(Some(MediaTime {
            value: 1,
            timescale: 3,
        }))
        .unwrap_err();
        assert!(matches!(error, MotionPhotoReadError::InvalidPresentation));
        let (time, synthesized) = xiaomi_timestamp(None).unwrap();
        assert_eq!(
            time,
            MediaTime {
                value: 0,
                timescale: 1_000_000
            }
        );
        assert!(synthesized);
        let (time, synthesized) = xiaomi_timestamp(Some(MediaTime {
            value: 812_500,
            timescale: 1_000_000,
        }))
        .unwrap();
        assert_eq!(time.value, 812_500);
        assert!(!synthesized);
    }

    #[test]
    fn large_movie_keeps_the_canonical_single_file_layout() {
        let (still, movie) = demo_still_movie();
        let payload = vec![0x5a; 40 * 1024 * 1024];
        let mdat = liblivephoto_format::isobmff::make_box(
            liblivephoto_format::FourCC::new(*b"mdat"),
            &payload,
        )
        .unwrap();
        let mut movie = movie;
        movie.extend_from_slice(&mdat);
        let photo = parts(&still, &movie, None);
        let written = write_xiaomi_jpeg(&photo, UnmappedPolicy::Reject).unwrap();
        let bytes = &written.files[0].bytes;
        assert!(bytes.len() > 40 * 1024 * 1024);
        let parsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict()).unwrap();
        let invariants = parsed.layout_invariants().unwrap();
        assert!(invariants.is_canonical_single_file());
        assert_eq!(invariants.video_end, bytes.len() as u64);
    }
}
