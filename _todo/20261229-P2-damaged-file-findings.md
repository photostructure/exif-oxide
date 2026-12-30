# Damaged images: what differs from ExifTool

`tools/perl-differential/damage-compare.pl` compared damaged copies of every
image in ExifTool's `t/images` that the read engine answers when intact: 80 of
194 under `-j -struct -G -all` ("all") and 72 under `photostructure_argv`
("ps"). The engine code is that of commit 0ab60eb4, in a debug and a release
build, against vendored ExifTool 13.59 on Perl 5.40.2.

In 199,074 compares (a copy under one command), both builds gave the same
answers, and:

| Result | Count |
| --- | --- |
| Wrong values | 1 cause, 26 compares (13 copies, each under both commands) |
| Panics, and exits without an answer | 0 |
| Over 20 s or 1 GB where ExifTool wasn't | 0 |
| Different only in tag order, or only in a session | 0 |
| Debug and release answers that differ | 0 |

Two more behaviors, on files that ExifTool itself can't answer, are at the end.

## Wrong values

### 1. "... is not a structure!" names whichever structure comes first

- Images: `XMP3.xmp` (7 copies) and `XMP.xml` (6 copies), under both commands.
- Smallest changes, one byte each (offset, old bytes, new bytes):

  | Image | Change | Engine (`<`) | ExifTool (`>`) |
  | --- | --- | --- | --- |
  | `XMP3.xmp` | 1303, `70`, `60` | `"ExifTool:Warning": "Programmer is not a structure! [x4]"` | `"ExifTool:Warning": "Tester is not a structure! [x4]"` |
  | `XMP3.xmp` | 1158, `3e`, `ff` | the same | the same |
  | `XMP.xml` | 166, `68`, `78` | `"ExifTool:Warning": "AFAreaMode is not a structure!"` | `"ExifTool:Warning": "ImageAdjustment is not a structure!"` |

- Perl: `RestoreStruct` in `XMPStruct.pl` (line 731), which walks
  `keys %{$$et{TAG_INFO}}`. Rust: `rebuild_structs` in
  `engine/src/xmpstruct.rs` (line 359).
- Cause: after the damage, several properties with fields have an entry in the
  tag table that isn't a structure, so each of them gets this warning. (In
  `XMP3.xmp`, stray text makes them simple tags first; in `XMP.xml`, the address
  of the `et` namespace is wrong, so its properties are read as fields.) Without `-a` only the first is printed, and the first
  depends on Perl's hash order. ExifTool alone, on the `XMP3.xmp` copy
  `1302:3c=`, names Tester, Supervisor or Programmer as `PERL_HASH_SEED` goes
  from 0 to 7. The port walks the keys in byte order (`hkeys`) and prints the first. The
  comment above its loop lists the results that depend on the order and says
  that all are `Unsupported`; this one is missing.
- Possible fix, not made here: `Unsupported` when this warning would be given
  for structures with different names in one file. One name, however often, has
  one result.

```bash
perl tools/perl-differential/damage-compare.pl --engine target/debug/exif-oxide \
  --edit 1303:70=60 third-party/exiftool/t/images/XMP3.xmp
perl tools/perl-differential/damage-compare.pl --engine target/debug/exif-oxide \
  --edit 1158:3e=ff third-party/exiftool/t/images/XMP3.xmp
perl tools/perl-differential/damage-compare.pl --engine target/debug/exif-oxide \
  --edit 166:68=78 third-party/exiftool/t/images/XMP.xml
```

ExifTool's name can be another one on another build of Perl.

## Crashes

None.

## Hangs

None where ExifTool answers. See 2 below for one that both have.

## The rest: ExifTool gives no answer either

ExifTool ran over a limit or exited in 38 compares. The engine answered
`Unsupported` in 32 of them. The other six are three copies of
`PLIST-bin.plist`, under both commands:

### 2. A dictionary that holds itself twice runs without an end

- Changes: 22, `1516`, `0000`; and 20, `1011151617181958`,
  `0000000000000001`.
- Both programs pass 20 s or 1 GB, and which limit comes first varies. With a limit of 6 GB
  instead, the kernel stopped one of the two builds for lack of memory within
  55 s.
- Perl: `ExtractObject` in `PLIST.pm`. Rust: `extract_object` and
  `extract_dict` in `engine/src/plist.rs`.
- Cause, from reading both and not from a profile: two values of the top
  dictionary become references to it. ExifTool stops a branch when the tag's ID
  is longer than 1000 characters. The engine also stops at 100 nested calls,
  where Perl would warn. With keys of about 10 characters the first limit comes
  before the second, so the work doubles at each of about 90 levels.
- The port is faithful, so this isn't a wrong answer. But a caller must be able
  to stop the engine as it stops ExifTool, by time and by memory. If the engine
  is to run inside another program, it needs a limit of its own that ends in
  `Unsupported`.

```bash
perl tools/perl-differential/damage-compare.pl --engine target/release/exif-oxide \
  --edit 22:1516=0000 third-party/exiftool/t/images/PLIST-bin.plist
```

### 3. The engine answers where Perl runs out of memory

- Change: 329, `00`, `ff`, the second byte of the 8-byte count of objects.
- The engine prints `"ExifTool:Error": "Error reading binary PLIST file"`.
  ExifTool prints `Out of memory in perl:util:safesysrealloc` on stderr and
  exits with status 1, which also ends a `-stay_open` session.
- Perl: `ProcessBinaryPLIST` in `PLIST.pm` (line 432) reads a table of the
  declared size into `$buff`. Rust: `read_binary_plist` in
  `engine/src/plist.rs` (line 519), whose `RandomAccess` read allocates nothing
  for a size past the end of the file.
- It is the answer that ExifTool gives when the size is wrong but fits in
  memory, so whether this needs `Unsupported` is the owner's choice.

```bash
perl tools/perl-differential/damage-compare.pl --engine target/debug/exif-oxide \
  --edit 329:00=ff third-party/exiftool/t/images/PLIST-bin.plist
```

## Counts

Seed 1 made 200 copies of each image and seed 2 made 1000, besides those cut
short at each of the first 64 bytes. An image can have fewer: some cuts fall in
the first 64 bytes again, and `JXL.jxl` is only 22 bytes long. The numbers are the same
for the debug and the release build. The other columns that the tool prints
(order, session, session-order, crash, slow, large, builds) are 0 in every row.
"ExifTool failed" counts copies on which ExifTool exited, or ran over 20 s or
1 GB.

### all: `-j -struct -G -all`

| Type | Images | Seed 1: identical | Unsupported | Different | ExifTool failed | Seed 2: identical | Unsupported | Different | ExifTool failed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| aae | 1 | 147 | 114 | 0 | 0 | 715 | 330 | 0 | 0 |
| avi | 2 | 511 | 14 | 0 | 0 | 2091 | 16 | 0 | 0 |
| bmp | 1 | 259 | 3 | 0 | 0 | 1047 | 3 | 0 | 0 |
| cr2 | 1 | 261 | 3 | 0 | 0 | 1060 | 3 | 0 | 0 |
| cr3 | 1 | 264 | 0 | 0 | 0 | 1064 | 0 | 0 | 0 |
| dng | 1 | 259 | 5 | 0 | 0 | 1049 | 14 | 0 | 0 |
| fpf | 1 | 238 | 23 | 0 | 0 | 1024 | 23 | 0 | 0 |
| gif | 1 | 256 | 7 | 0 | 0 | 1051 | 7 | 0 | 0 |
| heic | 1 | 259 | 0 | 0 | 0 | 1038 | 1 | 0 | 0 |
| inx | 1 | 203 | 61 | 0 | 0 | 990 | 72 | 0 | 0 |
| j2c | 1 | 259 | 0 | 0 | 0 | 1039 | 0 | 0 | 0 |
| jp2 | 1 | 263 | 0 | 0 | 0 | 1057 | 0 | 0 | 0 |
| jpg | 36 | 9439 | 17 | 0 | 0 | 37906 | 89 | 0 | 2 |
| jxl | 1 | 169 | 3 | 0 | 0 | 719 | 8 | 0 | 0 |
| m4a | 1 | 264 | 0 | 0 | 0 | 1060 | 1 | 0 | 0 |
| mkv | 1 | 258 | 0 | 0 | 0 | 1033 | 0 | 0 | 0 |
| mov | 1 | 264 | 0 | 0 | 0 | 1057 | 3 | 0 | 0 |
| mrw | 1 | 263 | 0 | 0 | 0 | 1058 | 0 | 0 | 0 |
| mts | 1 | 262 | 0 | 0 | 0 | 1053 | 0 | 0 | 0 |
| nef | 1 | 260 | 4 | 0 | 0 | 1054 | 8 | 0 | 0 |
| plist | 2 | 392 | 122 | 0 | 1 | 1711 | 336 | 0 | 16 |
| png | 1 | 253 | 6 | 0 | 0 | 1031 | 6 | 0 | 0 |
| raf | 1 | 183 | 80 | 0 | 1 | 831 | 233 | 0 | 0 |
| rw2 | 1 | 260 | 4 | 0 | 0 | 1058 | 5 | 0 | 0 |
| svg | 1 | 147 | 116 | 0 | 0 | 731 | 326 | 0 | 0 |
| tif | 2 | 523 | 4 | 0 | 0 | 2115 | 4 | 0 | 0 |
| wav | 1 | 245 | 5 | 0 | 0 | 969 | 5 | 0 | 0 |
| webp | 1 | 254 | 5 | 0 | 0 | 1024 | 13 | 0 | 0 |
| wmv | 1 | 257 | 7 | 0 | 0 | 1056 | 7 | 0 | 0 |
| x3f | 2 | 518 | 8 | 0 | 0 | 2104 | 11 | 0 | 0 |
| xml | 1 | 147 | 117 | 0 | 0 | 740 | 316 | 6 | 0 |
| xmp | 10 | 1518 | 1105 | 3 | 0 | 7299 | 3242 | 4 | 0 |
| total | 80 | 19055 | 1833 | 3 | 2 | 78834 | 5082 | 10 | 18 |

### ps: `photostructure_argv`

| Type | Images | Seed 1: identical | Unsupported | Different | ExifTool failed | Seed 2: identical | Unsupported | Different | ExifTool failed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| aae | 1 | 147 | 114 | 0 | 0 | 715 | 330 | 0 | 0 |
| avi | 2 | 511 | 14 | 0 | 0 | 2091 | 16 | 0 | 0 |
| bmp | 1 | 259 | 3 | 0 | 0 | 1047 | 3 | 0 | 0 |
| cr2 | 1 | 261 | 3 | 0 | 0 | 1060 | 3 | 0 | 0 |
| cr3 | 1 | 264 | 0 | 0 | 0 | 1064 | 0 | 0 | 0 |
| dng | 1 | 259 | 5 | 0 | 0 | 1049 | 14 | 0 | 0 |
| fpf | 1 | 238 | 23 | 0 | 0 | 1024 | 23 | 0 | 0 |
| gif | 1 | 256 | 7 | 0 | 0 | 1051 | 7 | 0 | 0 |
| heic | 1 | 259 | 0 | 0 | 0 | 1038 | 1 | 0 | 0 |
| inx | 1 | 203 | 61 | 0 | 0 | 990 | 72 | 0 | 0 |
| j2c | 1 | 259 | 0 | 0 | 0 | 1039 | 0 | 0 | 0 |
| jp2 | 1 | 263 | 0 | 0 | 0 | 1057 | 0 | 0 | 0 |
| jpg | 30 | 7863 | 11 | 0 | 0 | 31575 | 55 | 0 | 0 |
| jxl | 1 | 169 | 3 | 0 | 0 | 719 | 8 | 0 | 0 |
| m4a | 1 | 264 | 0 | 0 | 0 | 1060 | 1 | 0 | 0 |
| mkv | 1 | 258 | 0 | 0 | 0 | 1033 | 0 | 0 | 0 |
| mov | 1 | 264 | 0 | 0 | 0 | 1057 | 3 | 0 | 0 |
| mrw | 1 | 263 | 0 | 0 | 0 | 1058 | 0 | 0 | 0 |
| mts | 1 | 262 | 0 | 0 | 0 | 1053 | 0 | 0 | 0 |
| plist | 2 | 392 | 122 | 0 | 1 | 1711 | 336 | 0 | 16 |
| png | 1 | 253 | 6 | 0 | 0 | 1031 | 6 | 0 | 0 |
| raf | 1 | 183 | 80 | 0 | 1 | 831 | 233 | 0 | 0 |
| rw2 | 1 | 260 | 4 | 0 | 0 | 1058 | 5 | 0 | 0 |
| svg | 1 | 147 | 116 | 0 | 0 | 731 | 326 | 0 | 0 |
| tif | 1 | 261 | 2 | 0 | 0 | 1056 | 2 | 0 | 0 |
| wav | 1 | 245 | 5 | 0 | 0 | 969 | 5 | 0 | 0 |
| webp | 1 | 254 | 5 | 0 | 0 | 1024 | 13 | 0 | 0 |
| wmv | 1 | 257 | 7 | 0 | 0 | 1056 | 7 | 0 | 0 |
| x3f | 2 | 518 | 8 | 0 | 0 | 2104 | 11 | 0 | 0 |
| xml | 1 | 147 | 117 | 0 | 0 | 740 | 316 | 6 | 0 |
| xmp | 10 | 1516 | 1107 | 3 | 0 | 7280 | 3261 | 4 | 0 |
| total | 72 | 16955 | 1823 | 3 | 2 | 70371 | 5057 | 10 | 16 |

## What this doesn't cover

- Images that the engine doesn't answer when intact (114 and 122 of 194), and
  answers that are `Unsupported`. Most damaged XMP, SVG, AAE and RAF copies end
  there, so a wrong value behind an `Unsupported` isn't seen.
- State carried from one image to another: each image has its own sessions. In
  them, its copies follow each other, and those after an unanswered file are
  compared too.
- Copies with more than one change.

## Run it again

```bash
cargo build --bin exif-oxide --features test-helpers
cargo build --release --bin exif-oxide --features test-helpers
for command in all ps; do
  perl tools/perl-differential/damage-compare.pl --command "$command" --seed 1 --copies 200 \
    --engine target/debug/exif-oxide --engine target/release/exif-oxide --out "/tmp/damage-$command"
done
```

The second run had `--seed 2 --copies 1000`. The exit status is 1 if there are
findings. `--out` keeps every one in `findings.jsonl`; `--edit EDIT IMAGE` runs
one again, and `--reduce` with it looks for a smaller change. Use Perl 5.40, which
the engine follows: 5.38 words some warnings on stderr in another way.
