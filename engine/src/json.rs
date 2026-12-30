//! Ports from the `exiftool` script, in source order: the main program and
//! `GetImageInfo` for reads that print JSON or text, and the JSON output subs
//! `EscapeJSON`, `FormatJSON` and `ConvertBinary`, ported for `-j` (`$json == 1`)
//! without `-charset` (`$altEnc` undef) and `-H`/`-D` (`$showTagID` undef).
//! Requests with those options must not reach these functions; the PHP
//! (`-php`) branches are not ported.
//!
//! Output is written as bytes in the order Perl prints it. Values are never
//! converted to `serde_json` values: EscapeJSON decides number versus
//! string from the text, so `"1.00"` stays `1.00` and `"1.0e5"` stays
//! unquoted, and keys keep the order `OrderedKeys` gives.

use crate::exiftool::{self, is_utf8, ordered_keys};
use crate::expr::Context;
use crate::perl::{PerlError, Scalar};
use crate::reader::{aitems, hget, hkeys, hnonempty, start_file, ExifTool, Unanswered};
use crate::regex::{find, group, is_match, replace_all};
use crate::text_output::{clean_value, tag_line};
use crate::writexmp::encode_base64;
use crate::xmp::fix_utf8;
use crate::xmpstruct::serialize_struct;

/// What the `exiftool` script printed and returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_status: i32,
}

/// What the script's option loop does with an option.
#[derive(Clone, Copy)]
pub(crate) enum Opt {
    /// Not ported.
    Unported,
    Api,
    Json,
    Fast,
    GroupNames,
    IgnoreMinorErrors,
    NoPrintConv,
    PrintConv,
    Struct,
    Duplicates,
    Binary,
    VeryShort,
    Short,
    Exclude,
}

/// The tests of the script's option loop, in its order: an argument (its
/// leading `-` removed) is the first option it matches, and a tag only if it
/// matches none. Where the script compares `$a`, the argument in lower case,
/// the pattern here ignores case and ends in `\z`.
const OPTIONS: &[(&str, Opt)] = &[
    // (the script looks for -execute where it takes the next argument)
    (r"/^execute(\d+)?$/i", Opt::Unported),
    // `--` ends the options. (In a session it also hides the -execute that
    // ends the command, so ExifTool reads that as a file name and waits.)
    (r"/^-\z/", Opt::Unported),
    (r"/^list([wfrdx]|wf|g(\d*)|geo)?$/i", Opt::Unported),
    (r"/^ver\z/i", Opt::Unported),
    (r"/^(all|add)?tagsfromfile(=.*)?$/i", Opt::Unported),
    (r"/^@\z/", Opt::Unported),
    (r"/^(-?)(a|duplicates)$/i", Opt::Duplicates),
    (r"/^api\z/i", Opt::Api),
    (r"/^arg(s|format)$/i", Opt::Unported),
    (r"/^(-?)b(inary)?$/i", Opt::Binary),
    (r"/^c(oordFormat)?$/i", Opt::Unported),
    (r"/^charset\z/i", Opt::Unported),
    (r"/^config$/i", Opt::Unported),
    // (one test in the script: /^(csv|j(son)?)(\+?=.*)?$/i)
    (r"/^j(son)?$/i", Opt::Json),
    (r"/^(csv|j(son)?)(\+?=.*)?$/i", Opt::Unported),
    (r"/^csvdelim$/i", Opt::Unported),
    (r"/^d$/", Opt::Unported),
    (r"/^dateformat\z/i", Opt::Unported),
    (r"/^D$/", Opt::Unported),
    (r"/^decimal\z/i", Opt::Unported),
    (r"/^diff$/i", Opt::Unported),
    (r"/^delete_original(!?)$/i", Opt::Unported),
    (r"/^list_dir$/i", Opt::Unported),
    (r"/^e$/", Opt::Unported),
    (r"/^-composite\z/i", Opt::Unported),
    (r"/^-e$/", Opt::Unported),
    (r"/^composite\z/i", Opt::Unported),
    (r"/^E$/", Opt::Unported),
    (
        r"/^(escapehtml|eh|ec|escapec|ex|escapexml)\z/i",
        Opt::Unported,
    ),
    (r"/^echo(\d)?$/i", Opt::Unported),
    (r"/^(ee|extractembedded)(\d*)$/i", Opt::Unported),
    (r"/^efile(\d+)?(!)?$/i", Opt::Unported),
    (r"/^-?ext(ension)?(\+)?$/i", Opt::Unported),
    (r"/^f$/", Opt::Unported),
    (r"/^forceprint\z/i", Opt::Unported),
    (r"/^F([-+]?\d*)$/", Opt::Unported),
    (r"/^fixbase([-+]?\d*)$/i", Opt::Unported),
    (r"/^fast(\d*)$/i", Opt::Fast),
    (r"/^(file\d+)$/i", Opt::Unported),
    (r"/^fileorder(\d*)$/i", Opt::Unported),
    (r"/^globaltimeshift\z/i", Opt::Unported),
    (
        r"/^(g)(roupHeadings|roupNames)?([\d:]*)$/i",
        Opt::GroupNames,
    ),
    (r"/^geotag\z/i", Opt::Unported),
    (r"/^h$/", Opt::Unported),
    (r"/^htmlformat\z/i", Opt::Unported),
    (r"/^H$/", Opt::Unported),
    (r"/^hex\z/i", Opt::Unported),
    (r"/^htmldump([-+]?\d+)?$/i", Opt::Unported),
    (r"/^i(gnore)?$/i", Opt::Unported),
    (r"/^if(\d*)$/i", Opt::Unported),
    (r"/^(k|pause)$/i", Opt::Unported),
    (r"/^l$/", Opt::Unported),
    (r"/^long\z/i", Opt::Unported),
    (r"/^L$/", Opt::Unported),
    (r"/^latin\z/i", Opt::Unported),
    (r"/^(lang|listitem)\z/i", Opt::Unported),
    (r"/^(m|ignoreminorerrors)$/i", Opt::IgnoreMinorErrors),
    (r"/^(n|-printconv)$/i", Opt::NoPrintConv),
    (r"/^(-n|printconv)$/i", Opt::PrintConv),
    (r"/^nop\z/i", Opt::Unported),
    (r"/^o(ut)?$/i", Opt::Unported),
    (r"/^overwrite_original(_in_place)?\z/i", Opt::Unported),
    (r"/^plot\z/i", Opt::Unported),
    (r"/^p(-?)$/", Opt::Unported),
    (r"/^printformat(-?)$/i", Opt::Unported),
    (r"/^P$/", Opt::Unported),
    (r"/^(preserve|password)\z/i", Opt::Unported),
    (r"/^progress(\d*)(:.*)?$/i", Opt::Unported),
    (r"/^purge(\d*)$/i", Opt::Unported),
    (r"/^q(uiet)?$/i", Opt::Unported),
    (r"/^r(ecurse)?(\.?)$/i", Opt::Unported),
    (r"/^(require|restore_original)\z/i", Opt::Unported),
    (r"/^S$/", Opt::VeryShort),
    (r"/^veryshort\z/i", Opt::VeryShort),
    (r"/^s(hort)?(\d*)$/i", Opt::Short),
    (r"/^scanforxmp\z/i", Opt::Unported),
    (r"/^sep(arator)?$/i", Opt::Unported),
    (r"/^(-)?sort$/i", Opt::Unported),
    (r"/^(srcfile|stay_open)\z/i", Opt::Unported),
    (r"/^(-)?struct$/i", Opt::Struct),
    (r"/^t(ab)?$/", Opt::Unported),
    (r"/^T$/", Opt::Unported),
    (r"/^table\z/i", Opt::Unported),
    (r"/^(u)(nknown(2)?)?$/i", Opt::Unported),
    (r"/^(use|userparam)\z/i", Opt::Unported),
    (r"/^v(erbose)?(\d*)$/i", Opt::Unported),
    (r"/^(w|textout|tagout)([!+]*)$/i", Opt::Unported),
    (r"/^(-?)(wext|tagoutext)$/i", Opt::Unported),
    (r"/^(wm|writemode)\z/i", Opt::Unported),
    (r"/^x$/", Opt::Exclude),
    (r"/^exclude\z/i", Opt::Exclude),
    (r"/^X$/", Opt::Unported),
    (r"/^(xmlformat|php)\z/i", Opt::Unported),
    (r"/^z(ip)?$/i", Opt::Unported),
];

/// The first of `OPTIONS` that `arg` (its leading `-` removed) matches.
pub(crate) fn find_option(arg: &[u8]) -> Result<Option<Opt>, PerlError> {
    for (pattern, opt) in OPTIONS {
        if is_match(pattern, arg)? {
            return Ok(Some(*opt));
        }
    }
    Ok(None)
}

/// The script's `$binaryOutput` and `$noBinary`: what it prints for binary
/// data (a scalar reference).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BinaryOutput {
    /// Both undef: a text with the size, `(Binary data N bytes, ...)`.
    #[default]
    Placeholder,
    /// `$binaryOutput` 1, `-b` without `-j`: the value of each tag as it is,
    /// and nothing else.
    Raw,
    /// `$binaryOutput` 0, `-b` with `-j`: the data as a string, in base64
    /// unless it is text.
    Encoded,
    /// `$noBinary` 1, `--b`: nothing, not even the tag.
    Omitted,
}

/// The script's file-scope variables that the ported options use, and what
/// it has printed.
#[derive(Default)]
struct Script {
    /// `$json`
    json: bool,
    /// `$binaryOutput` (`-b`) and `$noBinary` (`--b`)
    binary: BinaryOutput,
    /// `$outFormat`
    out_format: i64,
    /// `$showGroup`: the families `-G` or `-g` names (`0:1`)
    show_group: Option<Vec<u8>>,
    /// `$allGroup`: the group with each tag (`-G`), not in headings (`-g`)
    all_group: bool,
    /// `$structOpt`
    struct_opt: bool,
    /// `@tags`
    tags: Vec<Scalar>,
    /// `@exclude`
    exclude: Vec<Scalar>,
    /// `@files`
    files: Vec<Vec<u8>>,
    /// `not $fileHeader`: whether the `[` is printed, which also makes
    /// `$comma` true for the next file
    printed_header: bool,
    /// `$count`: files read
    count: usize,
    /// `$countBad`: files that could not be read
    count_bad: usize,
    /// `$rtnVal`
    rtn_val: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn unsupported<T>(why: impl Into<String>) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(why.into()))
}

/// The `exiftool` script's main program for a read that prints JSON
/// (`-json`) or text. Any other command returns Unsupported, and so does a
/// command with one file that isn't ported.
pub fn exiftool_main(argv: &[&[u8]]) -> Result<Output, PerlError> {
    let unanswered = Unanswered::new();
    let output = run(argv)?;
    std::mem::forget(unanswered);
    Ok(output)
}

fn run(argv: &[&[u8]]) -> Result<Output, PerlError> {
    // a config file changes tag tables and options
    if config_file_exists() {
        return unsupported("~/.ExifTool_config exists");
    }
    let mut et = exiftool::new()?;
    // don't extract duplicates by default
    exiftool::options_set(&mut et, "Duplicates", Scalar::Int(0))?;
    let mut script = Script::default();
    script.read_options(&mut et, argv)?;
    // $binaryOutput = 0 if $binaryOutput;   (for $json)
    if script.json && script.binary == BinaryOutput::Raw {
        script.binary = BinaryOutput::Encoded;
    }
    // $structOpt = $mt->Options('Struct');
    // (the value 2, which keeps flattened tags too, is not ported)
    let struct_opt = et.option("Struct");
    if struct_opt.is_true() && struct_opt.to_bytes().as_ref() != b"1" {
        return unsupported("Struct option other than 1");
    }
    script.struct_opt = struct_opt.is_true();
    if script.struct_opt {
        // require 'Image/ExifTool/XMPStruct.pl'; (which uses XMP.pm)
        exiftool::require_module("Image::ExifTool::XMP")?;
    }
    if script.files.is_empty() {
        return unsupported("no files");
    }
    // (otherwise $joinLists = 1)
    if script.json || script.struct_opt {
        exiftool::options_set(&mut et, "List", Scalar::Int(1))?;
    }
    for tag in &script.exclude {
        if is_match(r"/^(\*:)?\*$/", &tag.to_bytes())? {
            return unsupported("all tags excluded (an error on stderr)");
        }
    }
    if !script.exclude.is_empty() {
        let exclude = Scalar::new_array(script.exclude.clone());
        exiftool::options_set(&mut et, "Exclude", exclude)?;
    }
    // if ($binaryOutput) {
    // ($outFormat = 99 is for the text formats, which -b prints nothing of)
    if script.binary == BinaryOutput::Raw {
        exiftool::options_set(&mut et, "PrintConv", Scalar::Int(0))?;
        script.show_group = None; // disable conflicting options
    }
    // if (defined $showGroup and not (@tags and ($allGroup or $csv)) and
    //     ($sortOpt or not defined $sortOpt)) { $mt->Options(Sort => "Group$showGroup") }
    if let Some(show_group) = &script.show_group {
        if script.tags.is_empty() || !script.all_group {
            let sort = Scalar::Str([b"Group", &show_group[..]].concat());
            exiftool::options_set(&mut et, "Sort", sort)?;
        }
    }
    // process all specified files
    script.process_files(&mut et)?;
    // print $fileTrailer if $fileTrailer and not $fileHeader;
    if script.printed_header {
        script.stdout.extend_from_slice(b"]\n");
    }
    // print summary, unless ($binaryStdout) binary data went to stdout
    let (count, count_bad) = (script.count, script.count_bad);
    if count + count_bad > 1 && script.binary != BinaryOutput::Raw {
        let out = if script.json {
            &mut script.stderr
        } else {
            &mut script.stdout
        };
        out.extend(format!("{count:5} image files read\n").into_bytes());
        if count_bad > 0 {
            out.extend(format!("{count_bad:5} files could not be read\n").into_bytes());
        }
    }
    // set error status if we had any errors
    if count_bad > 0 {
        script.rtn_val = 1;
    }
    Ok(Output {
        stdout: script.stdout,
        stderr: script.stderr,
        exit_status: script.rtn_val,
    })
}

impl Script {
    /// The script's loop over the command's arguments. They are read in
    /// order, each option changing the ExifTool object as it is reached, so a
    /// later option overrides an earlier one and an option after the file name
    /// still applies (the script keeps file names for its second pass, and no
    /// option ported here waits for that pass).
    fn read_options(&mut self, et: &mut ExifTool, argv: &[&[u8]]) -> Result<(), PerlError> {
        // $exePath = @ARGV && lc($ARGV[0]) eq '-xpath' && shift() ? $^X : $0;
        // (in the script's BEGIN block)
        if argv
            .first()
            .is_some_and(|a| a.eq_ignore_ascii_case(b"-xpath"))
        {
            return unsupported("exiftool option -xpath");
        }
        // (the script isolates -common_args before it reads any argument, so
        //  even one that is another option's value counts)
        for arg in argv {
            if is_match(r"/^-common_args$/i", arg)? {
                return unsupported("exiftool option -common_args");
            }
        }
        const MINUS: &[u8] = "\u{2212}".as_bytes();
        let mut args = argv.iter().copied();
        while let Some(arg) = args.next() {
            // allow funny dashes (nroff dash bug for cut-n-paste from pod)
            // if (not $endOfOpts and s/^(-|\xe2\x88\x92)//) {
            let dash = arg.strip_prefix(b"-").or(arg.strip_prefix(MINUS));
            let Some(option) = dash else {
                self.files.push(arg.to_vec());
                continue;
            };
            // s/^\xe2\x88\x92/-/;         # translate double-dash too
            let option = match option.strip_prefix(MINUS) {
                Some(rest) => &[b"-", rest].concat()[..],
                None => option,
            };
            let not_ported = || {
                let option = String::from_utf8_lossy(option);
                unsupported(format!("exiftool option -{option}"))
            };
            match find_option(option)? {
                None => self.tag_argument(option)?,
                Some(Opt::Unported) => return not_ported(),
                Some(Opt::Api) => api_option(et, args.next().unwrap_or_default())?,
                Some(Opt::Json) => {
                    self.json = true;
                    exiftool::options_set(et, "Duplicates", Scalar::Int(1))?;
                    exiftool::require_module("Image::ExifTool::XMP")?; // for FixUTF8()
                }
                Some(Opt::Fast) => {
                    // $mt->Options(FastScan => (length $1 ? $1 : 1));
                    // (levels other than 1 are not ported)
                    if !is_match(r"/^fast1?$/i", option)? {
                        return not_ported();
                    }
                    exiftool::options_set(et, "FastScan", Scalar::Int(1))?;
                }
                Some(Opt::GroupNames) => {
                    // $showGroup = $3 || 0;
                    // $allGroup = ($2 ? lc($2) eq 'roupnames' : $1 eq 'G');
                    let m = find(r"/^(g)(roupHeadings|roupNames)?([\d:]*)$/i", option)?;
                    let m = m.expect("the option's own pattern");
                    let families = group(option, &m, 3).unwrap_or_default();
                    self.all_group = match group(option, &m, 2) {
                        Some(name) => name.eq_ignore_ascii_case(b"roupnames"),
                        None => option.starts_with(b"G"),
                    };
                    // (families 5 and 6 need the SavePath and SaveFormat options, and
                    //  GetGroup looks up a family like "02" by its text)
                    let numbers = || families.split(|&b| b == b':');
                    if numbers().any(|n| n == b"5" || n == b"6")
                        || (families.len() > 1
                            && families.starts_with(b"0")
                            && numbers().count() == 1)
                    {
                        return not_ported();
                    }
                    self.show_group = Some(if families.is_empty() {
                        b"0".to_vec()
                    } else {
                        families.to_vec()
                    });
                }
                Some(Opt::IgnoreMinorErrors) => {
                    exiftool::options_set(et, "IgnoreMinorErrors", Scalar::Int(1))?;
                }
                Some(Opt::NoPrintConv) => {
                    exiftool::options_set(et, "PrintConv", Scalar::Int(0))?;
                }
                Some(Opt::PrintConv) => {
                    exiftool::options_set(et, "PrintConv", Scalar::Int(1))?;
                }
                Some(Opt::Struct) => {
                    let on = i64::from(!option.starts_with(b"-"));
                    exiftool::options_set(et, "Struct", Scalar::Int(on))?;
                }
                Some(Opt::Duplicates) => {
                    let on = i64::from(!option.starts_with(b"-"));
                    exiftool::options_set(et, "Duplicates", Scalar::Int(on))?;
                }
                Some(Opt::Binary) => {
                    // ($binaryOutput, $noBinary) = $1 ? (undef, 1) : (1, undef);
                    let (binary, value) = if option.starts_with(b"-") {
                        (BinaryOutput::Omitted, Scalar::Undef)
                    } else {
                        (BinaryOutput::Raw, Scalar::Int(1))
                    };
                    self.binary = binary;
                    exiftool::options_set(et, "Binary", value.clone())?;
                    exiftool::options_set(et, "NoPDFList", value)?;
                }
                Some(Opt::VeryShort) => self.out_format += 2,
                Some(Opt::Short) => {
                    // $outFormat = $2 eq '' ? $outFormat + 1 : $2
                    let m = find(r"/^s(hort)?(\d*)$/i", option)?;
                    let m = m.expect("the option's own pattern");
                    let digits = group(option, &m, 2).unwrap_or_default();
                    self.out_format = match std::str::from_utf8(digits).expect("digits") {
                        "" => self.out_format + 1,
                        // (every format from 3 up is the same)
                        n => n.parse::<u32>().map_or(3, i64::from),
                    };
                }
                Some(Opt::Exclude) => {
                    let Some(tag) = args.next() else {
                        return unsupported("-x without a tag (an error on stderr)");
                    };
                    // replace 'all' with '*' in tag names: $tag =~ s/\ball\b/\*/ig;
                    let (tag, _) = replace_all(br"\ball\b", "i", tag, |_, _| Ok(b"*".to_vec()))?;
                    self.exclude.push(Scalar::Str(tag));
                }
            }
        }
        Ok(())
    }

    /// The end of the script's option loop, for an argument (its leading `-`
    /// removed) that is none of its options: a tag to extract, or after
    /// another `-` a tag to exclude. An argument that writes a tag, one that
    /// the script warns about or rejects, and `-` alone (which reads STDIN)
    /// are Unsupported.
    fn tag_argument(&mut self, arg: &[u8]) -> Result<(), PerlError> {
        let text = String::from_utf8_lossy(arg);
        // my $lst = s/^-// ? \@exclude : \@tags;
        let (list, tag) = match arg.strip_prefix(b"-") {
            Some(tag) => (&mut self.exclude, tag),
            None => (&mut self.tags, arg),
        };
        // length $_ eq 1 and $_ ne '*' and Error("Unknown option -$_\n"), $badCmd=1, next;
        // Warn(qq(Invalid TAG name: "$_"\n)) unless /^([-_0-9A-Z*]+:)*([-_0-9A-Z*?]+)#?$/i;
        // (`$` also matches before a final newline, which SetFoundTags's
        // `s/#$//` would then leave in the tag name)
        if (arg.len() < 2 && arg != b"*")
            || arg.ends_with(b"\n")
            || !is_match(r"/^([-_0-9A-Z*]+:)*([-_0-9A-Z*?]+)#?$/i", tag)?
        {
            return unsupported(format!("exiftool option or tag -{text}"));
        }
        list.push(Scalar::from(tag));
        // $useMWG = 1 if not $useMWG and grep /^([--_0-9A-Z]+:)*1?mwg:/i, @tags, @requestTags;
        // (MWG::Load is not ported)
        if !arg.starts_with(b"-") && is_match(r"/^([--_0-9A-Z]+:)*1?mwg:/i", tag)? {
            return unsupported(format!("exiftool MWG tag -{text}"));
        }
        Ok(())
    }

    /// `ProcessFiles($et)`: read each of `@files`.
    fn process_files(&mut self, et: &mut ExifTool) -> Result<(), PerlError> {
        let files = self.files.clone();
        for (i, file) in files.iter().enumerate() {
            start_file(i + 1 == files.len());
            if exiftool::is_directory(file)? {
                return unsupported("directory");
            }
            self.get_image_info(et, file)?;
        }
        Ok(())
    }

    /// `GetImageInfo($et, $file)`: prints the file's tags as a JSON object, or
    /// as text, a line for each.
    fn get_image_info(&mut self, et: &mut ExifTool, file: &[u8]) -> Result<(), PerlError> {
        if file.is_empty() {
            let warning = b"Error: Zero-length file name - \"\"\n";
            self.stderr.extend_from_slice(warning);
            self.count_bad += 1;
            return Ok(());
        }
        // } elsif ($file =~ s/^(\@JSON:)(.*)/$1/) {
        if file.starts_with(b"@JSON:") {
            return unsupported("JSON on the command line");
        }
        // extract information from this file
        if file != b"-" && !exiftool::exists(file)? {
            // (under -w, Perl's own file tests warn about these names)
            if file.contains(&0) || file.ends_with(b"\n") {
                return unsupported("a missing file whose name has a null or ends in a newline");
            }
            let warning = [b"Error: File not found - ", file, b"\n"].concat();
            self.stderr.extend(warning);
            self.file_not_found(file);
            self.count_bad += 1;
            return Ok(());
        }
        // $o = \*STDOUT if ($multiFile and not $quiet) or $progress;
        // Progress($o, "======== $file") if $o;
        let raw = self.binary == BinaryOutput::Raw;
        if self.files.len() > 1 && !self.json && !raw {
            self.stdout.extend([b"======== ", file, b"\n"].concat());
        }
        // @foundTags = @tags; $info = $et->ImageInfo(Infile($pipe), \@foundTags);
        let found_tags = Scalar::new_array(self.tags.clone());
        let old_dups = exiftool::options_get(et, "Duplicates");
        let info = exiftool::image_info(et, file, &found_tags)?;
        exiftool::options_set(et, "Duplicates", old_dups)?;
        // print warnings to stderr if using binary output
        // or if there is none of the requested information available
        if raw || !hnonempty(&info) {
            let errs = exiftool::get_info(et, Some(&["Warning", "Error"].map(Scalar::from)))?;
            if self.print_errors(et, &errs, file) {
                self.rtn_val = 1;
            }
        } else {
            let error = exiftool::get_value(et, b"Error", None, Context::Scalar)?;
            if exiftool::first(error).is_true() {
                self.rtn_val = 1;
            }
        }
        if self.json {
            // print file header (only once)
            // print $fp ",\n" if $comma;
            let start = if self.printed_header { ",\n" } else { "[" };
            self.stdout.extend_from_slice(start.as_bytes());
            self.printed_header = true;
            // print "SourceFile"
            self.stdout.extend_from_slice(b"{\n  \"SourceFile\": ");
            let file_name = exiftool::convert_file_name(et, file)?;
            self.stdout
                .extend(escape_json(&file_name, true, self.binary));
        }
        let mut comma = true;
        // $ind = (defined $showGroup and not $allGroup) ? '    ' : '  ';
        let ind: &[u8] = match self.show_group {
            Some(_) if !self.all_group => b"    ",
            _ => b"  ",
        };
        let mut last_group = Vec::new();
        let mut no_dups = std::collections::BTreeSet::new();
        for tag in aitems(&found_tags) {
            let tag = tag.to_bytes().into_owned();
            let tag_name = exiftool::get_tag_name(&tag);
            // get the value for this tag
            let val = hget(&info, &tag);
            if val.ref_type().is_some()
                && self.binary == BinaryOutput::Encoded
                && hget(&hget(&et.member(b"TAG_INFO"), &tag), b"Protected").is_true()
            {
                // avoid extracting Unsafe binary tags (eg. data blocks) [insider information]
                // $lcTag =~ s/ .*//;
                let lc_tag = tag_name.to_ascii_lowercase();
                // (or the RequestAll option above 2, which no ported command sets)
                if !hget(&et.member(b"REQ_TAG_LOOKUP"), &lc_tag).is_true() {
                    continue;
                }
            }
            // (a preview can have many megabytes: print it without another copy)
            if let (true, Scalar::ScalarRef(data)) = (raw, &val) {
                if data.borrow().ref_type().is_none() {
                    self.stdout.extend_from_slice(&data.borrow().to_bytes());
                    continue;
                }
            }
            let Some(val) = self.printed_value(val)? else {
                continue;
            };
            // write binary output
            if raw {
                self.stdout.extend_from_slice(&val.to_bytes());
                continue;
            }
            // $tag =~ /^(.*?) ?\(/ and defined $$info{$1}
            let priority_tag = tag
                .iter()
                .position(|&b| b == b'(')
                .map(|open| tag[..open].strip_suffix(b" ").unwrap_or(&tag[..open]))
                .filter(|base| self.json && hget(&info, base).is_defined());
            let mut group = None;
            if let Some(show_group) = &self.show_group {
                let mut name = exiftool::get_groups(et, &tag, show_group)?;
                // look ahead to see if this tag may suppress a priority tag in
                // the same group, and if so suppress this tag instead
                if let Some(base) = priority_tag {
                    if name == exiftool::get_groups(et, base, show_group)? {
                        continue;
                    }
                }
                if name.is_empty() && self.json {
                    // if ($showGroup !~ /\b4\b/) { ... } elsif ($json and not $allGroup) { ... }
                    if !show_group.split(|&b| b == b':').any(|n| n == b"4") {
                        name = b"Unknown".to_vec();
                    } else if !self.all_group {
                        name = b"Copy0".to_vec();
                    }
                }
                if self.all_group {
                    group = Some(name);
                } else if last_group != name {
                    if self.json {
                        if !last_group.is_empty() {
                            self.stdout.extend_from_slice(b"\n  }");
                        }
                        if !last_group.is_empty() || comma {
                            self.stdout.push(b',');
                        }
                        let heading = [b"\n  \"", &name[..], b"\": {"].concat();
                        self.stdout.extend(heading);
                        comma = false;
                        no_dups.clear(); // allow duplicate names in different groups
                    } else {
                        self.stdout
                            .extend([b"---- ", &name[..], b" ----\n"].concat());
                    }
                    last_group = name;
                }
            } else if priority_tag.is_some() {
                // don't allow duplicates, but avoid suppressing the priority tag
                continue;
            }
            // get description if we need it (use tag name if $outFormat > 0)
            let desc = if self.out_format > 0 {
                tag_name.clone()
            } else {
                exiftool::get_description(et, &tag)?
            };
            if self.json {
                // my $tok = $allGroup ? "$group:$tagName" : $tagName;
                let tok = match group {
                    Some(group) => [&group[..], b":", &tag_name].concat(),
                    None => tag_name,
                };
                if !no_dups.insert(tok.clone()) {
                    continue;
                }
                if comma {
                    self.stdout.push(b',');
                }
                let key = [b"\n", ind, b"\"", &tok, b"\": "].concat();
                self.stdout.extend(key);
                format_json(&mut self.stdout, &val, ind, false, None, self.binary)?;
                comma = true;
                continue;
            }
            let val = clean_value(&val.to_bytes());
            let line = tag_line(self.out_format, group.as_deref(), &desc, &tag_name, &val);
            self.stdout.extend(line);
        }
        if self.json {
            if !last_group.is_empty() {
                self.stdout.extend_from_slice(b"\n  }");
            }
            self.stdout.extend_from_slice(b"\n}");
        }
        self.count += 1;
        Ok(())
    }

    /// GetImageInfo's value of a tag as it is printed, None for a tag it
    /// skips: with text output, structures and lists become strings.
    fn printed_value(&self, val: Scalar) -> Result<Option<Scalar>, PerlError> {
        if val.ref_type().is_none() {
            return Ok(val.is_defined().then_some(val));
        }
        let val = convert_binary(&val, self.binary); // convert SCALAR references
        if !val.is_defined() {
            return Ok(None);
        }
        if self.json || val.ref_type().is_none() {
            return Ok(Some(val));
        }
        if self.struct_opt {
            // serialize structure if necessary
            return Ok(Some(Scalar::Str(serialize_struct(&val, None)?)));
        }
        // $val = join defined $binSep ? $binSep : "\n", @$val;   (with -b)
        // $val = join $listSep, @$val;
        // (a reference in a string has its address, and undef warns)
        let items = aitems(&val);
        if val.ref_type() != Some("ARRAY")
            || items
                .iter()
                .any(|v| !v.is_defined() || v.ref_type().is_some())
        {
            return unsupported("a structure as text without -struct");
        }
        let items: Vec<Vec<u8>> = items.iter().map(|v| v.to_bytes().into_owned()).collect();
        let separator = match self.binary {
            BinaryOutput::Raw => &b"\n"[..],
            _ => b", ",
        };
        Ok(Some(Scalar::Str(items.join(separator))))
    }

    /// `PrintErrors($et, $info, $file)`: print the warnings and errors in
    /// `info` to stderr. Returns whether there was an Error.
    fn print_errors(&mut self, et: &ExifTool, info: &Scalar, file: &[u8]) -> bool {
        for tag in ["Warning", "Error"] {
            if !hget(info, tag.as_bytes()).is_true() {
                continue;
            }
            let mut keys = vec![tag.as_bytes().to_vec()];
            if exiftool::options_get(et, "Duplicates").is_true() {
                // push @keys, sort(grep /^$tag /, keys %$info)
                let prefix = format!("{tag} ").into_bytes();
                keys.extend(hkeys(info).into_iter().filter(|k| k.starts_with(&prefix)));
            }
            for key in keys {
                // Warn "$tag: $info->{$key} - $file\n";
                let text = hget(info, &key).to_bytes().into_owned();
                let line = [tag.as_bytes(), b": ", &text, b" - ", file, b"\n"];
                self.stderr.extend(line.concat());
            }
        }
        hget(info, b"Error").is_true()
    }

    /// `FileNotFound($file)`: a hint for the names the documentation uses.
    fn file_not_found(&mut self, file: &[u8]) {
        let (type_, name) = match file {
            b"DIR" => ("directory", "DIR"),
            b"FILE" => ("file", "FILE"),
            _ => return,
        };
        let warning =
            format!("You were meant to enter any valid {type_} name, not \"{name}\" literally.\n");
        self.stderr.extend(warning.into_bytes());
    }
}

/// The script's `-api OPT[[^]=[VAL]]`, for the API options ported here.
fn api_option(et: &mut ExifTool, opt: &[u8]) -> Result<(), PerlError> {
    // my $val = ($opt =~ s/=(.*)//s) ? $1 : 1;
    let (name, val) = match opt.iter().position(|&b| b == b'=') {
        Some(eq) => (&opt[..eq], Scalar::from(&opt[eq + 1..])),
        None => (opt, Scalar::Int(1)),
    };
    // empty string means an undefined value unless ^= is used:
    // $val = undef unless $opt =~ s/\^$// or length $val;
    let (name, val) = match name.strip_suffix(b"^") {
        Some(name) => (name, val),
        None if val.to_bytes().is_empty() => (name, Scalar::Undef),
        None => (name, val),
    };
    for option in [
        "Struct",
        "KeepUTCTime",
        "ExtendedXMP",
        "Filter",
        "RequestTags",
        "ImageHashType",
        "ImageHashProgress",
        "Geolocation",
        "QuickTimeUTC",
    ] {
        if name.eq_ignore_ascii_case(option.as_bytes()) {
            return exiftool::options_set(et, option, val);
        }
    }
    Err(PerlError::Unsupported(format!(
        "exiftool -api option {:?}",
        String::from_utf8_lossy(name)
    )))
}

/// ExifTool.pm's config loading at module load time: a readable
/// `.ExifTool_config` in `$ENV{EXIFTOOL_HOME} || $ENV{HOME} ||
/// $ENV{HOMEDRIVE}.$ENV{HOMEPATH} || '.'`. (Perl then also tries the
/// directory of the `exiftool` script, which is the caller's to check: the
/// engine has no script directory.)
fn config_file_exists() -> bool {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = var("EXIFTOOL_HOME").or_else(|| var("HOME")).or_else(|| {
        let mut h = var("HOMEDRIVE").unwrap_or_default();
        h.push(var("HOMEPATH").unwrap_or_default());
        (!h.is_empty()).then_some(h)
    });
    let home = home.unwrap_or_else(|| ".".into());
    // -r $file
    std::fs::File::open(std::path::Path::new(&home).join(".ExifTool_config")).is_ok()
}

/// `EscapeJSON($str, $quote)`: a JSON boolean or number is printed bare
/// unless `quote` is set; anything else becomes a quoted string with `"`,
/// `\`, tab, newline and carriage return escaped, NULs removed, other
/// control characters as `\uXXXX`, and invalid UTF-8 bytes replaced by `?`.
/// With `-b`, a string that isn't valid UTF-8 is printed in base64 instead.
pub fn escape_json(s: &[u8], quote: bool, binary: BinaryOutput) -> Vec<u8> {
    if !quote {
        // return lc($str) if $str =~ /^(true|false)$/i and $json < 2;
        if matches_to_dollar(s, |t| {
            t.eq_ignore_ascii_case(b"true") || t.eq_ignore_ascii_case(b"false")
        }) {
            return s.to_ascii_lowercase();
        }
        // return $str if $str =~ /^-?(\d|[1-9]\d{1,14})(\.\d{1,16})?(e[-+]?\d{1,3})?$/i;
        if matches_to_dollar(s, is_json_number) {
            return s.to_vec();
        }
    }
    // encode JSON string in base64 if necessary
    // if ($json < 2 and defined $binaryOutput and Image::ExifTool::IsUTF8(\$str) < 0) {
    if binary == BinaryOutput::Encoded && is_utf8(s) < 0 {
        return [&b"\"base64:"[..], &encode_base64(s), b"\""].concat();
    }
    let mut out = Vec::with_capacity(s.len() + 2);
    for &b in s {
        // $str =~ s/(["\t\n\r\\])/\\$jsonChar{$1}/sg;
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\t' => out.extend_from_slice(b"\\t"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            // $str =~ tr/\0//d;
            0 => {}
            // $str =~ s/([\0-\x1f\x7f])/sprintf("\\u%.4X",ord $1)/sge;
            0x01..=0x1f | 0x7f => out.extend_from_slice(format!("\\u{:04X}", b).as_bytes()),
            _ => out.push(b),
        }
    }
    // Image::ExifTool::XMP::FixUTF8(\$str) unless $altEnc;
    fix_utf8(&mut out, None);
    let mut quoted = Vec::with_capacity(out.len() + 2);
    quoted.push(b'"');
    quoted.extend_from_slice(&out);
    quoted.push(b'"');
    quoted
}

/// Perl's `/^...$/` without `/m`: `$` matches at the end or before a final
/// newline, so `core` may match the whole string or all but a trailing
/// `"\n"`.
fn matches_to_dollar(s: &[u8], core: impl Fn(&[u8]) -> bool) -> bool {
    core(s) || (s.last() == Some(&b'\n') && core(&s[..s.len() - 1]))
}

/// The whole of `s` matches `-?(\d|[1-9]\d{1,14})(\.\d{1,16})?(e[-+]?\d{1,3})?`
/// case-insensitively. Each part must take its whole run of digits, since
/// what may follow a part is never a digit.
fn is_json_number(s: &[u8]) -> bool {
    let digits = |from: usize| s[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let mut i = usize::from(s.first() == Some(&b'-'));
    let int_len = digits(i);
    if !(int_len == 1 || (2..=15).contains(&int_len) && s[i] != b'0') {
        return false;
    }
    i += int_len;
    if s.get(i) == Some(&b'.') {
        let frac_len = digits(i + 1);
        if !(1..=16).contains(&frac_len) {
            return false;
        }
        i += 1 + frac_len;
    }
    if matches!(s.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(s.get(i), Some(b'-' | b'+')) {
            i += 1;
        }
        let exp_len = digits(i);
        if !(1..=3).contains(&exp_len) {
            return false;
        }
        i += exp_len;
    }
    i == s.len()
}

/// `FormatJSON($fp, $val, $ind, $quote)`: print a value, array or hash.
/// Arrays print on one line; each hash key starts a new line indented by
/// `ind` plus two spaces. `list_sep` is `$listSep` when `$joinLists` is set
/// (the `-sep` option): an array of plain values then prints as one joined
/// string. A scalar or code reference prints as `"<err>"`, as in Perl
/// (`ConvertBinary` removes scalar references first).
///
/// An undef value, which Perl prints as `""` after a "Use of uninitialized
/// value" warning on stderr, returns [`PerlError::Unsupported`] because the
/// warning is not reproduced.
pub fn format_json(
    out: &mut Vec<u8>,
    val: &Scalar,
    ind: &[u8],
    quote: bool,
    list_sep: Option<&[u8]>,
    binary: BinaryOutput,
) -> Result<(), PerlError> {
    match val {
        Scalar::Undef => Err(PerlError::Unsupported(
            "undef value in JSON output (Perl warns on stderr)".into(),
        )),
        Scalar::ArrayRef(items) => {
            let items = items.borrow();
            if let Some(sep) = list_sep {
                if items.first().and_then(Scalar::ref_type).is_none() {
                    if items.iter().any(|v| !v.is_defined()) {
                        return Err(PerlError::Unsupported(
                            "undef list item in JSON output (Perl warns on stderr)".into(),
                        ));
                    }
                    let joined = crate::perl::join(&Scalar::from(sep), &items);
                    out.extend_from_slice(&escape_json(&joined.to_bytes(), quote, binary));
                    return Ok(());
                }
            }
            out.push(b'[');
            for (k, item) in items.iter().enumerate() {
                if k > 0 {
                    out.push(b',');
                }
                format_json(out, item, ind, quote, list_sep, binary)?;
            }
            out.push(b']');
            Ok(())
        }
        Scalar::HashRef(hash) => {
            let hash = hash.borrow();
            let mut inner = ind.to_vec();
            inner.extend_from_slice(b"  ");
            out.push(b'{');
            for (k, key) in ordered_keys(&hash)?.iter().enumerate() {
                if k > 0 {
                    out.push(b',');
                }
                out.push(b'\n');
                out.extend_from_slice(&inner);
                out.extend_from_slice(&escape_json(key, true, binary));
                out.extend_from_slice(b": ");
                let value = hash.get(key).cloned().unwrap_or(Scalar::Undef);
                format_json(out, &value, &inner, quote, list_sep, binary)?;
            }
            out.push(b'\n');
            out.extend_from_slice(ind);
            out.push(b'}');
            Ok(())
        }
        Scalar::ScalarRef(_) | Scalar::CodeRef(_) => {
            out.extend_from_slice(b"\"<err>\"");
            Ok(())
        }
        _ => {
            out.extend_from_slice(&escape_json(&val.to_bytes(), quote, binary));
            Ok(())
        }
    }
}

/// `ConvertBinary($obj)`: a scalar reference (binary data) becomes what
/// `binary` asks for. Without `-b` that is `"(Binary data N bytes, use -b
/// option to extract)"`, or, when it already holds `"Binary data N bytes"`,
/// that text in parentheses with the same suffix. Undef means that the tag
/// isn't wanted. Hashes and arrays are converted in place, as Perl's aliasing
/// does, so the caller's structure changes too.
pub fn convert_binary(obj: &Scalar, binary: BinaryOutput) -> Scalar {
    const SUFFIX: &[u8] = b", use -b option to extract)";
    match obj {
        Scalar::HashRef(hash) => {
            for value in hash.borrow_mut().values_mut() {
                if value.ref_type().is_some() {
                    *value = convert_binary(value, binary);
                    if !value.is_defined() {
                        return Scalar::Undef;
                    }
                }
            }
            obj.clone()
        }
        Scalar::ArrayRef(items) => {
            for value in items.borrow_mut().iter_mut() {
                if value.ref_type().is_some() {
                    *value = convert_binary(value, binary);
                    if !value.is_defined() {
                        return Scalar::Undef;
                    }
                }
            }
            obj.clone()
        }
        // (`ref` of a reference to a reference is REF, not SCALAR)
        Scalar::ScalarRef(data) if data.borrow().ref_type().is_none() => {
            let data = data.borrow();
            match binary {
                BinaryOutput::Placeholder => {}
                BinaryOutput::Raw => return data.clone(),
                BinaryOutput::Encoded => {
                    // encode in base64 if necessary (0xf7 allows for up to
                    // 21-bit UTF-8 code space)
                    // if ($json == 1 and ($obj =~ /[^\x09\x0a\x0d\x20-\x7e\x80-\xf7]/ or
                    //                     Image::ExifTool::IsUTF8(\$obj) < 0))
                    let bytes = data.to_bytes();
                    let is_text =
                        |b: &u8| matches!(b, b'\t' | b'\n' | b'\r' | 0x20..=0x7e | 0x80..=0xf7);
                    if bytes.iter().all(is_text) && is_utf8(&bytes) >= 0 {
                        return data.clone();
                    }
                    return Scalar::Str([&b"base64:"[..], &encode_base64(&bytes)].concat());
                }
                BinaryOutput::Omitted => return Scalar::Undef,
            }
            let data = data.to_bytes();
            let mut s = Vec::new();
            // if ($$obj =~ /^Binary data \d+ bytes$/)
            if matches_to_dollar(&data, is_binary_data_placeholder) {
                s.push(b'(');
                s.extend_from_slice(&data);
            } else {
                s.extend_from_slice(format!("(Binary data {} bytes", data.len()).as_bytes());
            }
            s.extend_from_slice(SUFFIX);
            Scalar::Str(s)
        }
        _ => obj.clone(),
    }
}

/// `Binary data \d+ bytes`, the whole string.
fn is_binary_data_placeholder(s: &[u8]) -> bool {
    let Some(rest) = s.strip_prefix(b"Binary data ") else {
        return false;
    };
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && &rest[digits..] == b" bytes"
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `exiftool_main`'s Unsupported reason for `-j -struct -G ARGS Canon.jpg`.
    fn unsupported(args: &[&str]) -> String {
        let mut argv: Vec<&[u8]> = vec![b"-j", b"-struct", b"-G"];
        argv.extend(args.iter().map(|a| a.as_bytes()));
        argv.push(b"Canon.jpg");
        match exiftool_main(&argv) {
            Err(PerlError::Unsupported(why)) => why,
            other => panic!("{args:?}: {other:?}"),
        }
    }

    /// A relative file name that looks like a group-qualified tag is a file.
    #[test]
    fn group_tag_shaped_file_name_is_a_file() {
        let output = exiftool_main(&[b"-j", b"-MakerNotes:MacroMode", b"Foo:Bar"]);
        let output = output.expect("native");
        assert_eq!(output.stdout, b"");
        assert_eq!(output.stderr, b"Error: File not found - Foo:Bar\n");
        assert_eq!(output.exit_status, 1);
    }

    /// The `Struct` option's value 2.
    #[test]
    fn other_struct_values_are_unsupported() {
        assert_eq!(
            unsupported(&["-api", "Struct=2"]),
            "Struct option other than 1"
        );
    }

    /// API options that aren't ported, `-x` and `-api` as the last argument
    /// or with an empty one, `-fast` levels above 1, and an exclusion of
    /// everything (ExifTool: "All tags excluded -- nothing to do.").
    #[test]
    fn unported_option_values_are_unsupported() {
        for (args, why) in [
            (&["-api", "Lang=de"][..], r#"exiftool -api option "Lang""#),
            (&["-api", ""], r#"exiftool -api option """#),
            (&["-fast2"], "exiftool option -fast2"),
            (&["-l"], "exiftool option -l"),
            (&["--"], "exiftool option --"),
            (&["-COMMON_ARGS"], "exiftool option -common_args"),
            (&["-x", "ALL:all"], "all tags excluded (an error on stderr)"),
        ] {
            assert_eq!(unsupported(args), why, "{args:?}");
        }
        for (option, why) in [
            ("-api", r#"exiftool -api option """#),
            ("-x", "-x without a tag (an error on stderr)"),
        ] {
            let result = exiftool_main(&[b"Canon.jpg", option.as_bytes()]);
            assert!(
                matches!(&result, Err(PerlError::Unsupported(w)) if w == why),
                "{option}: {result:?}"
            );
        }
    }

    /// `-xpath` as the first argument, which the script's BEGIN block takes:
    /// `exiftool -xpath -j Canon.jpg` prints every tag. (Anywhere else it is a
    /// tag, and Canon.jpg has none of that name.)
    #[test]
    fn leading_xpath_is_an_option() {
        for option in ["-xpath", "-XPath"] {
            let result = exiftool_main(&[option.as_bytes(), b"-j", b"Canon.jpg"]);
            assert!(
                matches!(&result, Err(PerlError::Unsupported(w)) if w == "exiftool option -xpath"),
                "{option}: {result:?}"
            );
        }
    }

    /// Arguments the script reads as options although they look like
    /// group-qualified tags: `-G1:5` (`/^(g)(roupHeadings|roupNames)?([\d:]*)$/i`)
    /// and `-progress:...` (`/^progress(\d*)(:.*)?$/i`). Families 5 and 6, and
    /// one family with a leading zero, are not ported.
    #[test]
    fn options_with_a_colon_are_unsupported() {
        for arg in [
            "-G1:5",
            "-g:6",
            "-groupNames5",
            "-G02",
            "-progress:x",
            "-Progress10:a:b",
        ] {
            assert_eq!(unsupported(&[arg]), format!("exiftool option {arg}"));
        }
    }

    /// An MWG tag makes the script load the MWG module, which is not ported.
    #[test]
    fn mwg_tag_is_unsupported() {
        for arg in ["-MWG:Description", "-XMP:1mwg:Keywords"] {
            assert_eq!(unsupported(&[arg]), format!("exiftool MWG tag {arg}"));
        }
    }

    /// A trailing newline, one character (ExifTool: "Unknown option -?"),
    /// STDIN, an assignment, a redirection and a name with a character no tag
    /// name has (ExifTool: "Invalid TAG name").
    #[test]
    fn other_tag_arguments_are_unsupported() {
        for arg in [
            "-MakerNotes:MacroMode\n",
            "-?",
            "-",
            "-Make=x",
            "-Make<Model",
            "-Ma.ke",
        ] {
            assert_eq!(unsupported(&[arg]), format!("exiftool option or tag {arg}"));
        }
    }
}
