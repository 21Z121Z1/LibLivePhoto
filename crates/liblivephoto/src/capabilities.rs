//! Header-level Android Motion Photo capability checks. No media is decoded.
use crate::{MotionPhoto, TrackKind};
use liblivephoto_format::isobmff::{parse_boxes, BoxHeader};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityState {
    Satisfied,
    Unsupported,
    Unknown,
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityCheck {
    pub code: String,
    pub state: CapabilityState,
    pub track_id: Option<u32>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioProperties {
    pub sample_entry: String,
    pub channels: Option<u16>,
    pub sample_rate_hz: Option<u32>,
    pub sample_size_bits: Option<u16>,
    pub audio_object_type: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaCapabilities {
    pub contract: String,
    pub state: CapabilityState,
    pub checks: Vec<CapabilityCheck>,
    pub audio: Vec<(u32, AudioProperties)>,
    /// This remains unknown even if every supported header constraint is satisfied.
    pub decoded_media: CapabilityState,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaPolicy {
    /// Compatibility with the original API: return capability findings to the caller.
    #[default]
    ReportOnly,
    RejectUnsupported,
    RequireKnownCompatible,
}

fn child(data: &[u8], parent: &BoxHeader, kind: &[u8; 4]) -> Option<BoxHeader> {
    parse_boxes(data, parent.data_start..parent.data_end)
        .ok()?
        .into_iter()
        .find(|b| b.kind.as_bytes() == kind)
}
fn entry_boxes(data: &[u8], track_index: usize) -> Option<Vec<([u8; 4], &[u8])>> {
    let moov = parse_boxes(data, 0..data.len())
        .ok()?
        .into_iter()
        .find(|b| b.kind.as_bytes() == b"moov")?;
    let trak = parse_boxes(data, moov.data_start..moov.data_end)
        .ok()?
        .into_iter()
        .filter(|b| b.kind.as_bytes() == b"trak")
        .nth(track_index)?;
    let mdia = child(data, &trak, b"mdia")?;
    let minf = child(data, &mdia, b"minf")?;
    let stbl = child(data, &minf, b"stbl")?;
    let stsd = child(data, &stbl, b"stsd")?;
    let start = stsd.data_start.checked_add(8)?;
    if start > stsd.data_end {
        return None;
    }
    Some(
        parse_boxes(data, start..stsd.data_end)
            .ok()?
            .into_iter()
            .map(|b| (*b.kind.as_bytes(), &data[b.data_start..b.data_end]))
            .collect(),
    )
}
fn be16(p: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes(p.get(i..i + 2)?.try_into().ok()?))
}
fn be32(p: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(p.get(i..i + 4)?.try_into().ok()?))
}

// ISO 14496-1 descriptor lengths are at most four continuation bytes. Only
// documented containers are descended; scanning arbitrary bytes could find a fake ASC.
fn asc_descriptor(p: &[u8], depth: u8) -> Option<&[u8]> {
    if depth > 4 {
        return None;
    }
    let mut pos = 0;
    while pos < p.len() {
        let tag = *p.get(pos)?;
        pos += 1;
        let mut len = 0usize;
        let mut terminated = false;
        for _ in 0..4 {
            let b = *p.get(pos)?;
            pos += 1;
            len = len.checked_mul(128)?.checked_add((b & 127) as usize)?;
            if b & 128 == 0 {
                terminated = true;
                break;
            }
        }
        if !terminated {
            return None;
        }
        let end = pos.checked_add(len)?;
        let body = p.get(pos..end)?;
        pos = end;
        if tag == 5 {
            return Some(body);
        }
        let skip = match tag {
            3 => {
                let flags = *body.get(2)?;
                let mut n = 3usize;
                if flags & 0x80 != 0 {
                    n += 2;
                }
                if flags & 0x40 != 0 {
                    n += 1 + usize::from(*body.get(n)?);
                }
                if flags & 0x20 != 0 {
                    n += 2;
                }
                n
            }
            4 => {
                if body.first() != Some(&0x40) || body.get(1).map(|b| b >> 2) != Some(5) {
                    return None;
                }
                13
            }
            _ => continue,
        };
        if let Some(v) = asc_descriptor(body.get(skip..)?, depth + 1) {
            return Some(v);
        }
    }
    None
}
fn bits(p: &[u8], pos: &mut usize, n: usize) -> Option<u32> {
    if pos.checked_add(n)? > p.len().checked_mul(8)? {
        return None;
    }
    let mut v = 0;
    for _ in 0..n {
        v = (v << 1) | u32::from((p[*pos / 8] >> (7 - *pos % 8)) & 1);
        *pos += 1;
    }
    Some(v)
}
fn asc(p: &[u8]) -> Option<(u8, u32, u16)> {
    let mut pos = 0;
    let aot = bits(p, &mut pos, 5)?;
    let aot = if aot == 31 {
        32 + bits(p, &mut pos, 6)?
    } else {
        aot
    };
    let index = bits(p, &mut pos, 4)? as usize;
    let rate = if index == 15 {
        bits(p, &mut pos, 24)?
    } else {
        *[
            96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
        ]
        .get(index)?
    };
    let channel_config = bits(p, &mut pos, 4)?;
    // PCE and extended HE-AAC layouts require a fuller decoder configuration parser.
    let channels = match channel_config {
        1..=6 => channel_config,
        7 => 8,
        _ => return None,
    };
    Some((u8::try_from(aot).ok()?, rate, channels as u16))
}
fn audio_properties(kind: &[u8; 4], p: &[u8]) -> (AudioProperties, CapabilityState, String) {
    let mut info = AudioProperties {
        sample_entry: String::from_utf8_lossy(kind).into_owned(),
        channels: None,
        sample_rate_hz: None,
        sample_size_bits: None,
        audio_object_type: None,
    };
    if kind != b"mp4a" {
        return (
            info,
            CapabilityState::Unsupported,
            "Android requires AAC audio".into(),
        );
    }
    let version = be16(p, 8);
    let start = match version {
        Some(0) => 28,
        Some(1) => 44,
        _ => {
            return (
                info,
                CapabilityState::Unknown,
                "unsupported audio sample entry version".into(),
            )
        }
    };
    info.channels = be16(p, 16);
    info.sample_size_bits = be16(p, 18);
    let fixed_rate = be32(p, 24);
    info.sample_rate_hz = fixed_rate.map(|r| r >> 16);
    let Some(tail) = p.get(start..) else {
        return (
            info,
            CapabilityState::Unknown,
            "truncated audio sample entry".into(),
        );
    };
    let boxes = parse_boxes(tail, 0..tail.len()).unwrap_or_default();
    let esds = boxes
        .iter()
        .find(|b| b.kind.as_bytes() == b"esds")
        .map(|b| &tail[b.data_start..b.data_end]);
    let decoded = esds
        .and_then(|p| p.get(4..))
        .and_then(|p| asc_descriptor(p, 0))
        .and_then(asc);
    let Some((aot, rate, channels)) = decoded else {
        return (
            info,
            CapabilityState::Unknown,
            "AAC AudioSpecificConfig is absent or unsupported".into(),
        );
    };
    info.audio_object_type = Some(aot);
    if aot != 2 {
        return (
            info,
            CapabilityState::Unknown,
            "AAC object type is not covered by the AAC-LC check".into(),
        );
    }
    if info.channels != Some(channels)
        || info.sample_rate_hz != Some(rate)
        || fixed_rate.is_some_and(|r| r & 0xffff != 0)
    {
        return (
            info,
            CapabilityState::Unknown,
            "audio sample entry disagrees with AudioSpecificConfig".into(),
        );
    }
    if !matches!(channels, 1 | 2)
        || !matches!(rate, 44100 | 48000 | 96000)
        || info.sample_size_bits != Some(16)
    {
        return (
            info,
            CapabilityState::Unsupported,
            "AAC must declare mono/stereo, 16 bits, and 44100/48000/96000 Hz".into(),
        );
    }
    (
        info,
        CapabilityState::Satisfied,
        "AAC-LC header constraints satisfied; samples were not decoded".into(),
    )
}

impl MotionPhoto<'_> {
    pub fn android_capabilities(&self) -> MediaCapabilities {
        let mut result = MediaCapabilities {
            contract: "android-motion-photo-1.0-supported-headers".into(),
            state: CapabilityState::Unknown,
            checks: Vec::new(),
            audio: Vec::new(),
            decoded_media: CapabilityState::Unknown,
        };
        let Some(container) = self
            .asset()
            .containers
            .iter()
            .find(|c| c.resource == self.motion_video().id)
        else {
            return result;
        };
        let Ok(data) = self.motion_video_bytes() else {
            return result;
        };
        let video_count = container
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video)
            .count();
        let audio_count = container
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Audio)
            .count();
        result.checks.push(CapabilityCheck {
            code: "track_count".into(),
            state: if (1..=2).contains(&video_count) && audio_count <= 1 {
                CapabilityState::Satisfied
            } else {
                CapabilityState::Unsupported
            },
            track_id: None,
            detail: format!("{video_count} video and {audio_count} audio tracks"),
        });
        for track in &container.tracks {
            if !matches!(track.kind, TrackKind::Video | TrackKind::Audio) {
                continue;
            }
            let entries = entry_boxes(data, track.index).unwrap_or_default();
            if entries.is_empty() {
                result.checks.push(CapabilityCheck {
                    code: "sample_description".into(),
                    state: CapabilityState::Unknown,
                    track_id: Some(track.id),
                    detail: "no supported sample description".into(),
                });
            }
            for (kind, p) in entries {
                let (state, detail) = if track.kind == TrackKind::Video {
                    let config = match &kind {
                        b"avc1" | b"avc3" => Some(b"avcC"),
                        b"hvc1" | b"hev1" => Some(b"hvcC"),
                        b"av01" => Some(b"av1C"),
                        _ => None,
                    };
                    if let Some(config) = config {
                        let found = p.get(78..).and_then(|tail| {
                            parse_boxes(tail, 0..tail.len()).ok().map(|bs| {
                                bs.iter().any(|b| {
                                    b.kind.as_bytes() == config
                                        && match config {
                                            b"avcC" => {
                                                b.data_end - b.data_start >= 7
                                                    && tail[b.data_start] == 1
                                            }
                                            b"hvcC" => {
                                                b.data_end - b.data_start >= 23
                                                    && tail[b.data_start] == 1
                                            }
                                            b"av1C" => {
                                                b.data_end - b.data_start >= 4
                                                    && tail[b.data_start] == 0x81
                                            }
                                            _ => false,
                                        }
                                })
                            })
                        });
                        if found == Some(true)
                            && be16(p, 24).is_some_and(|v| v > 0)
                            && be16(p, 26).is_some_and(|v| v > 0)
                        {
                            (CapabilityState::Satisfied,"permitted video sample entry and configuration; decoding unverified".into())
                        } else {
                            (
                                CapabilityState::Unknown,
                                "video dimensions or codec configuration missing".into(),
                            )
                        }
                    } else {
                        (
                            CapabilityState::Unsupported,
                            format!(
                                "video sample entry {} is not AVC, HEVC or AV1",
                                String::from_utf8_lossy(&kind)
                            ),
                        )
                    }
                } else {
                    let (info, state, detail) = audio_properties(&kind, p);
                    result.audio.push((track.id, info));
                    (state, detail)
                };
                result.checks.push(CapabilityCheck {
                    code: if track.kind == TrackKind::Video {
                        "video_codec"
                    } else {
                        "audio_parameters"
                    }
                    .into(),
                    state,
                    track_id: Some(track.id),
                    detail,
                });
            }
        }
        if video_count == 2 {
            result.checks.push(CapabilityCheck {
                code: "secondary_frame_correspondence".into(),
                state: CapabilityState::Unknown,
                track_id: None,
                detail: "cross-track frame timestamp correspondence is not yet checked".into(),
            });
        }
        result.state = if result
            .checks
            .iter()
            .any(|c| c.state == CapabilityState::Unsupported)
        {
            CapabilityState::Unsupported
        } else if result
            .checks
            .iter()
            .any(|c| c.state == CapabilityState::Unknown)
        {
            CapabilityState::Unknown
        } else {
            CapabilityState::Satisfied
        };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn audio(channels: u16, asc_channels: u8, rate: u32, index: u8) -> Vec<u8> {
        let mut p = vec![0u8; 28];
        p[16..18].copy_from_slice(&channels.to_be_bytes());
        p[18..20].copy_from_slice(&16u16.to_be_bytes());
        p[24..28].copy_from_slice(&(rate << 16).to_be_bytes());
        let asc =
            ((2u16 << 11) | (u16::from(index) << 7) | (u16::from(asc_channels) << 3)).to_be_bytes();
        let mut decoder = vec![0x40, 0x15];
        decoder.extend([0; 11]);
        decoder.extend([5, 2]);
        decoder.extend(asc);
        let mut es = vec![0, 1, 0, 4, decoder.len() as u8];
        es.extend(decoder);
        let body = [vec![0; 4], vec![3, es.len() as u8], es].concat();
        p.extend(
            liblivephoto_format::isobmff::make_box(
                liblivephoto_format::FourCC::new(*b"esds"),
                &body,
            )
            .unwrap(),
        );
        p
    }
    #[test]
    fn aac_lc_constraints_distinguish_conflict_unsupported_and_unknown() {
        assert_eq!(
            audio_properties(b"mp4a", &audio(2, 2, 48000, 3)).1,
            CapabilityState::Satisfied
        );
        assert_eq!(
            audio_properties(b"mp4a", &audio(1, 1, 44100, 4)).1,
            CapabilityState::Satisfied
        );
        assert_eq!(
            audio_properties(b"mp4a", &audio(6, 6, 48000, 3)).1,
            CapabilityState::Unsupported
        );
        assert_eq!(
            audio_properties(b"mp4a", &audio(2, 2, 32000, 5)).1,
            CapabilityState::Unsupported
        );
        assert_eq!(
            audio_properties(b"mp4a", &audio(2, 1, 48000, 3)).1,
            CapabilityState::Unknown
        );
        assert_eq!(
            audio_properties(b"mp4a", &audio(2, 2, 30464, 0)).1,
            CapabilityState::Unknown
        );
        let valid = audio(2, 2, 48000, 3);
        for n in 0..valid.len() {
            assert_eq!(
                audio_properties(b"mp4a", &valid[..n]).1,
                CapabilityState::Unknown
            );
        }
        assert_eq!(
            audio_properties(b"alac", &valid).1,
            CapabilityState::Unsupported
        );
        assert!(asc_descriptor(&[5, 0x80, 0x80, 0x80, 0x80, 0], 0).is_none());
    }
}
