//! Sends read commands to the new read engine (`exif-oxide-engine`) and
//! answers the commands it can't answer with the typed Unsupported response
//! (rebuild TPP `_todo/20261124-P0-read-engine-rebuild.md`, Design item 6).
//!
//! The engine answers a whole command or none of it, so nothing is written
//! until it returns. A caller that sees the Unsupported response replays the
//! same command on Perl ExifTool and publishes only Perl's answer.

use std::io::Write;

use exif_oxide_engine::json::exiftool_main;
use exif_oxide_engine::perl::PerlError;

/// The whole stdout of a command the engine can't answer. In `-stay_open`
/// mode the `{readyN}` line follows it as usual. This line is the signal a
/// router detects: it travels on the same pipe as `{readyN}`, so it has
/// arrived by the time the ready token has, and no ExifTool `-j` answer is
/// this line. exiftool-vendored's ReadTask discards stdout it can't parse as
/// JSON, so a router reading through it needs ReadTask to recognize this
/// line (rebuild TPP Design item 6).
pub const UNSUPPORTED_STDOUT: &str = "{unsupported}\n";

/// The start of the single stderr line that gives the cause. The `Error: `
/// prefix makes exiftool-vendored's ExifToolTask reject the task with
/// "Unsupported: <cause>" (it turns stderr lines matching /error|warning/i
/// into the error) instead of an empty read.
pub const UNSUPPORTED_STDERR_PREFIX: &str = "Error: Unsupported: ";

/// The classic-mode exit status of a command the engine can't answer.
/// ExifTool documents 0, 1 and 2 (exiftool `=head1 EXIT STATUS`).
pub const UNSUPPORTED_EXIT_STATUS: i32 = 3;

/// Whether the engine answers this command. The CLI answers only commands
/// made of `-ver`, `-echo` and `-echo2` options (an empty command included):
/// they read nothing, change no state a later command sees, and in
/// `-stay_open` mode the CLI's answers match ExifTool's. Every other command
/// goes to the engine, even without a file: `-use MWG` alone loads a module
/// that changes the output of the commands after it.
///
/// Until the maintainer decides when the CLI switches engines, the frozen
/// engine answers every command unless `EXIF_OXIDE_TEST_NEW_ENGINE` is set
/// in a build with the `test-helpers` feature.
pub fn goes_to_engine(args: &[Vec<u8>]) -> bool {
    new_engine_selected() && !only_ver_and_echo(args)
}

/// Every argument is `-ver`, or `-echo`, `-echo0`, `-echo1` or `-echo2`
/// followed by its text (exiftool `/^echo(\d)?$/i`, where 0 means 1). The CLI
/// prints text as UTF-8, so text that isn't UTF-8 doesn't count.
fn only_ver_and_echo(args: &[Vec<u8>]) -> bool {
    let mut i = 0;
    while i < args.len() {
        match args[i].to_ascii_lowercase().as_slice() {
            b"-ver" => i += 1,
            b"-echo" | b"-echo0" | b"-echo1" | b"-echo2"
                if args
                    .get(i + 1)
                    .is_some_and(|text| std::str::from_utf8(text).is_ok()) =>
            {
                i += 2
            }
            _ => return false,
        }
    }
    true
}

/// Whether a command loads an ExifTool module into the process, which
/// changes every later command's output in a `-stay_open` session: `-use`
/// requires a module, and `-use MWG` or a tag naming the `MWG` group loads
/// the MWG composites (exiftool: `$useMWG` and `Image::ExifTool::MWG::Load`).
/// Any other argument containing `mwg:` counts, a superset of ExifTool's
/// `/^([-_0-9A-Z]+:)*1?mwg:/i` tests on tags, `-p` formats and `-if`
/// conditions.
///
/// The tag after `-x` or `-exclude` doesn't count: exiftool keeps it in
/// `@exclude`, which those tests don't read. A tag with a leading dash still
/// counts, because the `-x` before it may be another option's value (in
/// `-echo -x -MWG:City`, `-MWG:City` is a requested tag).
pub fn loads_module(args: &[Vec<u8>]) -> bool {
    args.iter().enumerate().any(|(i, a)| {
        let excluded = i > 0
            && (args[i - 1] == b"-x" || args[i - 1].eq_ignore_ascii_case(b"-exclude"))
            && !(a.starts_with(b"-") || a.starts_with("\u{2212}".as_bytes()));
        let names_mwg = || a.windows(4).any(|w| w.eq_ignore_ascii_case(b"mwg:"));
        a.eq_ignore_ascii_case(b"-use") || (!excluded && names_mwg())
    })
}

/// The cause given for a command the engine could answer, sent after an
/// earlier command in the same `-stay_open` session loaded a module.
pub const MODULE_LOADED_CAUSE: &str =
    "an earlier command in this session loaded an ExifTool module (-use or an MWG tag)";

/// Answer one command with the engine, writing its stdout and stderr or the
/// Unsupported response, and return its classic-mode exit status.
///
/// A Perl `die` that reaches this point is one the port did not catch where
/// ExifTool catches it, or one that ends Perl's script with a message
/// naming a Perl source line; either way the answer can't equal Perl's, so
/// the command is replayed and the cause names the die.
pub fn answer_with_engine(args: &[Vec<u8>], out: &mut impl Write, err: &mut impl Write) -> i32 {
    let argv: Vec<&[u8]> = args.iter().map(Vec::as_slice).collect();
    match exiftool_main(&argv) {
        Ok(output) => {
            let _ = err.write_all(&output.stderr);
            let _ = out.write_all(&output.stdout);
            output.exit_status
        }
        Err(PerlError::Unsupported(cause)) => answer_unsupported(&cause, out, err),
        Err(PerlError::Die(msg)) => answer_unsupported(&format!("die: {msg}"), out, err),
    }
}

/// Write the Unsupported response for one command and return its
/// classic-mode exit status.
pub fn answer_unsupported(cause: &str, out: &mut impl Write, err: &mut impl Write) -> i32 {
    // (a cause that quotes a table's Perl code can have several lines)
    let cause = cause.replace('\n', " ");
    let _ = writeln!(err, "{UNSUPPORTED_STDERR_PREFIX}{cause}");
    let _ = err.flush();
    let _ = out.write_all(UNSUPPORTED_STDOUT.as_bytes());
    UNSUPPORTED_EXIT_STATUS
}

/// `EXIF_OXIDE_TEST_NEW_ENGINE` set: route commands to the new engine.
/// Only tests of the routing set it; release builds never compile it, so
/// they answer every command with the frozen engine (`extract_metadata`).
#[cfg(feature = "test-helpers")]
fn new_engine_selected() -> bool {
    std::env::var_os("EXIF_OXIDE_TEST_NEW_ENGINE").is_some()
}

#[cfg(not(feature = "test-helpers"))]
fn new_engine_selected() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::loads_module;

    /// Expected values from a vendored ExifTool stay_open session: the MWG
    /// module is loaded when a `-j -G -Composite:all Canon.jpg` command sent
    /// after `args` prints `Composite:Orientation`.
    #[test]
    fn loads_module_matches_exiftool() {
        for (args, loads) in [
            (&["-MWG:City"][..], true),
            (&["-XMP:MWG:City"], true),
            (&["-use", "MWG"], true),
            (&["-x", "MWG:City"], false),
            (&["-EXCLUDE", "MWG:City"], false),
            (&["-x", "MWG:City", "-MWG:City"], true),
            (&["-echo", "-x", "-MWG:City"], true),
        ] {
            let argv: Vec<Vec<u8>> = args.iter().map(|a| a.as_bytes().to_vec()).collect();
            assert_eq!(loads_module(&argv), loads, "{args:?}");
        }
    }
}
