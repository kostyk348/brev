//! W9: `brev ast` — canonical s-expr AST dump for the selfhost subset.

use std::path::PathBuf;
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_brev")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("brev-ast-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

#[test]
fn ast_prints_canonical_sexpr_for_the_subset() {
    let dir = temp_dir("ok");
    std::fs::write(
        dir.join("a.brev"),
        "fact(n) = 1 when n <= 1.\nx = xs|filter(even?)|map(sq).\n",
    )
    .expect("file");
    let out = Command::new(bin())
        .args(["ast", "a.brev"])
        .current_dir(&dir)
        .output()
        .expect("run brev ast");
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        stdout,
        "(clause fact (n) (<= n 1) 1)\n(bind x (map sq (filter even? xs)))\n"
    );
}

#[test]
fn ast_rejects_files_outside_the_subset_and_missing_argument() {
    let dir = temp_dir("skip");
    std::fs::write(dir.join("m.brev"), "macro m(x) = `(+ ,x ,x).\nm(1).\n").expect("file");
    let out = Command::new(bin())
        .args(["ast", "m.brev"])
        .current_dir(&dir)
        .output()
        .expect("run brev ast");
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("outside AST subset"), "stderr={stderr}");

    let missing = Command::new(bin())
        .args(["ast"])
        .current_dir(&dir)
        .output()
        .expect("run brev ast");
    assert_eq!(missing.status.code(), Some(2));
}
