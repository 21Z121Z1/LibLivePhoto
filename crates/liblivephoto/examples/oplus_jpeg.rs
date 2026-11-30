use liblivephoto::experimental_oplus::{write_oplus_jpeg, OplusJpegOptions};
use liblivephoto::{Input, MotionPhoto, ParseOptions, UnmappedPolicy};
use std::env;
use std::fs;
use std::process;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() != 2 {
        eprintln!("usage: oplus_jpeg <INPUT_MOTION_PHOTO.jpg> <OUTPUT_OPLUS.jpg>");
        process::exit(2);
    }
    let input_path = &args[0];
    let output_path = &args[1];

    let bytes = fs::read(input_path).unwrap_or_else(|e| {
        eprintln!("failed to read {input_path}: {e}");
        process::exit(1);
    });

    let photo = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::compatible())
        .unwrap_or_else(|e| {
            eprintln!("failed to parse {input_path}: {e}");
            process::exit(1);
        });

    let result = write_oplus_jpeg(
        &photo,
        &OplusJpegOptions::default(),
        UnmappedPolicy::DropExplicitly,
    )
    .unwrap_or_else(|e| {
        eprintln!("write_oplus_jpeg failed: {e}");
        process::exit(1);
    });

    fs::write(output_path, &result.files[0].bytes).unwrap_or_else(|e| {
        eprintln!("failed to write {output_path}: {e}");
        process::exit(1);
    });

    println!("{}", serde_json::to_string_pretty(&result.report).unwrap());
}
