//! Perl behaviors the old engine's `TagValue` got wrong (see the read-engine
//! rebuild TPP), each asserted against the value Perl 5.40 printed for the
//! command in its comment. `perl_differential.rs` covers the same functions
//! over a large input table; these name the cases that matter most.

use exif_oxide_engine::json::{escape_json, format_json, BinaryOutput};
use exif_oxide_engine::perl::{self, PerlError, Scalar};

fn text(v: &Scalar) -> String {
    String::from_utf8(v.to_bytes().into_owned()).unwrap()
}

#[test]
fn integer_arithmetic_does_not_wrap() {
    // perl -e 'print 0 - 128'  => -128   (TagValue: U16(0) - 128 = 65408)
    assert_eq!(text(&Scalar::Int(0).sub(&Scalar::Int(128))), "-128");
    // perl -e 'print "1000" * 100'  => 100000
    assert_eq!(text(&Scalar::from("1000").mul(&Scalar::Int(100))), "100000");
    // perl -e 'print 9223372036854775807 + 1'  => 9223372036854775808
    assert_eq!(
        text(&Scalar::Int(i64::MAX).add(&Scalar::Int(1))),
        "9223372036854775808"
    );
    // perl -e 'print -9223372036854775808 - 1'  => -9.22337203685478e+18
    assert_eq!(
        text(&Scalar::Int(i64::MIN).sub(&Scalar::Int(1))),
        "-9.22337203685478e+18"
    );
    // perl -e 'print 0x12345678 >> 16'  => 4660
    assert_eq!(
        text(&Scalar::Int(0x12345678).shift_right(&Scalar::Int(16))),
        "4660"
    );
}

#[test]
fn canon_iso_formula() {
    // perl -e '$val=0; print exp(($val-32)*log(2)/8)'  => 0.0625
    let val = Scalar::Int(0);
    let log2 = perl::log(&Scalar::Int(2)).unwrap();
    let r = perl::exp(
        &val.sub(&Scalar::Int(32))
            .mul(&log2)
            .div(&Scalar::Int(8))
            .unwrap(),
    );
    assert_eq!(text(&r), "0.0625");
}

#[test]
fn division_and_modulus() {
    // perl -e 'print 7/2, " ", 6/2'  => 3.5 3
    assert_eq!(text(&Scalar::Int(7).div(&Scalar::Int(2)).unwrap()), "3.5");
    assert!(matches!(
        Scalar::Int(6).div(&Scalar::Int(2)).unwrap(),
        Scalar::Float(_)
    ));
    // perl -e 'print -7 % 3, " ", 7 % -3'  => 2 -2
    assert_eq!(text(&Scalar::Int(-7).modulo(&Scalar::Int(3)).unwrap()), "2");
    assert_eq!(
        text(&Scalar::Int(7).modulo(&Scalar::Int(-3)).unwrap()),
        "-2"
    );
    // perl -e 'eval { 1/0 }; print $@'  => Illegal division by zero at -e line 1.
    assert_eq!(
        Scalar::Int(1).div(&Scalar::Int(0)).unwrap_err(),
        PerlError::Die("Illegal division by zero".into())
    );
    // perl -e 'eval { log(0) }; print $@'  => Can't take log of 0 at -e line 1.
    assert_eq!(
        perl::log(&Scalar::Int(0)).unwrap_err(),
        PerlError::Die("Can't take log of 0".into())
    );
}

#[test]
fn doubles_print_with_15_significant_digits() {
    // perl -e 'print 1/3, " ", 1e15, " ", 1e-5, " ", 0.1+0.2, " ", 2**0.5'
    //   => 0.333333333333333 1e+15 1e-05 0.3 1.4142135623731
    assert_eq!(perl::format_nv(1.0 / 3.0), "0.333333333333333");
    assert_eq!(perl::format_nv(1e15), "1e+15");
    assert_eq!(perl::format_nv(1e-5), "1e-05");
    assert_eq!(perl::format_nv(0.1 + 0.2), "0.3");
    assert_eq!(perl::format_nv(2f64.sqrt()), "1.4142135623731");
    // perl -e '$z = unpack "d>", pack "H16", "8000000000000000"; print "$z"'  => 0
    assert_eq!(perl::format_nv(-0.0), "0");
    // perl -e 'print 9**9**9, " ", -9**9**9, " ", 9**9**9/9**9**9'  => Inf -Inf NaN
    assert_eq!(perl::format_nv(f64::INFINITY), "Inf");
    assert_eq!(perl::format_nv(f64::NEG_INFINITY), "-Inf");
    assert_eq!(perl::format_nv(f64::NAN), "NaN");
}

#[test]
fn strings_numify_by_their_leading_number() {
    // perl -e 'print "12abc"+0, " ", "0x1A"+0, " ", " 12 "+0, " ", "1_000"+0, " ", ".5"+0, " ", "inf"+0'
    //   => 12 0 12 1 0.5 Inf
    for (s, n) in [
        ("12abc", "12"),
        ("0x1A", "0"),
        (" 12 ", "12"),
        ("1_000", "1"),
        (".5", "0.5"),
        ("inf", "Inf"),
    ] {
        assert_eq!(text(&Scalar::from(s).add(&Scalar::Int(0))), n, "{s:?}");
    }
    // perl -e 'print "9007199254740993"+0'  => 9007199254740993
    assert_eq!(
        text(&Scalar::from("9007199254740993").add(&Scalar::Int(0))),
        "9007199254740993"
    );
}

#[test]
fn truthiness() {
    // perl -e 'print join ",", map { $_ ? "T" : "F" } "0.0", "0", "", "00", " 0", 0.0, undef'  => T,F,F,T,T,F,F
    let cases = [
        (Scalar::from("0.0"), true),
        (Scalar::from("0"), false),
        (Scalar::from(""), false),
        (Scalar::from("00"), true),
        (Scalar::from(" 0"), true),
        (Scalar::Float(0.0), false),
        (Scalar::Undef, false),
    ];
    for (v, t) in cases {
        assert_eq!(v.is_true(), t, "{v:?}");
    }
}

#[test]
fn sprintf_precision_and_g() {
    let f = |fmt: &str, v: Scalar| {
        String::from_utf8(perl::sprintf(fmt.as_bytes(), &[v]).unwrap()).unwrap()
    };
    // perl -e 'printf "0x%.4x|%.3d|%g|%g|%.2g|20%.2d", 0, 5, 100000, 1000000, 123, 7'
    //   => 0x0000|005|100000|1e+06|1.2e+02|2007
    assert_eq!(f("0x%.4x", Scalar::Int(0)), "0x0000");
    assert_eq!(f("%.3d", Scalar::Int(5)), "005");
    assert_eq!(f("%g", Scalar::Int(100000)), "100000");
    assert_eq!(f("%g", Scalar::Int(1000000)), "1e+06");
    assert_eq!(f("%.2g", Scalar::Int(123)), "1.2e+02");
    assert_eq!(f("20%.2d", Scalar::Int(7)), "2007");
    // perl -e 'printf "%d|%x|%hd", 1e20, -2.9, 70000'  => -1|fffffffffffffffe|4464
    assert_eq!(f("%d", Scalar::Float(1e20)), "-1");
    assert_eq!(f("%x", Scalar::Float(-2.9)), "fffffffffffffffe");
    assert_eq!(f("%hd", Scalar::Int(70000)), "4464");
}

#[test]
fn unpack_scalar_context_and_short_data() {
    // perl -e 'print scalar unpack("n", "\x01\x02")'  => 258
    assert_eq!(
        text(&perl::unpack_scalar(b"n", b"\x01\x02").unwrap()),
        "258"
    );
    // perl -e 'print defined(scalar unpack("C", "")) ? "def" : "undef"'  => undef
    assert!(!perl::unpack_scalar(b"C", b"").unwrap().is_defined());
    // perl -e 'print join "|", unpack("n3", "\x00\x01\x00\x02\x00")'  => 1|2
    let v = perl::unpack(b"n3", b"\x00\x01\x00\x02\x00").unwrap();
    assert_eq!(v.iter().map(text).collect::<Vec<_>>(), ["1", "2"]);
}

#[test]
fn json_keeps_number_text() {
    // EscapeJSON from the vendored `exiftool` script, run by
    // tests/perl/scalar_diff.pl: "1.00" => 1.00, "01" => "01", "true\n" => "true\n"
    let plain = BinaryOutput::Placeholder;
    assert_eq!(escape_json(b"1.00", false, plain), b"1.00");
    assert_eq!(escape_json(b"01", false, plain), b"\"01\"");
    assert_eq!(escape_json(b"true\n", false, plain), b"true\n");
    let escaped = escape_json(b"a\x00b\x01\xff", false, plain);
    assert_eq!(escaped, b"\"ab\\u0001?\"");
    let mut out = Vec::new();
    let list = Scalar::new_array(vec![Scalar::Int(1), Scalar::from("x")]);
    format_json(&mut out, &list, b"", false, None, plain).unwrap();
    assert_eq!(out, b"[1,\"x\"]");
}

#[test]
fn character_strings_are_unsupported() {
    assert!(matches!(
        perl::chr(&Scalar::Int(256)),
        Err(PerlError::Unsupported(_))
    ));
    assert!(matches!(
        perl::sprintf(b"%c", &[Scalar::Int(256)]),
        Err(PerlError::Unsupported(_))
    ));
    assert!(matches!(
        perl::sprintf(b"%vd", &[Scalar::from("1.2")]),
        Err(PerlError::Unsupported(_))
    ));
    assert!(matches!(
        perl::pack(b"U", &[Scalar::Int(65)]),
        Err(PerlError::Unsupported(_))
    ));
    assert!(matches!(
        perl::unpack(b"w", b"\x01"),
        Err(PerlError::Unsupported(_))
    ));
}
