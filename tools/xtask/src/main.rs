#![forbid(unsafe_code)]

mod abi;
mod acceptance;
mod cli;
mod consumer;
mod crates;
mod extraction;
mod fixtures;
mod google;
mod history;
mod media;
mod registry;
mod replay;
mod sha256;
mod support;
mod syntax;

use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(error.downcast_ref::<cli::Usage>().map_or(1, |_| 2))
        }
    }
}

fn run() -> support::Result<()> {
    let Some(args) = cli::parse()? else {
        return Ok(());
    };
    let root = support::root()?;
    match args.command.as_str() {
        "verify-crates" => {
            crates::verify(&root, args.flag("--allow-dirty"), args.path("--archives"))
        }
        "external-consumer" => consumer::run(&root, args.path("--packages").as_deref()),
        "test-c-abi" => abi::run(&root),
        "test-java" => abi::java(&root, args.one("--compiler-java-home")),
        "test-syntax-contracts" => syntax::run(&root),
        "fixtures" => fixtures::run(
            &root,
            args.path("--root"),
            args.path("--manifest"),
            args.flag("--fetch"),
        ),
        "test-google-differential-contract" => google::test(
            &root,
            args.path("--reference-source").as_deref(),
            args.path("--reference-build").as_deref(),
        ),
        "verify-extraction" => extraction::run(&root, &args),
        _ => unreachable!("validated command"),
    }
}
