use std::process::Command;

#[test]
fn help_aliases_return_identical_usage_without_an_input() {
    let first = Command::new(env!("CARGO_BIN_EXE_llp")).output().unwrap();
    assert!(first.status.success());
    assert!(first.stderr.is_empty());
    assert!(first.stdout.starts_with(b"LibLivePhoto CLI\n"));
    for alias in ["help", "--help", "-h"] {
        let output = Command::new(env!("CARGO_BIN_EXE_llp"))
            .arg(alias)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, first.stdout);
        assert!(output.stderr.is_empty());
    }
}
