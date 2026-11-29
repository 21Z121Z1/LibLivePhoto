# Release preparation

The current package version is a 0.1.0 candidate. The supported minimum Rust version
is 1.96. The workspace contains `liblivephoto-format`, `liblivephoto`, and
`liblivephoto-cli`; the Python adapter is packaged separately.

Before publication, run the portable tests, Clippy, public fixtures and independent
media checks listed in README. Run `cargo fetch --locked`, then:

```sh
python3 scripts/release_check.py --output evidence/local/new-release-check
```

This creates crate archives, unpacks them outside the source workspace, tests all
included targets/features, installs the optimized CLI from the unpacked CLI crate,
and uses that binary to convert/extract a fixture. The report records archive and
binary SHA-256 values. Tests that require repository-level external sample manifests
remain in repository CI and are excluded from crate archives.

The script uses local sibling dependency patches for archive verification. This
also avoids an observed Cargo 1.96 Homebrew temporary-registry error, `no hash listed`,
during `cargo package --workspace` verification. The check does not prove that the
registry contains the unpublished sibling versions, and it does not publish them.

When publication is authorized, review the exact commit and CI results, merge the
implementation, then publish in dependency order: format crate, library, CLI.
Publish the Python adapter only after its CLI version is available. Build binary
artifacts for each claimed platform and bind them to that release commit. Keep
experimental vendor features opt-in and target-consumer status Unverified until
matching device evidence exists.
