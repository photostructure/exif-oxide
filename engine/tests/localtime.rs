//! `exif_oxide_engine::exiftool::localtime` against Perl's `localtime`
//! (the `perl` on PATH that runs ExifTool) in several time zones: zones
//! with and without DST, half-hour and 45-minute offsets, a zone whose
//! tzdata DST is negative, a POSIX TZ rule, and Unix times on both sides of
//! DST transitions. The test sets `TZ` for this process, so it is the only
//! test in this binary.
//!
//! Unix only: on Windows `std::env::set_var` doesn't reach the CRT's copy
//! of the environment that `_tzset` reads, and the CRT doesn't understand
//! IANA zone names, so the Windows branch of `localtime` is untested.
#![cfg(unix)]

use std::process::Command;

use exif_oxide_engine::exiftool::localtime;
use exif_oxide_engine::perl::PerlError;

const ZONES: &[&str] = &[
    "UTC",
    "America/New_York",
    "Europe/London",
    "Europe/Dublin",
    "Australia/Lord_Howe",
    "Asia/Kolkata",
    "America/St_Johns",
    "Pacific/Chatham",
    "Asia/Tokyo",
    "EST5EDT,M3.2.0,M11.1.0",
];

/// The start of the year 0, or on macOS, whose Perl uses its own calendar
/// code for about the first day and a half of that year, of the year 1.
const EARLIEST: i64 = if cfg!(target_os = "macos") {
    -62_135_596_800
} else {
    -62_167_219_200
};

/// Unix times: DST changes in New York, London, Lord Howe and Dublin in
/// 2024 (the second before, at, and after each), the 2038 boundary, dates
/// before 1970 and before 1900, and the earliest and latest times that
/// `localtime` gives the C library.
const TIMES: &[i64] = &[
    0,
    -1,
    1,
    1_710_053_999,
    1_710_054_000,
    1_710_054_001,
    1_730_613_599,
    1_730_613_600,
    1_730_613_601,
    1_711_846_799,
    1_711_846_800,
    1_729_990_799,
    1_729_990_800,
    1_712_415_599,
    1_712_415_600,
    1_712_417_399,
    1_712_417_400,
    1_727_967_599,
    1_727_967_600,
    1_700_000_000,
    2_147_483_647,
    2_147_483_648,
    4_102_444_800,
    -2_208_988_800,
    -5_000_000_000,
    EARLIEST,
    253_402_300_799,
    67_767_976_233_316_800,
];

#[test]
fn localtime_matches_perl_in_each_zone() {
    let args: Vec<String> = TIMES.iter().map(i64::to_string).collect();
    for zone in ZONES {
        // perl -e 'print join(" ", localtime $_), "\n" for @ARGV' TIMES  with TZ=zone
        let out = Command::new("perl")
            .env("TZ", zone)
            .arg("-e")
            .arg(r#"print join(" ", localtime $_), "\n" for @ARGV"#)
            .args(&args)
            .output()
            .expect("run perl");
        assert!(out.status.success(), "perl failed");
        let perl: Vec<String> = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        assert_eq!(perl.len(), TIMES.len());

        std::env::set_var("TZ", zone);
        for (time, perl) in TIMES.iter().zip(&perl) {
            let rust =
                localtime(*time).unwrap_or_else(|e| panic!("localtime({time}) in {zone}: {e}"));
            let rust = rust
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            assert_eq!(&rust, perl, "localtime({time}) in {zone}");
        }
    }

    // Outside the range Perl gives the C library it emulates (before EARLIEST)
    // or warns and returns an empty list (after TIME_UPPER_BOUND).
    for time in [EARLIEST - 1, 67_767_976_233_316_801] {
        assert!(
            matches!(localtime(time), Err(PerlError::Unsupported(_))),
            "{time}"
        );
    }
}
