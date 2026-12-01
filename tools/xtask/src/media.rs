use crate::sha256;
use crate::support::{check_output, command, ensure, json_array, json_str, timed_output, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub struct BoxView<'a> {
    pub start: usize,
    pub end: usize,
    pub kind: &'a [u8],
    pub payload: &'a [u8],
}

pub fn boxes(data: &[u8]) -> Result<Vec<BoxView<'_>>> {
    let mut result = Vec::new();
    let mut start = 0;
    while start < data.len() {
        let rest = &data[start..];
        let head = rest.get(..8).ok_or("truncated media box header")?;
        let (length, header) = match u32::from_be_bytes(head[..4].try_into()?) {
            0 => (rest.len(), 8),
            1 => (
                usize::try_from(u64::from_be_bytes(
                    rest.get(8..16)
                        .ok_or("truncated extended box size")?
                        .try_into()?,
                ))?,
                16,
            ),
            length => (length as usize, 8),
        };
        ensure(
            length >= header && length <= rest.len(),
            "invalid media box size",
        )?;
        let end = start + length;
        result.push(BoxView {
            start,
            end,
            kind: &head[4..8],
            payload: &rest[header..length],
        });
        start = end;
    }
    Ok(result)
}

pub fn make_box(kind: &[u8], payload: &[u8]) -> Result<Vec<u8>> {
    let size = u32::try_from(payload.len().checked_add(8).ok_or("box size overflow")?)?;
    Ok([size.to_be_bytes().as_slice(), kind, payload].concat())
}

pub fn stz2(data: &[u8]) -> Result<(Vec<u8>, usize)> {
    let mut output = Vec::new();
    let mut tables = 0;
    for item in boxes(data)? {
        match item.kind {
            b"stsz" => {
                let header = item.payload.get(..12).ok_or("truncated stsz")?;
                let flags = u32::from_be_bytes(header[0..4].try_into()?);
                let constant = u32::from_be_bytes(header[4..8].try_into()?);
                let count = u32::from_be_bytes(header[8..12].try_into()?);
                ensure(flags == 0 && count <= 100_000, "unsupported stsz header")?;
                let mut body = [b"\0\0\0\0\0\0\0\x10".as_slice(), &count.to_be_bytes()].concat();
                for index in 0..count as usize {
                    let size = if constant == 0 {
                        let at = 12 + index * 4;
                        u32::from_be_bytes(
                            item.payload
                                .get(at..at + 4)
                                .ok_or("truncated stsz size")?
                                .try_into()?,
                        )
                    } else {
                        constant
                    };
                    body.extend(u16::try_from(size)?.to_be_bytes());
                }
                output.extend(make_box(b"stz2", &body)?);
                tables += 1;
            }
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => {
                let (payload, count) = stz2(item.payload)?;
                output.extend(make_box(item.kind, &payload)?);
                tables += count;
            }
            _ => output.extend_from_slice(&data[item.start..item.end]),
        }
    }
    Ok((output, tables))
}

pub type Packet = (u64, String, String, String, usize, String);

fn rational(numerator: i128, denominator: i128) -> Result<String> {
    ensure(denominator > 0, "invalid packet time-base denominator")?;
    let (mut a, mut b) = (numerator.unsigned_abs(), denominator as u128);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let divisor = i128::try_from(a)?;
    let (numerator, denominator) = (numerator / divisor, denominator / divisor);
    if denominator == 1 {
        Ok(numerator.to_string())
    } else {
        Ok(format!("{numerator}/{denominator}"))
    }
}

fn integer(value: &Value) -> Result<i128> {
    if let Some(number) = value.as_i64() {
        return Ok(number.into());
    }
    if let Some(number) = value.as_u64() {
        return Ok(number.into());
    }
    Ok(value.as_str().ok_or("invalid packet integer")?.parse()?)
}

pub fn packet_facts(path: &Path) -> Result<(Vec<Packet>, Value)> {
    let raw = fs::read(path)?;
    // Keep the independent extent test aligned with the authored fixtures.
    let mdats: Vec<_> = boxes(&raw)?
        .into_iter()
        .filter(|item| item.kind == b"mdat")
        .map(|item| (item.start + 8, item.end))
        .collect();
    let mut probe = command(
        path.parent().ok_or("missing media parent")?,
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_streams",
            "-show_packets",
            "-show_data_hash",
            "sha256",
            "-of",
            "json",
        ],
    );
    probe.arg(path);
    let output = timed_output(&mut probe, 40)?;
    check_output(&probe, &output)?;
    let report: Value = serde_json::from_slice(&output.stdout)?;
    let mut scales = BTreeMap::new();
    for stream in json_array(&report, "streams")? {
        let index = stream["index"].as_u64().ok_or("missing stream index")?;
        let (a, b) = json_str(stream, "time_base")?
            .split_once('/')
            .ok_or("missing stream time base")?;
        scales.insert(index, (a.parse::<i128>()?, b.parse::<i128>()?));
    }
    let mut packets = Vec::new();
    for packet in json_array(&report, "packets")? {
        let at = usize::try_from(integer(&packet["pos"])?)?;
        let length = usize::try_from(integer(&packet["size"])?)?;
        let end = at.checked_add(length).ok_or("packet offset overflow")?;
        ensure(
            mdats.iter().any(|&(lo, hi)| at >= lo && end <= hi),
            "packet outside mdat",
        )?;
        let digest = json_str(packet, "data_hash")?
            .split_once(':')
            .ok_or("missing ffprobe digest")?
            .1
            .to_ascii_lowercase();
        ensure(
            sha256::bytes(&raw[at..end]) == digest,
            format!("sample target {packet}"),
        )?;
        let index = packet["stream_index"]
            .as_u64()
            .ok_or("missing packet stream index")?;
        let &(numerator, denominator) = scales.get(&index).ok_or("unknown packet stream index")?;
        let time = |field: &str| {
            rational(
                integer(&packet[field])?
                    .checked_mul(numerator)
                    .ok_or("packet time overflow")?,
                denominator,
            )
        };
        packets.push((
            index,
            time("dts")?,
            time("pts")?,
            time("duration")?,
            length,
            digest,
        ));
    }
    Ok((packets, report))
}

pub fn ffmpeg(path: &Path) -> Result<std::process::Command> {
    let mut command = command(
        path.parent().ok_or("missing media parent")?,
        "ffmpeg",
        &["-nostdin", "-v", "error", "-xerror", "-i"],
    );
    command.arg(path);
    Ok(command)
}

pub fn decoded_media(path: &Path) -> Result<Value> {
    let mut video = ffmpeg(path)?;
    video.args([
        "-map",
        "0:v:0",
        "-fps_mode",
        "passthrough",
        "-f",
        "framehash",
        "-hash",
        "sha256",
        "-",
    ]);
    let decoded = timed_output(&mut video, 40)?;
    check_output(&video, &decoded)?;
    let frames = String::from_utf8(decoded.stdout)?;
    let hashes = frames
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            line.rsplit_once(',')
                .map(|(_, hash)| hash.trim())
                .ok_or("invalid FFmpeg frame hash row")
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure(
        !hashes.is_empty(),
        format!("no video frames decoded: {}", path.display()),
    )?;

    let mut audio = ffmpeg(path)?;
    audio.args([
        "-map",
        "0:a:0",
        "-c:a",
        "pcm_s16le",
        "-f",
        "hash",
        "-hash",
        "sha256",
        "-",
    ]);
    let decoded = timed_output(&mut audio, 40)?;
    check_output(&audio, &decoded)?;
    let pcm = String::from_utf8(decoded.stdout)?;
    let (algorithm, pcm_hash) = pcm.trim().split_once('=').ok_or("invalid PCM hash")?;
    ensure(
        algorithm == "SHA256" && pcm_hash != sha256::bytes(b""),
        format!("no audio samples decoded: {}", path.display()),
    )?;
    Ok(json!({"frames_sha256": hashes, "pcm_s16le_sha256": pcm_hash}))
}
