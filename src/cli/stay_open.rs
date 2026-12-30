//! The `-stay_open True -@ -` REPL used by exiftool-vendored.js.
//!
//! Protocol contract (verified against the consumer, 2026-08-30):
//!
//! - Spawn: `exif-oxide -stay_open True -@ -`, no shell
//!   (../exiftool-vendored.js/src/DefaultExiftoolArgs.ts:2, ExifTool.ts:284-291).
//! - Commands arrive as newline-separated argfile lines ending in
//!   `-execute[N]` (ExifToolTask.ts:30-33); the answer is task output followed
//!   by `{ready<N>}\n` on stdout, with stderr flushed FIRST
//!   (exiftool:429-442, esp. :435-439 - exiftool-vendored sets
//!   `streamFlushMillis` citing those lines).
//! - Zero stray output: any non-blank stdout/stderr while NO task is pending
//!   kills the child process (batch-cluster StreamHandler.ts:75-81, :95-100),
//!   so this module never writes outside a command's execution window.
//! - Exit: `-stay_open\nFalse\n` then stdin end
//!   (batch-cluster ProcessTerminator.ts:133-146); NO ready token afterwards
//!   (exiftool:1268-1293 just closes the argfile).

use std::io::{BufRead, Write};
use std::path::Path;

use crate::cli::argfile::{ArgfileEvent, CommandReader};
use crate::cli::options::parse_command;
use crate::cli::route::{
    answer_unsupported, answer_with_engine, goes_to_engine, loads_module, MODULE_LOADED_CAUSE,
};
use crate::formats::extract_metadata;
use crate::types::{ExifData, FilterOptions};

/// The stay_open invocation, split the way ExifTool splits argv around the
/// `-@ -` option.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StayOpenInvocation {
    /// argv arguments BEFORE `-@ -` (minus the `-stay_open True` pair): they
    /// join the first command read from stdin, because ExifTool leaves them
    /// in @ARGV/@nextPass when the argfile opens. Probed (vendored 13.59):
    /// `exiftool -ver -stay_open True -@ -` + stdin `-execute\n` =>
    /// `13.59\n{ready}\n`.
    pub seed_args: Vec<Vec<u8>>,
    /// argv arguments AFTER `-@ -`: ExifTool moves them to @moreArgs
    /// (exiftool:829) and processes them only when the argfile closes via
    /// `-stay_open False` (exiftool:1283-1285) - with stayOpen back at 0, so
    /// their commands print NO ready tokens (the ready print at :429-442 is
    /// gated on `$stayOpen >= 2`). Probed:
    /// `exiftool -stay_open True -@ - -ver -execute3 -echo2 boo` emits
    /// nothing until False arrives, then `13.59\n` on stdout and `boo` on
    /// stderr, no `{ready3}`. Running them eagerly instead would emit output
    /// while the consumer has no task pending - fatal
    /// (batch-cluster StreamHandler.ts:75-81; Codex review R581-A).
    pub deferred_args: Vec<Vec<u8>>,
}

/// State one `-stay_open` process carries from command to command.
#[derive(Debug, Default)]
struct Session {
    /// A command loaded an ExifTool module ([`loads_module`]), so Perl's
    /// later answers in this session differ from a fresh process's.
    module_loaded: bool,
}

/// Detect the supported stay_open invocation in raw argv (without argv[0]).
///
/// Returns `Some` when argv contains `-stay_open True|1` followed (not
/// necessarily adjacently) by `-@ -`, with the remaining argv partitioned
/// per [`StayOpenInvocation`].
///
/// `-stay_open` matches case-insensitively (ExifTool lower-cases option
/// names, exiftool:696); the `-@ -` pair is exact. Other `-@` forms (a real
/// argfile path, or `-@ -` without stay_open) fall through to classic mode,
/// where the parser rejects them loudly.
pub fn detect_stay_open(args: &[Vec<u8>]) -> Option<StayOpenInvocation> {
    let mut stay_open_at = None;
    let mut argfile_at = None;
    let mut i = 0;
    while i + 1 < args.len() {
        if stay_open_at.is_none()
            && args[i].eq_ignore_ascii_case(b"-stay_open")
            && (args[i + 1].eq_ignore_ascii_case(b"true") || args[i + 1] == b"1")
        {
            stay_open_at = Some(i);
            i += 2;
            continue;
        }
        if stay_open_at.is_some() && argfile_at.is_none() && args[i] == b"-@" && args[i + 1] == b"-"
        {
            argfile_at = Some(i);
            i += 2;
            continue;
        }
        i += 1;
    }
    let (s, a) = (stay_open_at?, argfile_at?);
    let mut invocation = StayOpenInvocation::default();
    for (idx, arg) in args.iter().enumerate() {
        if idx == s || idx == s + 1 || idx == a || idx == a + 1 {
            continue;
        }
        if idx < a {
            invocation.seed_args.push(arg.clone());
        } else {
            invocation.deferred_args.push(arg.clone());
        }
    }
    Some(invocation)
}

/// Run the REPL over the given streams until `-stay_open False` or EOF.
/// Returns the process exit code (always 0: EOF is a clean shutdown by
/// design - documented divergence from ExifTool's busy-poll loop,
/// exiftool:4975-4979).
pub fn run<R: BufRead, W: Write, E: Write>(
    input: R,
    mut out: W,
    mut err: E,
    invocation: StayOpenInvocation,
) -> i32 {
    let mut reader = CommandReader::new(input);
    reader.seed_args(invocation.seed_args);
    let mut session = Session::default();
    loop {
        match reader.next_event() {
            ArgfileEvent::Command(cmd) => {
                run_command_guarded(&cmd.args, &mut session, &mut out, &mut err);
                // stderr is flushed BEFORE the ready token so the consumer
                // has every diagnostic when it resolves the task
                // (exiftool:429-442; exiftool-vendored streamFlushMillis).
                let _ = err.flush();
                if writeln!(out, "{{ready{}}}", cmd.execute_id).is_err() || out.flush().is_err() {
                    // stdout is gone: the consumer died. Nothing sensible
                    // remains to serve; exit quietly.
                    return 0;
                }
            }
            ArgfileEvent::Exit => {
                // ExifTool processes @moreArgs only on this path (the
                // argfile closed cleanly, exiftool:1283-1285); on EOF it
                // spins forever and never reaches them, so the Eof arm below
                // doesn't run them either.
                run_deferred_args(invocation.deferred_args, &mut session, &mut out, &mut err);
                let _ = err.flush();
                let _ = out.flush();
                return 0;
            }
            ArgfileEvent::Eof => {
                let _ = err.flush();
                let _ = out.flush();
                return 0;
            }
        }
    }
}

/// Execute one command with panic containment.
///
/// ExifTool "NEVER say die" (exiftool:348): a panic in one command must not
/// take down the process pool. The panic surfaces as a task error on stderr
/// (a task IS pending right now) and the caller's framing still happens.
/// Requires panic=unwind; the release profile is set accordingly.
fn run_command_guarded(
    args: &[Vec<u8>],
    session: &mut Session,
    out: &mut impl Write,
    err: &mut impl Write,
) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute_command(args, session, out, err)
    }));
    if let Err(payload) = outcome {
        let _ = writeln!(err, "Error: internal error: {}", describe_panic(&payload));
    }
}

/// Process argv arguments that came after `-@ -` once the argfile has
/// closed, the way ExifTool drains @moreArgs: commands split at
/// `-execute[N]` run WITHOUT ready tokens (stayOpen is 0 by now), and a
/// trailing partial command also runs, like a normal CLI invocation
/// (probed - see [`StayOpenInvocation::deferred_args`]).
fn run_deferred_args(
    args: Vec<Vec<u8>>,
    session: &mut Session,
    out: &mut impl Write,
    err: &mut impl Write,
) {
    if args.is_empty() {
        return;
    }
    // Reuse the ReadStayOpen splitting state machine on an empty stream.
    let mut splitter = CommandReader::new(std::io::empty());
    splitter.seed_args(args);
    let (events, trailing) = splitter.drain();
    for event in events {
        match event {
            ArgfileEvent::Command(cmd) => run_command_guarded(&cmd.args, session, out, err),
            // A -stay_open pair among the deferred args: ExifTool would warn
            // "-stay_open wasn't active" (exiftool:1288); we stop quietly.
            ArgfileEvent::Exit => return,
            ArgfileEvent::Eof => {}
        }
    }
    if !trailing.is_empty() {
        run_command_guarded(&trailing, session, out, err);
    }
}

/// Render a caught panic payload for the task-error line.
fn describe_panic(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(s) = payload.downcast_ref::<&str>() {
        s
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s
    } else {
        "unknown panic"
    }
}

/// Parse and run one command, writing its stdout/stderr. Never panics out
/// and never exits: a bad command becomes stderr lines (surfaced as the task
/// error by the consumer) followed by the caller's ready token.
fn execute_command(
    args: &[Vec<u8>],
    session: &mut Session,
    out: &mut impl Write,
    err: &mut impl Write,
) {
    // Test-only crash injection so the panic-containment contract stays
    // covered end-to-end (tests/stay_open_protocol.rs); CI always enables
    // test-helpers, release builds never do.
    #[cfg(feature = "test-helpers")]
    if let Some(trigger) = std::env::var_os("EXIF_OXIDE_TEST_PANIC") {
        if args.iter().any(|a| a == trigger.as_encoded_bytes()) {
            panic!("test-injected panic (EXIF_OXIDE_TEST_PANIC)");
        }
    }

    if goes_to_engine(args) {
        // A module loaded by an earlier command (which the engine can't
        // have answered) changes this command's output in Perl's session.
        if session.module_loaded {
            answer_unsupported(MODULE_LOADED_CAUSE, out, err);
        } else {
            answer_with_engine(args, out, err);
        }
        session.module_loaded |= loads_module(args);
        return;
    }

    // The frozen engine takes text, so it looks for a file name that isn't
    // UTF-8 under another name and doesn't find it.
    let args: Vec<_> = args.iter().map(|a| String::from_utf8_lossy(a)).collect();
    let parsed = parse_command(&args);

    // -echo/-echo2 print before any other output (exiftool:1016-1028).
    for line in &parsed.echo_stdout {
        let _ = writeln!(out, "{line}");
    }
    for line in &parsed.echo_stderr {
        let _ = writeln!(err, "{line}");
    }

    // A bad command aborts without output, like ExifTool's $badCmd
    // (exiftool:632, :688); the error text reaches the consumer because a
    // task is pending right now.
    if !parsed.errors.is_empty() {
        for e in &parsed.errors {
            let _ = writeln!(err, "{e}");
        }
        return;
    }

    if parsed.print_version {
        let _ = writeln!(out, "{}", crate::EXIFTOOL_VERSION);
    }

    // An empty or -ver-only command produces no further output - and no
    // "No files specified" complaint (`-execute` sets $helped, exiftool:633).
    if parsed.files.is_empty() {
        return;
    }

    let entries = collect_entries(&parsed.files, &parsed.filter, false, err);
    if !entries.is_empty() {
        match serde_json::to_string_pretty(&entries) {
            Ok(json) => {
                let _ = writeln!(out, "{json}");
            }
            Err(e) => {
                // Should be unreachable (ExifData always serializes); if it
                // happens, surface it as a task error instead of dying.
                let _ = writeln!(err, "Error: failed to serialize JSON - {e}");
            }
        }
    }
}

/// Process one command's files into JSON-ready entries, writing the
/// ExifTool-style stderr line for missing files. Shared by classic argv mode
/// (`main.rs::process_files`) and the stay_open REPL.
///
/// - Missing file: `Error: File not found - $file` on `err`, NO entry
///   (exiftool:2312-2318).
/// - Existing but unparseable: an entry whose error serializes as the
///   `ExifTool:Error` key (probed against vendored ExifTool 13.59).
pub fn collect_entries(
    files: &[String],
    filter: &FilterOptions,
    show_missing: bool,
    err: &mut impl Write,
) -> Vec<ExifData> {
    let mut results = Vec::new();
    for file in files {
        let path = Path::new(file);
        if !path.exists() {
            let _ = writeln!(err, "Error: File not found - {file}");
            continue;
        }
        match extract_metadata(path, show_missing, false, Some(filter.clone())) {
            Ok(metadata) => results.push(metadata),
            Err(e) => {
                tracing::error!("Failed to process {file}: {e}");
                // prepare_for_serialization below filters ExifToolVersion and
                // Error by the tag request, as for any other ExifTool tag.
                let mut entry = ExifData::new(file.clone(), crate::EXIFTOOL_VERSION.to_string());
                entry.errors.push(format!("Error processing file: {e}"));
                results.push(entry);
            }
        }
    }
    // The ordered request list decides which tags print their ValueConv
    // value, and the filter decides whether ExifTool:Error/Warning appear.
    for result in &mut results {
        result.prepare_for_serialization(Some(filter));
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(args: &[&str]) -> Vec<Vec<u8>> {
        args.iter().map(|a| a.as_bytes().to_vec()).collect()
    }

    #[test]
    fn test_detect_stay_open_consumer_spawn() {
        let args = bytes(&["-stay_open", "True", "-@", "-"]);
        assert_eq!(detect_stay_open(&args), Some(StayOpenInvocation::default()));
    }

    #[test]
    fn test_detect_stay_open_case_and_one() {
        let args = bytes(&["-STAY_OPEN", "1", "-@", "-"]);
        assert_eq!(detect_stay_open(&args), Some(StayOpenInvocation::default()));
    }

    #[test]
    fn test_detect_stay_open_keeps_leftover_args() {
        let args = bytes(&["-ver", "-stay_open", "True", "-@", "-"]);
        assert_eq!(
            detect_stay_open(&args),
            Some(StayOpenInvocation {
                seed_args: bytes(&["-ver"]),
                deferred_args: vec![],
            })
        );
    }

    #[test]
    fn test_detect_stay_open_requires_both_pairs_in_order() {
        for argv in [
            vec!["-stay_open", "True"],               // no argfile
            vec!["-@", "-"],                          // no stay_open
            vec!["-@", "-", "-stay_open", "True"],    // wrong order: batch argfile mode
            vec!["-stay_open", "False", "-@", "-"],   // not opening
            vec!["-stay_open", "True", "-@", "args"], // real argfile, unsupported
        ] {
            let args = bytes(&argv);
            assert_eq!(detect_stay_open(&args), None, "argv: {argv:?}");
        }
    }

    /// Full in-process session: byte-exact stdout, silent stderr.
    #[test]
    fn test_run_session_byte_exact() {
        let input = b"-ver\n-execute\n-ver\n-execute42\n-stay_open\nFalse\n".to_vec();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(
            std::io::Cursor::new(input),
            &mut out,
            &mut err,
            StayOpenInvocation::default(),
        );
        assert_eq!(code, 0);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!(
                "{v}\n{{ready}}\n{v}\n{{ready42}}\n",
                v = crate::EXIFTOOL_VERSION
            )
        );
        assert_eq!(err, b"", "stderr must be untouched");
    }

    /// EOF without the exit handshake: clean exit 0, nothing extra written.
    #[test]
    fn test_run_eof_clean() {
        let input = b"-ver\n-execute\n".to_vec();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(
            std::io::Cursor::new(input),
            &mut out,
            &mut err,
            StayOpenInvocation::default(),
        );
        assert_eq!(code, 0);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{}\n{{ready}}\n", crate::EXIFTOOL_VERSION)
        );
        assert_eq!(err, b"");
    }

    /// Unknown options become task-scoped stderr, the ready token still
    /// arrives, and the session keeps serving.
    #[test]
    fn test_run_bad_command_keeps_session() {
        let input = b"-zz\n-execute1\n-ver\n-execute2\n".to_vec();
        let mut out = Vec::new();
        let mut err = Vec::new();
        run(
            std::io::Cursor::new(input),
            &mut out,
            &mut err,
            StayOpenInvocation::default(),
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{{ready1}}\n{}\n{{ready2}}\n", crate::EXIFTOOL_VERSION)
        );
        assert_eq!(String::from_utf8(err).unwrap(), "Unknown option -zz\n");
    }

    /// Missing files: stderr line while the task is pending, no JSON.
    #[test]
    fn test_run_missing_file() {
        let input = b"-json\n-all\n/nonexistent-dir/missing.jpg\n-execute3\n".to_vec();
        let mut out = Vec::new();
        let mut err = Vec::new();
        run(
            std::io::Cursor::new(input),
            &mut out,
            &mut err,
            StayOpenInvocation::default(),
        );
        assert_eq!(String::from_utf8(out).unwrap(), "{ready3}\n");
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "Error: File not found - /nonexistent-dir/missing.jpg\n"
        );
    }
}
