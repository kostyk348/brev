//! W7: the allocation budget is configurable from the CLI (--max-alloc) and
//! the environment (BREV_MAX_ALLOC), and a program that grows past it fails
//! with E-LIMIT instead of eating RAM.

use std::process::Command;

fn run_cli(args: &[&str], env_extra: &[(&str, &str)]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_brev"));
    cmd.args(args);
    cmd.env_remove("BREV_MAX_ALLOC");
    for (k, v) in env_extra {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run brev");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn max_alloc_flag_reports_e_limit() {
    let (code, out, err) = run_cli(
        &[
            "eval",
            "--max-alloc",
            "4096",
            "grow(s) = grow(s + s). grow(\"x\").",
        ],
        &[],
    );
    assert_eq!(code, 1, "stdout={out}\nstderr={err}");
    assert!(err.contains("E-LIMIT"), "stderr={err}");
    assert!(err.contains("memory budget exceeded"), "stderr={err}");
}

#[test]
fn brev_max_alloc_env_sets_the_cap_and_the_flag_overrides_it() {
    let src = "len(repeat(\"x\" 100000)).";
    let (code, _out, err) = run_cli(&["eval", src], &[("BREV_MAX_ALLOC", "4096")]);
    assert_eq!(code, 1, "stderr={err}");
    assert!(err.contains("E-LIMIT"), "stderr={err}");

    let (code, out, err) = run_cli(
        &["eval", "--max-alloc", "1048576", src],
        &[("BREV_MAX_ALLOC", "100")],
    );
    assert_eq!(code, 0, "stdout={out}\nstderr={err}");
    assert!(out.contains("100000"), "stdout={out}");
}

#[test]
fn max_alloc_zero_disables_the_cap() {
    let (code, out, err) = run_cli(
        &["eval", "--max-alloc", "0", "len(repeat(\"x\" 200000))."],
        &[],
    );
    assert_eq!(code, 0, "stdout={out}\nstderr={err}");
    assert!(out.contains("200000"), "stdout={out}");
}
