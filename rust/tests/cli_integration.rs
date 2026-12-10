#![forbid(unsafe_code)]

use assert_cmd::Command;
use predicates::prelude::*;
use std::io::Write;
use tempfile::NamedTempFile;

#[test]
fn help_lists_all_subcommands() {
    Command::cargo_bin("procmon-rs")
        .expect("binary")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("live"))
        .stdout(predicate::str::contains("watch"))
        .stdout(predicate::str::contains("top"))
        .stdout(predicate::str::contains("stat"))
        .stdout(predicate::str::contains("doctor"));
}

#[test]
fn doctor_command_succeeds_and_prints_report() {
    Command::cargo_bin("procmon-rs")
        .expect("binary")
        .arg("doctor")
        .assert()
        .success()
        .stdout(predicate::str::contains("ProcMon Doctor (autodetect)"))
        .stdout(predicate::str::contains("Platform"))
        .stdout(predicate::str::contains("GPU backend"))
        .stdout(predicate::str::contains("in-memory"))
        .stdout(predicate::str::contains("Rust"));
}

#[test]
fn top_command_succeeds_with_limit_and_interval() {
    Command::cargo_bin("procmon-rs")
        .expect("binary")
        .args(["top", "--limit", "5", "--interval", "0.5"])
        .assert()
        .success()
        .stdout(predicate::str::contains("System Snapshot"))
        .stdout(predicate::str::contains("Processes"))
        .stdout(predicate::str::contains("PID"));
}

#[test]
fn stat_command_succeeds_and_prints_charts() {
    Command::cargo_bin("procmon-rs")
        .expect("binary")
        .args(["stat", "--interval", "0.5", "--seconds", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Block charts"))
        .stdout(predicate::str::contains("Overview"))
        .stdout(predicate::str::contains("CPU"));
}

#[test]
fn watch_missing_pid_prints_clean_message() {
    Command::cargo_bin("procmon-rs")
        .expect("binary")
        .args(["watch", "99999999"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Cannot access PID 99999999."));
}

#[test]
fn live_respects_autoquit_and_custom_config() {
    let mut cfg_file = NamedTempFile::new().expect("temp config");
    writeln!(cfg_file, "interval = 0.5\nsamples = 20\ncolor = false").expect("write");

    Command::cargo_bin("procmon-rs")
        .expect("binary")
        .env("PROCMON_CONFIG", cfg_file.path())
        .env("PROCMON_AUTOQUIT", "0.6")
        .arg("live")
        .assert()
        .success();
}
