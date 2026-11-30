use crate::MotionPhotoReadError;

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
