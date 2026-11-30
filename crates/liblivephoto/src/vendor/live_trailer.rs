use crate::motion_video::standalone_bmff_length;
use std::ops::Range;

const TAG_LEN: usize = 20;

pub(crate) struct LiveTrailer {
    pub(crate) video: Range<usize>,
}

pub(crate) fn parse(jpeg: &[u8]) -> Option<LiveTrailer> {
    if !jpeg.starts_with(b"\xff\xd8") {
        return None;
    }
    let tag_start = jpeg.len().checked_sub(TAG_LEN)?;
    let tag = std::str::from_utf8(&jpeg[tag_start..]).ok()?;
    let declared = decimal(tag.trim_end_matches(' ').strip_prefix("LIVE_")?)?;
    let play_info_start = tag_start.checked_sub(TAG_LEN)?;

    // In the versioned framing the size includes the final 20-byte tag.
    // In the legacy framing it counts only the movie. Both formulas give
    // the same start, but the movie and metadata end at different offsets.
    let video_start = play_info_start.checked_sub(declared)?;
    let mut video_end = play_info_start;
    if let Some(version_start) = play_info_start.checked_sub(TAG_LEN) {
        let version = std::str::from_utf8(&jpeg[version_start..play_info_start]).ok();
        if version.is_some_and(|tag| {
            tag.trim_end_matches(' ')
                .split_at_checked(4)
                .is_some_and(|(prefix, frame)| {
                    prefix.eq_ignore_ascii_case("v2_f") && decimal(frame).is_some()
                })
        }) {
            video_end = version_start;
        }
    }

    let video = jpeg.get(video_start..video_end)?;
    if standalone_bmff_length(video).ok()? != video.len() {
        return None;
    }
    liblivephoto_format::jpeg_image_end(&jpeg[..video_start], 0).ok()?;
    Some(LiveTrailer {
        video: video_start..video_end,
    })
}

fn decimal(digits: &str) -> Option<usize> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}
