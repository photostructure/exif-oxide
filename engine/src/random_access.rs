//! Ports of subs from `lib/File/RandomAccess.pm`, in source order.
//!
//! ExifTool reads files through a `File::RandomAccess` object. This is the
//! file-handle mode (`TESTED` 1), where Perl's `seek`, `tell`, `read` and
//! `<$fp>` do the work on a regular file, and scalar data, which reads and
//! seeks the same way unless `NoBuffer` is set. The buffered mode for pipes,
//! `Purge`, `Slurp` and `DEBUG` are not ported; nothing on the ported read
//! path needs them.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom};

use crate::reader::{new_data_pt, DataPt};

/// A `File::RandomAccess` object over an open file.
#[derive(Debug)]
pub struct RandomAccess {
    file: BufReader<Source>,
    pos: u64,
    error: Option<io::Error>,
    /// `$$raf{NoBuffer}`: scalar data can't seek backwards. (A regular file
    /// is not affected.)
    pub(crate) no_buffer: bool,
}

/// What `new` is given: a file, or a reference to a scalar.
#[derive(Debug)]
enum Source {
    File(File),
    /// The scalar, shared with whoever holds the reference, and the read
    /// position in it. (A change to bytes that `file` has buffered already
    /// isn't seen; nothing changes data that is being read.)
    Data(DataPt, u64),
}

impl Source {
    fn len(&self) -> io::Result<u64> {
        match self {
            Source::File(file) => Ok(file.metadata()?.len()),
            Source::Data(data, _) => Ok(data.borrow().len() as u64),
        }
    }
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Source::File(file) => file.read(buf),
            Source::Data(data, pos) => {
                let data = data.borrow();
                let mut rest = data.get(*pos as usize..).unwrap_or_default();
                let n = rest.read(buf)?;
                *pos += n as u64;
                Ok(n)
            }
        }
    }
}

impl Seek for Source {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            Source::File(file) => file.seek(pos),
            Source::Data(data, now) => {
                let data = data.borrow();
                let mut cursor = Cursor::new(&data[..]);
                cursor.set_position(*now);
                *now = cursor.seek(pos)?;
                Ok(*now)
            }
        }
    }
}

impl RandomAccess {
    /// `new`: a reader positioned at the start of `file`.
    pub fn new(file: File) -> RandomAccess {
        RandomAccess::from_source(Source::File(file))
    }

    /// `new` with a scalar reference: a reader positioned at the start of
    /// `data`.
    pub fn from_data(data: Vec<u8>) -> RandomAccess {
        RandomAccess::from_data_pt(new_data_pt(data))
    }

    /// `new` with a scalar reference that someone else holds too: the data
    /// isn't copied.
    pub fn from_data_pt(data: DataPt) -> RandomAccess {
        RandomAccess::from_source(Source::Data(data, 0))
    }

    fn from_source(source: Source) -> RandomAccess {
        RandomAccess {
            file: BufReader::new(source),
            pos: 0,
            error: None,
            no_buffer: false,
        }
    }

    /// `$$raf{ERROR}`: the last read error. The call that failed returned 0,
    /// as at the end of the file.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// `Tell`
    pub fn tell(&self) -> u64 {
        self.pos
    }

    /// `Seek($num, $whence)`: whence 0 from the start, 1 from the current
    /// position, 2 from the end. False (and no move) when the file can't
    /// seek there, for one because the position would be negative.
    pub fn seek(&mut self, num: i64, whence: u8) -> bool {
        let from = match whence {
            0 => 0,
            1 => self.pos as i64,
            2 => match self.file.get_ref().len() {
                Ok(len) => len as i64,
                Err(e) => {
                    self.error = Some(e);
                    return false;
                }
            },
            _ => unreachable!("Seek whence {whence}"),
        };
        let Some(new_pos) = from.checked_add(num).filter(|&p| p >= 0) else {
            return false;
        };
        if self.no_buffer
            && matches!(self.file.get_ref(), Source::Data(..))
            && new_pos < self.pos as i64
        {
            return false;
        }
        // (seek_relative keeps the buffer when the position is inside it)
        if self.file.seek_relative(new_pos - self.pos as i64).is_err() {
            return false;
        }
        self.pos = new_pos as u64;
        true
    }

    /// `Read($buff, $len)`: up to `len` bytes from the current position into
    /// `buff` (replacing it); the number of bytes read. A negative length
    /// reads nothing.
    pub fn read(&mut self, buff: &mut Vec<u8>, len: i64) -> usize {
        buff.clear();
        if len <= 0 {
            return 0;
        }
        let result = (&mut self.file).take(len as u64).read_to_end(buff);
        self.done(buff, result)
    }

    /// `ReadLine($buff)` with `$/` set to `separator`: the bytes up to and
    /// including the next separator, or to the end of the file; 0 at the end.
    pub fn read_line(&mut self, buff: &mut Vec<u8>, separator: &[u8]) -> usize {
        buff.clear();
        let last = *separator.last().expect("a separator");
        let result = loop {
            match self.file.read_until(last, buff) {
                Ok(n) if n > 0 && !buff.ends_with(separator) => {}
                result => break result,
            }
        };
        self.done(buff, result)
    }

    /// Account for the bytes a read put in `buff`, or for its error.
    fn done(&mut self, buff: &mut Vec<u8>, result: io::Result<usize>) -> usize {
        if let Err(e) = result {
            self.error = Some(e);
            buff.clear();
        }
        self.pos += buff.len() as u64;
        buff.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icc_profile_tests::Scratch;

    // The same calls on the same 9 bytes in Perl give these results and
    // positions: `my $r = File::RandomAccess->new(\*F); local $/ = "\xff";
    // $r->ReadLine($b), $r->Tell`, ... and `$/ = "cd"` for the last. So do
    // they with `new(\$data)`.
    #[test]
    fn reads_and_seeks_like_perl() {
        let bytes = b"ab\xff\xffcd\xffef";
        let scratch = Scratch::new();
        let file = scratch.write("bytes", bytes);
        reads_and_seeks(RandomAccess::new(File::open(file).expect("scratch file")));
        reads_and_seeks(RandomAccess::from_data(bytes.to_vec()));
    }

    fn reads_and_seeks(mut raf: RandomAccess) {
        let mut b = Vec::new();
        for (line, pos) in [
            (&b"ab\xff"[..], 3),
            (b"\xff", 4),
            (b"cd\xff", 7),
            (b"ef", 9),
            (b"", 9),
        ] {
            assert_eq!(raf.read_line(&mut b, b"\xff"), line.len());
            assert_eq!((&b[..], raf.tell()), (line, pos));
        }
        assert!(!raf.seek(-1, 0));
        assert_eq!(raf.tell(), 9);
        assert!(raf.seek(3, 0));
        assert_eq!((raf.read(&mut b, 4), &b[..]), (4, &b"\xffcd\xff"[..]));
        assert!(raf.seek(-2, 1));
        assert_eq!((raf.read(&mut b, 99), &b[..]), (4, &b"d\xffef"[..]));
        assert_eq!((raf.read(&mut b, 1), &b[..]), (0, &b""[..]));
        assert!(raf.seek(5, 2));
        assert_eq!((raf.tell(), raf.read(&mut b, 2)), (14, 0));
        assert!(raf.seek(-3, 2));
        assert_eq!((raf.read(&mut b, -1), raf.tell()), (0, 6));
        assert_eq!((raf.read(&mut b, 2), &b[..]), (2, &b"\xffe"[..]));
        assert!(raf.seek(0, 0));
        assert_eq!(raf.read_line(&mut b, b"cd"), 6);
        assert_eq!((&b[..], raf.tell()), (&b"ab\xff\xffcd"[..], 6));
        assert!(raf.error().is_none());
    }

    // `my $r = File::RandomAccess->new(\"abcdef"); $$r{NoBuffer} = 1;` in
    // Perl gives these results and positions.
    #[test]
    fn unbuffered_data_seeks_forwards_only() {
        let mut raf = RandomAccess::from_data(b"abcdef".to_vec());
        raf.no_buffer = true;
        for (num, whence, result, pos) in [
            (2, 0, true, 2),
            (1, 0, false, 2),
            (2, 0, true, 2),
            (-1, 1, false, 2),
            (1, 1, true, 3),
            (-6, 2, false, 3),
            (0, 2, true, 6),
            (9, 0, true, 9),
        ] {
            assert_eq!((raf.seek(num, whence), raf.tell()), (result, pos));
        }
        assert_eq!(raf.read(&mut Vec::new(), 1), 0);
    }

    // The reader refers to the scalar and doesn't copy it:
    // `my $d = "abcdef"; my $r = File::RandomAccess->new(\$d); $d = "uvwxyz";
    // $r->Read(my $b, 2)` reads "uv" in Perl.
    #[test]
    fn data_is_shared() {
        let data = new_data_pt(b"abcdef".to_vec());
        let mut raf = RandomAccess::from_data_pt(data.clone());
        *data.borrow_mut() = b"uvwxyz".to_vec();
        let mut b = Vec::new();
        assert_eq!((raf.read(&mut b, 2), &b[..]), (2, &b"uv"[..]));
    }
}
