// necessist: skip-file

use assert_cmd::{assert::OutputAssertExt, cargo::cargo_bin_cmd};
use elaborate::std::{
    fs::{read_dir_wc, read_to_string_wc},
    process::CommandContext,
};
use std::{
    process::{Command, Stdio},
    str::FromStr,
};
use test_hook::{test, test_hook};

mod util;
use util::over_60_seconds_implies_include_ignored;

#[test_hook]
fn test_hook(command: &mut Command) {
    over_60_seconds_implies_include_ignored(command);
}

#[test]
fn clippy() {
    Command::new("cargo")
        .args([
            "+nightly",
            "clippy",
            "--all-targets",
            "--",
            "--deny=warnings",
        ])
        .assert()
        .success();
}

#[test]
#[ignore = "slow"]
fn dylint() {
    let mut command = Command::new("cargo");
    command.args(["dylint", "--all", "--", "--all-targets"]);
    command.env("DYLINT_RUSTFLAGS", "--deny=warnings");
    #[cfg(windows)]
    command.env("CARGO_BUILD_RUSTFLAGS", "--allow=linker-messages");
    command.stdout(Stdio::inherit());
    command.stderr(Stdio::inherit());
    command.assert().success();
}

#[test]
fn each_fixture_is_in_its_own_workspace() {
    for result in read_dir_wc("fixtures").unwrap() {
        let entry = result.unwrap();
        let path = entry.path();
        let cargo_toml_path = path.join("Cargo.toml");
        let contents = read_to_string_wc(cargo_toml_path).unwrap();
        let table = toml::Table::from_str(&contents).unwrap();
        assert!(
            table.get("workspace").is_some(),
            "failed for: {}",
            path.display()
        );
    }
}

#[test]
fn elaborate_disallowed_methods() {
    let status = elaborate::disallowed_methods()
        .arg("--all-targets")
        .status_wc()
        .unwrap();
    assert!(status.success());
}

#[test]
fn supply_chain() {
    supply_chain::check("supply_chain.json");
}

#[test]
fn udeps() {
    Command::new("cargo")
        .args(["+nightly", "udeps", "--all-features", "--all-targets"])
        .assert()
        .success();
}

#[test]
fn version_string_starts_with_package_name_and_version() {
    const PREFIX: &str = concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION"), " ");
    let mut command = cargo_bin_cmd!("rustdoc-prettier");
    command.arg("--version");
    command
        .assert()
        .success()
        .stdout(predicates::str::starts_with(PREFIX));
}
