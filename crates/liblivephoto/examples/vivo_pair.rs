//! An explicit, opt-in experiment. Never imports media into a device or gallery.
use liblivephoto::{experimental_vivo::*, *};
use serde_json::json;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn read(path: &str, max: u64) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > max {
        return Err("input budget exceeded".into());
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err("input grew beyond budget".into());
    }
    Ok(bytes)
}
fn write(path: &Path, data: &[u8]) -> Result<()> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?
        .write_all(data)?;
    Ok(())
}
fn save_output(
    photo: &MotionPhoto<'_>,
    output: &ExperimentalVivoPair,
    out: &Path,
    extra_file: Option<(&str, &[u8])>,
) -> Result<()> {
    fs::create_dir(out)?;
    let mut digests = Vec::new();
    for (i, file) in output.files.iter().enumerate() {
        let name = format!("resource-{i}.{}", media_extension(&file.mime));
        write(&out.join(&name), &file.bytes)?;
        digests.push(ArtifactDigest::new(name, &file.bytes));
    }
    if let Some((name, bytes)) = extra_file {
        write(&out.join(name), bytes)?;
        digests.push(ArtifactDigest::new(name, bytes));
    }
    let mut options = ConversionOptions::default();
    options.write.unmapped = UnmappedPolicy::PreserveSidecars;
    let case = ConsumerCase::for_profile(photo, "experimental_vivo_pair".into(), options, digests);
    write(
        &out.join("consumer-case.json"),
        &serde_json::to_vec_pretty(&case)?,
    )?;
    write(
        &out.join("report.json"),
        &serde_json::to_vec_pretty(&output.report)?,
    )?;
    println!("{}", output.report);
    Ok(())
}
fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let limit = ParseOptions::compatible().max_input_bytes as u64;
    match args.first().map(String::as_str) {
        Some("profile") if args.len() == 5 => {
            let still = read(&args[2], limit)?;
            let movie = read(&args[3], limit - still.len() as u64)?;
            let profile = VivoPairProfile::from_reference(args[1].clone(), &still, &movie)?;
            let out = Path::new(&args[4]);
            fs::create_dir(out)?;
            write(
                &out.join("profile.json"),
                &serde_json::to_vec_pretty(&profile)?,
            )?;
            println!(
                "{}",
                json!({"profile": "profile.json", "target_consumer": "unverified", "schema_version": 1})
            );
        }
        Some("write") if args.len() == 7 => {
            let profile_bytes = read(&args[1], 4 * 1024 * 1024)?;
            let profile: VivoPairProfile = serde_json::from_slice(&profile_bytes)?;
            let still = read(&args[2], limit)?;
            let movie = read(&args[3], limit - still.len() as u64)?;
            let photo = MotionPhoto::parse(
                Input::Parts {
                    still: &still,
                    movie: &movie,
                    presentation: None,
                },
                ParseOptions::compatible(),
            )?;
            let output = write_vivo_pair(
                &photo,
                &profile,
                &args[5],
                args[6].parse()?,
                UnmappedPolicy::PreserveSidecars,
            )?;
            save_output(
                &photo,
                &output,
                Path::new(&args[4]),
                Some(("writer-profile.json", &profile_bytes)),
            )?;
        }
        Some("write-minimal") if (6..=8).contains(&args.len()) => {
            let still = read(&args[1], limit)?;
            let movie = read(&args[2], limit - still.len() as u64)?;
            let photo = MotionPhoto::parse(
                Input::Parts {
                    still: &still,
                    movie: &movie,
                    presentation: None,
                },
                ParseOptions::compatible(),
            )?;
            let mut opts = VivoWriteOptions {
                image_frame_index: Some(args[5].parse()?),
                ..Default::default()
            };
            if let Some(fps) = args.get(6) {
                opts.video_fps = fps.parse()?;
            }
            if let Some(flag) = args.get(7) {
                opts.embed_original_cover = flag == "--embed-cover";
            }
            let output =
                write_vivo_pair_minimal(&photo, &args[4], &opts, UnmappedPolicy::PreserveSidecars)?;
            save_output(&photo, &output, Path::new(&args[3]), None)?;
        }
        Some("write-single") if (4..=5).contains(&args.len()) => {
            let still = read(&args[1], limit)?;
            let movie = read(&args[2], limit - still.len() as u64)?;
            let presentation = args
                .get(4)
                .map(|s| s.parse::<i64>())
                .transpose()?
                .map(|us| MediaTime {
                    value: us,
                    timescale: 1_000_000,
                });
            let photo = MotionPhoto::parse(
                Input::Parts {
                    still: &still,
                    movie: &movie,
                    presentation,
                },
                ParseOptions::compatible(),
            )?;
            let opts = VivoSingleFileOptions::default();
            let output = write_vivo_single_file(&photo, &opts, UnmappedPolicy::PreserveSidecars)?;
            save_output(&photo, &output, Path::new(&args[3]), None)?;
        }
        Some("inspect-pair") if (3..=4).contains(&args.len()) => {
            let still = read(&args[1], limit)?;
            let movie = read(&args[2], limit - still.len() as u64)?;
            let fps = args.get(3).map(|s| s.parse::<u32>()).transpose()?;
            let parsed = parse_vivo_pair(&still, &movie, fps)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "identifier": parsed.identifier,
                    "still_version": parsed.still_footer.fields.get("version"),
                    "movie_version": parsed.movie_footer.fields.get("version"),
                    "still_refocus_algo_source": parsed.still_footer.refocus_algo_source,
                    "movie_refocus_algo_source": parsed.movie_footer.refocus_algo_source,
                    "still_stream_keys": parsed.still_streams.iter().map(|s| s.key).collect::<Vec<_>>(),
                    "movie_stream_keys": parsed.movie_streams.iter().map(|s| s.key).collect::<Vec<_>>(),
                    "cover_time": parsed.cover_time,
                    "best_time_ms": parsed.best_time_ms,
                    "is_ios_version": parsed.is_ios_version,
                }))?
            );
        }
        _ => {
            return Err(
                "usage:\n  vivo_pair profile NAME REFERENCE_JPEG REFERENCE_MP4 NEW_DIR\n  vivo_pair write PROFILE_JSON STILL MOVIE NEW_DIR ID_28_ASCII FRAME_INDEX\n  vivo_pair write-minimal STILL MOVIE NEW_DIR ID_28_ASCII FRAME_INDEX [FPS] [--embed-cover]\n  vivo_pair write-single STILL MOVIE NEW_DIR [PRESENTATION_US]\n  vivo_pair inspect-pair STILL MOVIE [FPS]"
                    .into(),
            )
        }
    }
    Ok(())
}
