use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

#[derive(Debug)]
pub struct Usage(pub String);

impl fmt::Display for Usage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Usage {}

pub struct Args {
    pub command: String,
    pub positionals: Vec<String>,
    options: BTreeMap<String, Vec<String>>,
}

impl Args {
    pub fn flag(&self, name: &str) -> bool {
        self.options.contains_key(name)
    }

    pub fn one(&self, name: &str) -> Option<&str> {
        self.options.get(name)?.last().map(String::as_str)
    }

    pub fn path(&self, name: &str) -> Option<PathBuf> {
        self.one(name).map(PathBuf::from)
    }
    pub fn many(&self, name: &str) -> &[String] {
        self.options.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn required(&self, name: &str) -> Result<&str, Usage> {
        self.one(name)
            .ok_or_else(|| Usage(format!("{name} is required")))
    }

    pub fn only(&self, allowed: &[&str]) -> Result<(), Usage> {
        if let Some(name) = self
            .options
            .keys()
            .find(|name| !allowed.contains(&name.as_str()))
        {
            return Err(Usage(format!(
                "unexpected option {name:?} for {}",
                self.positionals[0]
            )));
        }
        Ok(())
    }
}

struct Spec {
    name: &'static str,
    synopsis: &'static str,
    flags: &'static [&'static str],
    values: &'static [&'static str],
    positionals: usize,
}

const SPECS: &[Spec] = &[
    Spec {
        name: "verify-crates",
        synopsis: "[--allow-dirty] [--archives DIR]",
        flags: &["--allow-dirty"],
        values: &["--archives"],
        positionals: 0,
    },
    Spec {
        name: "external-consumer",
        synopsis: "[--packages DIR]",
        flags: &[],
        values: &["--packages"],
        positionals: 0,
    },
    Spec {
        name: "test-c-abi",
        synopsis: "",
        flags: &[],
        values: &[],
        positionals: 0,
    },
    Spec {
        name: "test-java",
        synopsis: "[--compiler-java-home DIR]",
        flags: &[],
        values: &["--compiler-java-home"],
        positionals: 0,
    },
    Spec {
        name: "test-syntax-contracts",
        synopsis: "",
        flags: &[],
        values: &[],
        positionals: 0,
    },
    Spec {
        name: "fixtures",
        synopsis: "[--fetch] [--root DIR] [--manifest FILE]",
        flags: &["--fetch"],
        values: &["--root", "--manifest"],
        positionals: 0,
    },
    Spec {
        name: "test-google-differential-contract",
        synopsis: "[--reference-source DIR --reference-build DIR]",
        flags: &[],
        values: &["--reference-source", "--reference-build"],
        positionals: 0,
    },
    Spec {
        name: "verify-extraction",
        synopsis: "run|launch|doctor|drive|cleanup --evidence DIR\n  xtask verify-extraction replay-budget|replay-history --evidence DIR [--source DIR] [--case E1|E2|E3]\n  xtask verify-extraction test-ownership\n  xtask verify-extraction registry --version X.Y.Z --manifest FILE --receipt FILE",
        flags: &[],
        values: &["--evidence", "--source", "--case", "--version", "--manifest", "--receipt"],
        positionals: 1,
    },
];

pub fn parse() -> Result<Option<Args>, Usage> {
    parse_args(std::env::args_os().skip(1).map(|argument| {
        argument
            .into_string()
            .map_err(|_| Usage("arguments must be valid Unicode".into()))
    }))
}

fn parse_args(
    tokens: impl IntoIterator<Item = Result<String, Usage>>,
) -> Result<Option<Args>, Usage> {
    let mut tokens = tokens.into_iter().peekable();
    let command = tokens
        .next()
        .transpose()?
        .ok_or_else(|| Usage("expected a subcommand (see --help)".into()))?;
    if matches!(command.as_str(), "-h" | "--help") {
        println!("Usage: xtask <subcommand> [arguments]");
        for spec in SPECS {
            println!("  {} {}", spec.name, spec.synopsis);
        }
        return Ok(None);
    }
    let spec = SPECS
        .iter()
        .find(|spec| spec.name == command)
        .ok_or_else(|| Usage(format!("unknown subcommand {command:?} (see --help)")))?;
    let mut args = Args {
        command,
        positionals: Vec::new(),
        options: BTreeMap::new(),
    };
    while let Some(token) = tokens.next().transpose()? {
        if matches!(token.as_str(), "-h" | "--help") {
            println!("Usage: xtask {} {}", spec.name, spec.synopsis);
            return Ok(None);
        }
        if token == "--" {
            args.positionals
                .extend(tokens.collect::<Result<Vec<_>, _>>()?);
            break;
        }
        let (name, value) = token
            .split_once('=')
            .map_or((token.as_str(), None), |(name, value)| (name, Some(value)));
        if spec.flags.contains(&name) && value.is_none() {
            args.options.entry(name.into()).or_default();
        } else if spec.values.contains(&name) {
            let value = match value {
                Some(value) => value.to_owned(),
                None => match tokens.peek() {
                    Some(Ok(next)) if !next.starts_with('-') => {
                        tokens.next().expect("peeked option value")?
                    }
                    _ => return Err(Usage(format!("{name} requires a value"))),
                },
            };
            args.options.entry(name.into()).or_default().push(value);
        } else if token.starts_with('-') {
            return Err(Usage(format!("unexpected option {token:?}")));
        } else {
            args.positionals.push(token);
        }
    }
    if args.positionals.len() != spec.positionals {
        return Err(Usage(format!(
            "expected: xtask {} {}",
            spec.name, spec.synopsis
        )));
    }
    Ok(Some(args))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(tokens: &[&str]) -> Result<Option<Args>, Usage> {
        parse_args(tokens.iter().map(|s| Ok((*s).to_owned())))
    }

    #[test]
    fn accepts_flags_values_and_help() {
        let args = parse(&["verify-crates", "--allow-dirty", "--archives=two words"])
            .unwrap()
            .unwrap();
        assert!(args.flag("--allow-dirty"));
        assert_eq!(args.path("--archives"), Some(PathBuf::from("two words")));
        assert!(parse(&["test-java", "--help"]).unwrap().is_none());
    }

    #[test]
    fn rejects_unknown_or_missing_arguments() {
        for tokens in [
            &[][..],
            &["unknown"],
            &["test-java", "--compiler-java-home"],
            &["test-java", "--compiler-java-home", "--bad"],
            &["test-c-abi", "extra"],
            &["verify-crates", "--allow-dirty=no"],
        ] {
            assert!(parse(tokens).is_err(), "{tokens:?}");
        }
    }
}
