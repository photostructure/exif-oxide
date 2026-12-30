//! Plays the router that answers a command from exif-oxide when it can and
//! from Perl ExifTool when it can't (PhotoStructure's ReadBackend router,
//! cutover milestone M7; rebuild TPP Design item 6 and milestone 1 item 6).
//!
//! The router sends a command to exif-oxide. When exif-oxide answers with
//! the typed Unsupported response, the router replays the whole command on
//! the vendored ExifTool and publishes only Perl's answer. Every test
//! compares the router's final stdout, stderr, exit status and `{readyN}`
//! framing with the vendored ExifTool answering alone.
//!
//! The Unsupported response for one command is exactly
//! [`UNSUPPORTED_STDOUT`] on stdout (before `{readyN}` in stay_open mode),
//! one `Error: Unsupported: <cause>` line on stderr, and, in classic mode,
//! exit status [`UNSUPPORTED_EXIT_STATUS`].
//!
//! The router keeps exif-oxide's stderr only for commands it answered
//! natively. In the sessions here that need a replay, those commands write
//! no stderr, so the router's stderr is Perl's replay stderr.

#![cfg(feature = "integration-tests")]

use exif_oxide::cli::{UNSUPPORTED_EXIT_STATUS, UNSUPPORTED_STDERR_PREFIX, UNSUPPORTED_STDOUT};
use exif_oxide::compat::VENDORED_EXIFTOOL;
use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const EXIF_OXIDE: &str = env!("CARGO_BIN_EXE_exif-oxide");

/// One program's answer to a whole classic invocation or stay_open session.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    status: Option<i32>,
}

/// The router's answer and how many commands it replayed on Perl.
struct Routed {
    answer: Answer,
    replays: usize,
}

/// A HOME with no `.ExifTool_config`, used by both programs, so neither
/// answer depends on the developer's home directory.
struct Env {
    home: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        // ExifTool falls back to `.ExifTool_config` in the script's own
        // directory when HOME has none (ExifTool.pm, the config loader after
        // `# Load .ExifTool_config file from user's home directory`). The new
        // engine has no script directory, so a router must not answer
        // natively when its replay target has one.
        let script_dir = Path::new(VENDORED_EXIFTOOL).parent().unwrap();
        assert!(
            !script_dir.join(".ExifTool_config").exists(),
            "the vendored ExifTool has a script-directory .ExifTool_config; native answers would differ from it"
        );
        Self {
            home: tempfile::tempdir().expect("temp HOME"),
        }
    }

    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        if program == EXIF_OXIDE {
            cmd.env("EXIF_OXIDE_TEST_NEW_ENGINE", "1");
        }
        cmd.env("HOME", self.home.path())
            .env_remove("EXIFTOOL_HOME")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    fn missing_path(&self) -> String {
        self.home
            .path()
            .join("missing.jpg")
            .to_str()
            .unwrap()
            .to_string()
    }

    /// Run `program argv` and collect everything it wrote.
    fn classic(&self, program: &str, argv: &[impl AsRef<OsStr>]) -> Answer {
        let out = self
            .command(program)
            .args(argv)
            .stdin(Stdio::null())
            .output()
            .unwrap_or_else(|e| panic!("run {program}: {e}"));
        Answer {
            stdout: out.stdout,
            stderr: out.stderr,
            status: out.status.code(),
        }
    }

    /// Send each command (terminated by `-execute<N>`, N counting from 1)
    /// to `program -stay_open True -@ -`, then `-stay_open False`, and
    /// collect everything it wrote.
    fn stay_open(&self, program: &str, commands: &[(usize, &[impl AsRef<OsStr>])]) -> Answer {
        let mut child = self
            .command(program)
            .args(["-stay_open", "True", "-@", "-"])
            .spawn()
            .unwrap_or_else(|e| panic!("spawn {program}: {e}"));
        let mut input = Vec::new();
        for (id, args) in commands {
            for arg in args.iter() {
                input.extend_from_slice(arg.as_ref().as_encoded_bytes());
                input.push(b'\n');
            }
            input.extend_from_slice(format!("-execute{id}\n").as_bytes());
        }
        input.extend_from_slice(b"-stay_open\nFalse\n");
        // The input is a few hundred bytes, so it fits in the pipe before
        // the child writes anything.
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(&input).expect("write stdin");
        drop(stdin);
        let out = child.wait_with_output().expect("wait");
        Answer {
            stdout: out.stdout,
            stderr: out.stderr,
            status: out.status.code(),
        }
    }
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// The router in classic mode: one exif-oxide run, and one Perl run with
/// the same argv when exif-oxide answers Unsupported.
fn route_classic(env: &Env, argv: &[String]) -> Routed {
    let native = env.classic(EXIF_OXIDE, argv);
    if native.stdout != UNSUPPORTED_STDOUT.as_bytes() {
        return Routed {
            answer: native,
            replays: 0,
        };
    }
    assert_eq!(native.status, Some(UNSUPPORTED_EXIT_STATUS));
    assert_unsupported_stderr(&native.stderr, 1);
    Routed {
        answer: env.classic(VENDORED_EXIFTOOL, argv),
        replays: 1,
    }
}

/// The router in stay_open mode: every command goes to one exif-oxide
/// session; its stdout is split at each `{readyN}` line the way
/// batch-cluster splits it (Task.ts matches `{ready<N>}`), and the commands
/// answered Unsupported go, in order, to one Perl session. The published
/// stdout is each command's answer from whichever program answered it.
fn route_stay_open(env: &Env, commands: &[Vec<String>]) -> Routed {
    let numbered: Vec<(usize, &[String])> = commands
        .iter()
        .enumerate()
        .map(|(i, c)| (i + 1, c.as_slice()))
        .collect();
    let native = env.stay_open(EXIF_OXIDE, &numbered);
    assert_eq!(native.status, Some(0), "exif-oxide session exit status");
    let ids: Vec<usize> = numbered.iter().map(|(id, _)| *id).collect();
    let native_parts = split_at_ready(&native.stdout, &ids);

    let unsupported: Vec<(usize, &[String])> = numbered
        .iter()
        .zip(&native_parts)
        .filter(|(_, part)| is_unsupported_part(part))
        .map(|(cmd, _)| *cmd)
        .collect();
    if !unsupported.is_empty() {
        assert_unsupported_stderr(&native.stderr, unsupported.len());
    }

    let replayed = if unsupported.is_empty() {
        None
    } else {
        Some(env.stay_open(VENDORED_EXIFTOOL, &unsupported))
    };
    let mut replayed_parts = replayed
        .as_ref()
        .map(|r| {
            let ids: Vec<usize> = unsupported.iter().map(|(id, _)| *id).collect();
            split_at_ready(&r.stdout, &ids)
        })
        .unwrap_or_default()
        .into_iter();

    let mut stdout = Vec::new();
    for part in &native_parts {
        if is_unsupported_part(part) {
            stdout.extend_from_slice(&replayed_parts.next().unwrap());
        } else {
            assert!(
                !contains(part, UNSUPPORTED_STDOUT.as_bytes()),
                "a native answer must not carry the Unsupported token: {}",
                String::from_utf8_lossy(part)
            );
            stdout.extend_from_slice(part);
        }
    }
    let (stderr, status) = match replayed {
        Some(r) => (r.stderr, r.status),
        None => (native.stderr, native.status),
    };
    Routed {
        answer: Answer {
            stdout,
            stderr,
            status,
        },
        replays: unsupported.len(),
    }
}

/// Split a session's stdout into each command's output, each ending with
/// its `{readyN}\n` line, for the commands numbered `ids` in order.
/// Trailing bytes after the last ready line fail the test.
fn split_at_ready(stdout: &[u8], ids: &[usize]) -> Vec<Vec<u8>> {
    let mut parts = Vec::new();
    let mut rest = stdout;
    for id in ids {
        let token = format!("{{ready{id}}}\n");
        let end = find(rest, token.as_bytes()).unwrap_or_else(|| {
            panic!(
                "no {token:?} in stdout {:?}",
                String::from_utf8_lossy(stdout)
            )
        }) + token.len();
        parts.push(rest[..end].to_vec());
        rest = &rest[end..];
    }
    assert!(
        rest.is_empty(),
        "stdout after the last ready token: {:?}",
        String::from_utf8_lossy(rest)
    );
    parts
}

/// A command's stdout is the Unsupported response only when it is exactly
/// the token line followed by the ready line: nothing native came first.
fn is_unsupported_part(part: &[u8]) -> bool {
    match part.strip_prefix(UNSUPPORTED_STDOUT.as_bytes()) {
        // `part` ends with its ready line, so one newline means nothing else.
        Some(rest) => {
            rest.starts_with(b"{ready") && rest.iter().filter(|&&b| b == b'\n').count() == 1
        }
        None => false,
    }
}

fn assert_unsupported_stderr(stderr: &[u8], count: usize) {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), count, "exif-oxide stderr: {text:?}");
    for line in lines {
        assert!(
            line.starts_with(UNSUPPORTED_STDERR_PREFIX),
            "exif-oxide stderr line: {line:?}"
        );
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    find(haystack, needle).is_some()
}

fn vendored_image(name: &str) -> String {
    let path: PathBuf = Path::new(VENDORED_EXIFTOOL)
        .parent()
        .unwrap()
        .join("t/images")
        .join(name);
    // Each test reads the fixture in two runs and compares FileAccessDate.
    // Under relatime a read moves the access time when the old one is a day
    // old or no newer than mtime/ctime; reading it once here leaves an access
    // time neither rule moves, so both runs report the same value.
    std::fs::read(&path).unwrap_or_else(|e| panic!("missing fixture {}: {e}", path.display()));
    path.to_str().unwrap().to_string()
}

fn assert_same(routed: &Answer, perl: &Answer) {
    for (what, routed, perl) in [
        ("stdout", &routed.stdout, &perl.stdout),
        ("stderr", &routed.stderr, &perl.stderr),
    ] {
        assert!(
            routed == perl,
            "{what}\nrouted: {}\n  perl: {}",
            routed.escape_ascii(),
            perl.escape_ascii()
        );
    }
    assert_eq!(routed.status, perl.status, "exit status");
}

/// `-lang` is an option the engine doesn't implement, so a command that
/// would otherwise be the literal breadth argv on one Canon JPEG is answered
/// Unsupported and replayed once.
#[test]
fn forced_unsupported_single_file_replays_once() {
    let env = Env::new();
    let argv = args(&[
        "-j",
        "-struct",
        "-G",
        "-all",
        "-lang",
        "de",
        &vendored_image("Canon.jpg"),
    ]);

    let routed = route_classic(&env, &argv);
    assert_eq!(routed.replays, 1);
    assert_same(&routed.answer, &env.classic(VENDORED_EXIFTOOL, &argv));

    let commands = vec![argv];
    let routed = route_stay_open(&env, &commands);
    assert_eq!(routed.replays, 1);
    let numbered: Vec<(usize, &[String])> = vec![(1, commands[0].as_slice())];
    assert_same(&routed.answer, &env.stay_open(VENDORED_EXIFTOOL, &numbered));
}

/// The mixed command from milestone 1 item 6: a Canon JPEG, a missing path
/// and a file the engine can't read (a PDF; the milestone's CR3 is native
/// now), in both file orders. Classic mode: one replay, and stdout,
/// stderr and exit status equal Perl's. Stay_open: the mixed command and
/// the `-ver` command after it, one replay in total, and the whole session
/// (framing included) equals Perl's.
#[test]
fn mixed_command_replays_once_in_both_orders() {
    let env = Env::new();
    let jpeg = vendored_image("Canon.jpg");
    let pdf = vendored_image("PDF.pdf");
    let missing = env.missing_path();

    for files in [[&jpeg, &missing, &pdf], [&pdf, &missing, &jpeg]] {
        let mut argv = args(&["-j", "-struct", "-G", "-all"]);
        argv.extend(files.iter().map(|f| f.to_string()));

        let routed = route_classic(&env, &argv);
        assert_eq!(routed.replays, 1, "classic {files:?}");
        let perl = env.classic(VENDORED_EXIFTOOL, &argv);
        assert_same(&routed.answer, &perl);
        assert_eq!(perl.status, Some(1), "a missing file makes Perl exit 1");

        let commands = vec![argv.clone(), args(&["-ver"])];
        let routed = route_stay_open(&env, &commands);
        assert_eq!(routed.replays, 1, "stay_open {files:?}");
        let numbered: Vec<(usize, &[String])> = commands
            .iter()
            .enumerate()
            .map(|(i, c)| (i + 1, c.as_slice()))
            .collect();
        assert_same(&routed.answer, &env.stay_open(VENDORED_EXIFTOOL, &numbered));
    }
}

/// A Canon JPEG, a missing path and a CR3 in one command, which exif-oxide
/// answers itself in both file orders, and the `-ver` command after it.
#[test]
fn mixed_command_is_native_in_both_orders() {
    let env = Env::new();
    let jpeg = vendored_image("Canon.jpg");
    let cr3 = vendored_image("CanonRaw.cr3");
    let missing = env.missing_path();

    for files in [[&jpeg, &missing, &cr3], [&cr3, &missing, &jpeg]] {
        let mut argv = args(&["-j", "-struct", "-G", "-all"]);
        argv.extend(files.iter().map(|f| f.to_string()));

        let routed = route_classic(&env, &argv);
        assert_eq!(routed.replays, 0, "classic {files:?}");
        assert_eq!(routed.answer.status, Some(1), "a file is missing");
        assert_same(&routed.answer, &env.classic(VENDORED_EXIFTOOL, &argv));

        let commands = [argv, args(&["-ver"])];
        let routed = route_stay_open(&env, &commands);
        assert_eq!(routed.replays, 0, "stay_open {files:?}");
        let mut perl = env.stay_open(
            VENDORED_EXIFTOOL,
            &[(1, commands[0].as_slice()), (2, commands[1].as_slice())],
        );
        // an exif-oxide session always exits 0 (`run` in src/cli/stay_open.rs)
        assert_eq!(perl.status, Some(1));
        perl.status = Some(0);
        assert_same(&routed.answer, &perl);
    }
}

/// A file that has none of the requested tags: ExifTool prints the file's
/// warnings on stderr (t/images/IPTC.jpg has one), and so does exif-oxide.
#[test]
fn native_answers_keep_their_stderr() {
    let env = Env::new();
    let command = args(&["-j", "-Nope", &vendored_image("IPTC.jpg")]);

    let routed = route_classic(&env, &command);
    assert_eq!(routed.replays, 0);
    assert!(!routed.answer.stderr.is_empty());
    assert_same(&routed.answer, &env.classic(VENDORED_EXIFTOOL, &command));

    let commands = vec![command.clone(), command];
    let routed = route_stay_open(&env, &commands);
    assert_eq!(routed.replays, 0);
    let numbered: Vec<(usize, &[String])> = commands
        .iter()
        .enumerate()
        .map(|(i, c)| (i + 1, c.as_slice()))
        .collect();
    assert_same(&routed.answer, &env.stay_open(VENDORED_EXIFTOOL, &numbered));
}

/// Binary data in a stay_open session goes to stdout as it is: with no newline
/// before `{readyN}`, and with bytes in it that look like a `{readyN}` line. A
/// command that exif-oxide doesn't answer, between two that it does, adds only
/// the Unsupported response.
#[test]
fn binary_data_in_a_session_is_native() {
    let env = Env::new();
    let comment = b"\xff\xfe{ready1}\n{ready}\n\0{ready2}";
    let jpeg = [
        &b"\xff\xd8\xff\xfe"[..],
        &(comment.len() as u16 + 2).to_be_bytes(),
        comment,
        b"\xff\xda\0\x02\xff\xd9",
    ]
    .concat();
    let ready = env.home.path().join("ready.jpg");
    std::fs::write(&ready, jpeg).expect("write");
    let ready = args(&["-b", "-Comment", ready.to_str().expect("path")]);
    let canon = vendored_image("Canon.jpg");
    let thumbnail = args(&["-b", "-ThumbnailImage", &canon]);
    let unsupported = args(&["-b", "-MakerNotes", &canon]);

    let commands = [(1, &ready[..]), (2, &thumbnail[..]), (3, &ready[..])];
    let native = env.stay_open(EXIF_OXIDE, &commands);
    assert!(contains(&native.stdout, comment));
    assert_same(&native, &env.stay_open(VENDORED_EXIFTOOL, &commands));

    let commands = [(1, &thumbnail[..]), (2, &unsupported[..]), (3, &ready[..])];
    let native = env.stay_open(EXIF_OXIDE, &commands);
    let expected = [
        &env.stay_open(VENDORED_EXIFTOOL, &commands[..1]).stdout[..],
        UNSUPPORTED_STDOUT.as_bytes(),
        b"{ready2}\n",
        &env.stay_open(VENDORED_EXIFTOOL, &commands[2..]).stdout[..],
    ]
    .concat();
    assert!(native.stdout == expected);
    assert_unsupported_stderr(&native.stderr, 1);
}

/// `-x MWG:Description`, which PhotoStructure sends with every read, names an
/// MWG tag without loading the module: ExifTool looks for `mwg:` in the tags
/// it extracts, not in the ones it excludes. exif-oxide answers that command
/// and the read after it natively, and the session equals Perl's.
#[test]
fn excluding_an_mwg_tag_leaves_the_next_read_native() {
    let env = Env::new();
    let canon = vendored_image("Canon.jpg");
    let read = ["-j", "-struct", "-G", "-all", &canon];
    let commands = vec![
        args(&[&["-x", "MWG:Description"][..], &read].concat()),
        args(&read),
    ];
    let routed = route_stay_open(&env, &commands);
    assert_eq!(routed.replays, 0);
    let numbered: Vec<(usize, &[String])> = commands
        .iter()
        .enumerate()
        .map(|(i, c)| (i + 1, c.as_slice()))
        .collect();
    assert_same(&routed.answer, &env.stay_open(VENDORED_EXIFTOOL, &numbered));
}

/// Commands that name files whose names or directories aren't UTF-8: read,
/// missing, and with a warning that names the file. (Linux only: macOS file
/// systems refuse such names, and a Windows name is UTF-16.)
#[cfg(target_os = "linux")]
#[test]
fn names_that_are_not_utf8_read_like_perl() {
    use std::os::unix::ffi::OsStrExt;
    let env = Env::new();
    let dir = env.home.path().join(OsStr::from_bytes(b"d\xe9p\xf4t"));
    std::fs::create_dir(&dir).expect("mkdir");
    let copy = |name: &[u8], from: &str| {
        let path = env.home.path().join(OsStr::from_bytes(name));
        std::fs::copy(vendored_image(from), &path).expect("copy");
        // an access time later than any change to the file, so no read moves it
        let file = std::fs::File::options()
            .append(true)
            .open(&path)
            .expect("open");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        file.set_times(std::fs::FileTimes::new().set_accessed(later))
            .expect("set the access time");
        path.into_os_string()
    };
    let photo = copy(b"caf\xe9 \x85\xa0.jpg", "GPS.jpg");
    let warns = copy(b"d\xe9p\xf4t/\xffphoto.jpg", "IPTC.jpg");
    let missing = dir
        .join(OsStr::from_bytes(b"miss\xe9.jpg"))
        .into_os_string();
    let mut commands = Vec::new();
    for args in [
        &["-j", "-struct", "-G", "-all"][..],
        &["-j"],
        &[],
        &["-s", "-FileName", "-Directory", "-Make"],
        &["-j", "-Nope"],
    ] {
        for files in [
            &[&photo][..],
            &[&warns],
            &[&missing],
            &[&photo, &missing, &warns],
        ] {
            let mut command: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            command.extend(files.iter().map(|f| f.as_os_str()));
            commands.push(command);
        }
    }
    for command in &commands {
        assert_same(
            &env.classic(EXIF_OXIDE, command),
            &env.classic(VENDORED_EXIFTOOL, command),
        );
    }
    let numbered: Vec<_> = commands
        .iter()
        .enumerate()
        .map(|(i, c)| (i + 1, c.as_slice()))
        .collect();
    let mut perl = env.stay_open(VENDORED_EXIFTOOL, &numbered);
    // an exif-oxide session always exits 0 (`run` in src/cli/stay_open.rs)
    assert_eq!(perl.status, Some(1));
    perl.status = Some(0);
    assert_same(&env.stay_open(EXIF_OXIDE, &numbered), &perl);
}

/// Other arguments that aren't UTF-8 are Unsupported: an option's value and a
/// tag, which only ExifTool reads.
#[cfg(target_os = "linux")]
#[test]
fn options_that_are_not_utf8_are_unsupported() {
    use std::os::unix::ffi::OsStrExt;
    let env = Env::new();
    let text = OsStr::from_bytes(b"caf\xe9");
    let tag = OsStr::from_bytes(b"-caf\xe9");
    for command in [&[OsStr::new("-echo"), text][..], &[OsStr::new("-ver"), tag]] {
        let native = env.classic(EXIF_OXIDE, command);
        assert_eq!(native.stdout, UNSUPPORTED_STDOUT.as_bytes());
        assert_eq!(native.status, Some(UNSUPPORTED_EXIT_STATUS));
        let native = env.stay_open(EXIF_OXIDE, &[(1, command)]);
        assert_eq!(
            native.stdout,
            format!("{UNSUPPORTED_STDOUT}{{ready1}}\n").as_bytes()
        );
    }
}

/// The frozen engine, which release builds use, rejects a command line that
/// isn't UTF-8 with an error (clap's) instead of a panic.
#[cfg(target_os = "linux")]
#[test]
fn the_frozen_engine_rejects_names_that_are_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let env = Env::new();
    let out = env
        .command(EXIF_OXIDE)
        .env_remove("EXIF_OXIDE_TEST_NEW_ENGINE")
        .arg(OsStr::from_bytes(b"caf\xe9.jpg"))
        .stdin(Stdio::null())
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("error: invalid UTF-8"), "{stderr}");
    assert_eq!(out.status.code(), Some(2));
}

/// `-use MWG` loads the MWG composites into Perl's session, changing the
/// next command's output (Perl alone: 176 keys for the Canon read after it,
/// 172 without it). The router must replay both commands on one Perl
/// session, so exif-oxide answers both Unsupported.
#[test]
fn module_load_then_read_replays_both() {
    let env = Env::new();
    let commands = vec![
        args(&["-use", "MWG"]),
        args(&["-j", "-struct", "-G", "-all", &vendored_image("Canon.jpg")]),
    ];
    let routed = route_stay_open(&env, &commands);
    assert_eq!(routed.replays, 2);
    let numbered: Vec<(usize, &[String])> = commands
        .iter()
        .enumerate()
        .map(|(i, c)| (i + 1, c.as_slice()))
        .collect();
    assert_same(&routed.answer, &env.stay_open(VENDORED_EXIFTOOL, &numbered));
}

/// The first movie's `udat` atom stops exif-oxide before the user data that
/// makes ExifTool add a tag for `(c)qzz`. ExifTool then prints that tag for a
/// track of the second movie, which exif-oxide can't know, so the router
/// replays both. The read after them doesn't depend on the tag.
#[test]
fn read_that_depends_on_a_replayed_read_is_replayed() {
    let env = Env::new();
    let atom =
        |tag: &[u8], data: &[u8]| [&(data.len() as u32 + 8).to_be_bytes()[..], tag, data].concat();
    let ftyp = atom(b"ftyp", b"mp42\0\0\0\0mp42");
    let user_data = atom(b"udta", &atom(b"\xa9qzz", b"\0\x04\0\0text"));
    let first = [
        ftyp.clone(),
        atom(b"udat", b"$GPRMC"),
        atom(b"moov", &user_data),
    ]
    .concat();
    let second = [ftyp, atom(b"moov", &atom(b"trak", &user_data))].concat();
    let write = |name: &str, data: &[u8]| {
        let path = env.home.path().join(name);
        std::fs::write(&path, data).expect("write");
        // After a read in a later clock tick than the write, relatime leaves
        // the access time alone (see `vendored_image`).
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::read(&path).expect("read");
        path.to_str().unwrap().to_string()
    };
    let commands: Vec<Vec<String>> = [
        write("first.mp4", &first),
        write("second.mp4", &second),
        vendored_image("Canon.jpg"),
    ]
    .iter()
    .map(|file| args(&["-j", "-struct", "-G", "-all", file]))
    .collect();
    let numbered: Vec<(usize, &[String])> = commands
        .iter()
        .enumerate()
        .map(|(i, c)| (i + 1, c.as_slice()))
        .collect();
    let perl = env.stay_open(VENDORED_EXIFTOOL, &numbered);
    assert!(contains(&perl.stdout, b"Track1UserData_qzz"));
    let routed = route_stay_open(&env, &commands);
    assert_eq!(routed.replays, 2);
    assert_same(&routed.answer, &perl);
}
