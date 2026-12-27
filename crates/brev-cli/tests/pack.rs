//! W8: `brev pack` — single-file module bundle with strict diagnostics.

use std::path::PathBuf;
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_brev")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("brev-pack-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn run(cwd: &PathBuf, args: &[&str], no_vm: bool) -> (i32, String, String) {
    let mut cmd = Command::new(bin());
    cmd.args(args).current_dir(cwd);
    if no_vm {
        cmd.env("BREV_NO_VM", "1");
    } else {
        cmd.env_remove("BREV_NO_VM");
    }
    let out = cmd.output().expect("run brev");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn packed_bundle_runs_identically_without_module_files() {
    let dir = temp_dir("roundtrip");
    std::fs::write(
        dir.join("shared.brev"),
        "shared_fn(x) = x + 1.\nshared_const = 10.\n",
    )
    .expect("shared");
    std::fs::write(
        dir.join("a.brev"),
        "load(\"shared.brev\").\na_fn(x) = shared_fn(x) * 2.\n",
    )
    .expect("a");
    std::fs::write(
        dir.join("b.brev"),
        "load(\"shared.brev\").\nb_fn(x) = shared_fn(x) + 100.\n",
    )
    .expect("b");
    std::fs::write(
        dir.join("main.brev"),
        "caps(:fs).\nload(\"a.brev\").\nload(\"b.brev\").\nprintln(\"a:\", a_fn(5)).\nprintln(\"b:\", b_fn(5)).\nprintln(\"c:\", shared_const).\n",
    )
    .expect("main");

    let (rc, vm_out, err) = run(&dir, &["run", "main.brev"], false);
    assert_eq!(rc, 0, "stdout={vm_out}\nstderr={err}");
    let (rc, tree_out, err) = run(&dir, &["run", "main.brev"], true);
    assert_eq!(rc, 0, "stdout={tree_out}\nstderr={err}");
    assert_eq!(vm_out, tree_out, "VM and tree differ on unpacked program");

    let (rc, pack_out, err) = run(&dir, &["pack", "main.brev", "-o", "packed.brev"], false);
    assert_eq!(rc, 0, "stdout={pack_out}\nstderr={err}");
    assert!(pack_out.contains("packed packed.brev"), "stdout={pack_out}");
    assert!(pack_out.contains("no load(...) left"), "stdout={pack_out}");
    let packed = std::fs::read_to_string(dir.join("packed.brev")).expect("packed file");
    assert!(!packed.contains("load("), "packed still has load: {packed}");
    assert_eq!(
        packed.matches("shared_fn(x) =").count(),
        1,
        "shared module not deduped: {packed}"
    );

    // Remove every module: the packed file must not need them.
    for name in ["shared.brev", "a.brev", "b.brev", "main.brev"] {
        std::fs::remove_file(dir.join(name)).expect("remove module");
    }
    let (rc, packed_vm, err) = run(&dir, &["run", "packed.brev"], false);
    assert_eq!(rc, 0, "stdout={packed_vm}\nstderr={err}");
    let (rc, packed_tree, err) = run(&dir, &["run", "packed.brev"], true);
    assert_eq!(rc, 0, "stdout={packed_tree}\nstderr={err}");
    assert_eq!(vm_out, packed_vm, "packed VM output differs");
    assert_eq!(vm_out, packed_tree, "packed tree output differs");
    assert_eq!(
        packed_vm, "a: 12\nb: 106\nc: 10\n",
        "unexpected output: {packed_vm}"
    );
}

#[test]
fn pack_reports_cycle_missing_module_and_no_args() {
    let dir = temp_dir("errors");
    std::fs::write(dir.join("a.brev"), "load(\"b.brev\").\na_fn(x) = x.\n").expect("a");
    std::fs::write(dir.join("b.brev"), "load(\"a.brev\").\nb_fn(x) = x.\n").expect("b");
    let (rc, _out, err) = run(&dir, &["pack", "a.brev", "-o", "out.brev"], false);
    assert_eq!(rc, 1, "stderr={err}");
    assert!(err.contains("E-PACK"), "stderr={err}");
    assert!(err.contains("cycle in load()"), "stderr={err}");
    assert!(err.contains("a.brev"), "stderr={err}");
    assert!(err.contains("b.brev"), "stderr={err}");
    assert!(!dir.join("out.brev").exists(), "cycle still wrote output");

    std::fs::write(dir.join("main.brev"), "load(\"nope.brev\").\n").expect("main");
    let (rc, _out, err) = run(&dir, &["pack", "main.brev", "-o", "out.brev"], false);
    assert_eq!(rc, 1, "stderr={err}");
    assert!(err.contains("E-PACK"), "stderr={err}");
    assert!(err.contains("cannot load module"), "stderr={err}");
    assert!(err.contains("nope.brev"), "stderr={err}");

    std::fs::write(dir.join("noload.brev"), "load().\n").expect("noload");
    let (rc, _out, err) = run(&dir, &["pack", "noload.brev"], false);
    assert_eq!(rc, 1, "stderr={err}");
    assert!(err.contains("E-PACK"), "stderr={err}");
    assert!(err.contains("load"), "stderr={err}");
    assert!(err.contains("expects 1 argument"), "stderr={err}");

    let (rc, _out, err) = run(&dir, &["pack"], false);
    assert_eq!(rc, 2, "stderr={err}");
    assert!(err.contains("pack: missing <ENTRY.brev>"), "stderr={err}");
}
