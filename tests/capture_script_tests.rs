//! Tests for `scripts/capture.sh`, the helper that saves a command's stdout and
//! stderr to temp files when the Bash tool can't redirect stderr.
//!
//! Several sessions run it at once in the same `$TMPDIR`, so its output files
//! must get unique names, created fresh: never a name another process can
//! predict and plant a file or symlink at.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CAPTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/capture.sh");

/// The path capture.sh reports for a stream it kept, from its
/// `STDOUT: <path> (<n> lines)` line.
fn reported_path(output: &Output, stream: &str) -> PathBuf {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let prefix = format!("{stream}: ");
    let line = stdout
        .lines()
        .find(|l| l.starts_with(&prefix))
        .unwrap_or_else(|| panic!("no `{prefix}<path>` line in capture.sh output:\n{stdout}"));
    let rest = &line[prefix.len()..];
    PathBuf::from(&rest[..rest.rfind(" (").expect("`(<n> lines)` suffix")])
}

/// Run `script` under bash with `TMPDIR` set to `tmp`.
fn bash(script: &str, tmp: &Path, extra_path: Option<&Path>) -> Output {
    let mut cmd = Command::new("bash");
    cmd.args(["-c", script])
        .env("TMPDIR", tmp)
        .env("CAPTURE", CAPTURE);
    if let Some(dir) = extra_path {
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
        cmd.env("PATH", path);
    }
    cmd.output().expect("run bash")
}

/// The old script named its files `stdout_<date +%Y%m%d_%H%M%S>_$$.txt`. A
/// process that knows the time and the PID (or shares a PID namespace layout,
/// as sandboxed sessions do) can plant a symlink there, and capture.sh then
/// wrote through it. Here a fake `date` pins the timestamp and the wrapper
/// shell `exec`s capture.sh so `$$` is known before it runs.
#[test]
fn capture_does_not_write_through_a_file_planted_at_a_predictable_name() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let fake_date = bin.join("date");
    fs::write(&fake_date, "#!/bin/sh\necho 20000101_000000\n").unwrap();
    fs::set_permissions(&fake_date, fs::Permissions::from_mode(0o755)).unwrap();

    let victim = tmp.path().join("victim.txt");
    fs::write(&victim, "precious\n").unwrap();

    let out_dir = tmp.path().join("out");
    fs::create_dir(&out_dir).unwrap();
    let script = format!(
        r#"for s in stdout stderr; do ln -s "{victim}" "$TMPDIR/${{s}}_20000101_000000_$$.txt"; done
exec "$CAPTURE" seq 1 30"#,
        victim = victim.display()
    );
    let output = bash(&script, &out_dir, Some(&bin));
    assert!(output.status.success(), "capture.sh failed: {output:?}");

    assert_eq!(fs::read_to_string(&victim).unwrap(), "precious\n");
    let kept = reported_path(&output, "STDOUT");
    assert!(
        !fs::symlink_metadata(&kept)
            .unwrap()
            .file_type()
            .is_symlink(),
        "{} is a planted symlink",
        kept.display()
    );
    let expected: String = (1..=30).map(|n| format!("{n}\n")).collect();
    assert_eq!(fs::read_to_string(&kept).unwrap(), expected);
}

/// Two captures started together in one `$TMPDIR` each keep their own output.
#[test]
fn concurrent_captures_keep_separate_outputs() {
    let tmp = tempfile::tempdir().unwrap();
    let script = r#""$CAPTURE" seq 100 130 > "$TMPDIR/../a.log" &
"$CAPTURE" seq 200 230 > "$TMPDIR/../b.log" &
wait"#;
    let out_dir = tmp.path().join("out");
    fs::create_dir(&out_dir).unwrap();
    let output = bash(script, &out_dir, None);
    assert!(output.status.success(), "{output:?}");

    let mut paths = Vec::new();
    for (log, first) in [("a.log", 100), ("b.log", 200)] {
        let log_text = fs::read_to_string(tmp.path().join(log)).unwrap();
        let fake = Output {
            status: output.status,
            stdout: log_text.into_bytes(),
            stderr: Vec::new(),
        };
        let kept = reported_path(&fake, "STDOUT");
        let expected: String = (first..=first + 30).map(|n| format!("{n}\n")).collect();
        assert_eq!(fs::read_to_string(&kept).unwrap(), expected);
        paths.push(kept);
    }
    assert_ne!(paths[0], paths[1]);
}
