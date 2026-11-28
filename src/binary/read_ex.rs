use std::io;

use crate::{
    errors::{DriverError, Error, Result},
    types::{StatBuffer, Unmarshal},
};

pub(crate) trait ReadEx {
    fn read_bytes(&mut self, rv: &mut [u8]) -> Result<()>;
    fn read_scalar<V>(&mut self) -> Result<V>
    where
        V: Copy + Unmarshal<V> + StatBuffer;
    fn read_string(&mut self) -> Result<String>;
    fn skip_string(&mut self) -> Result<()>;
    fn read_uvarint(&mut self) -> Result<u64>;
    /// Appends a string, read after its length, to `buffer`. On an error the
    /// buffer may hold part of it.
    fn read_str_onto(&mut self, buffer: &mut Vec<u8>) -> Result<()>;

    /// Whether String columns come as the end offsets of their rows, then
    /// all their bytes (`WITH_SIZE_STREAM`, revision 54492), instead of each
    /// string after its length.
    fn string_size_stream(&self) -> bool {
        false
    }

    /// Sets that and returns what it was. Only a [`ColumnReader`] keeps it; any
    /// other reader reads strings after their lengths.
    fn set_string_size_stream(&mut self, _on: bool) -> bool {
        false
    }
}

/// A reader of column data that knows the layout of its String columns.
pub(crate) struct ColumnReader<'a, R: ?Sized> {
    inner: &'a mut R,
    string_size_stream: bool,
}

impl<'a, R: ReadEx + ?Sized> ColumnReader<'a, R> {
    pub(crate) fn new(inner: &'a mut R, string_size_stream: bool) -> Self {
        ColumnReader {
            inner,
            string_size_stream,
        }
    }
}

impl<R: ReadEx + ?Sized> ReadEx for ColumnReader<'_, R> {
    fn read_bytes(&mut self, rv: &mut [u8]) -> Result<()> {
        self.inner.read_bytes(rv)
    }

    fn read_scalar<V>(&mut self) -> Result<V>
    where
        V: Copy + Unmarshal<V> + StatBuffer,
    {
        self.inner.read_scalar()
    }

    fn read_string(&mut self) -> Result<String> {
        self.inner.read_string()
    }

    fn skip_string(&mut self) -> Result<()> {
        self.inner.skip_string()
    }

    fn read_uvarint(&mut self) -> Result<u64> {
        self.inner.read_uvarint()
    }

    fn read_str_onto(&mut self, buffer: &mut Vec<u8>) -> Result<()> {
        self.inner.read_str_onto(buffer)
    }

    fn string_size_stream(&self) -> bool {
        self.string_size_stream
    }

    fn set_string_size_stream(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.string_size_stream, on)
    }
}

const MAX_STACK_BUFFER_LEN: usize = 1024;

impl<T> ReadEx for T
where
    T: io::Read,
{
    fn read_bytes(&mut self, rv: &mut [u8]) -> Result<()> {
        let mut i = 0;
        while i < rv.len() {
            let res_nread = {
                let buf = &mut rv[i..];
                self.read(buf)
            };
            match res_nread {
                Ok(0) => {
                    let ret = io::Error::new(io::ErrorKind::WouldBlock, "would block");
                    return Err(ret.into());
                }
                Ok(nread) => i += nread,
                Err(e) => return Err(From::from(e)),
            }
        }
        Ok(())
    }

    fn read_scalar<V>(&mut self) -> Result<V>
    where
        V: Copy + Unmarshal<V> + StatBuffer,
    {
        let mut buffer = V::buffer();
        self.read_bytes(buffer.as_mut())?;
        Ok(V::unmarshal(buffer.as_ref()))
    }

    fn read_string(&mut self) -> Result<String> {
        let str_len = read_len(self)?;
        let buffer = read_vec(self, str_len)?;
        Ok(String::from_utf8(buffer)?)
    }

    fn skip_string(&mut self) -> Result<()> {
        // Drained through a fixed buffer: nothing is allocated for it.
        let mut left = read_len(self)?;
        let mut buffer = [0_u8; MAX_STACK_BUFFER_LEN];
        while left > 0 {
            let part = left.min(MAX_STACK_BUFFER_LEN);
            self.read_bytes(&mut buffer[..part])?;
            left -= part;
        }
        Ok(())
    }

    fn read_uvarint(&mut self) -> Result<u64> {
        let mut x = 0_u64;
        let mut s = 0_u32;
        let mut i = 0_usize;
        loop {
            let b: u8 = self.read_scalar()?;

            if b < 0x80 {
                if i > 9 || i == 9 && b > 1 {
                    return Err(Error::Driver(DriverError::Overflow));
                }
                return Ok(x | (u64::from(b) << s));
            }
            // The tenth byte is the last one a u64 has.
            if i == 9 {
                return Err(Error::Driver(DriverError::Overflow));
            }

            x |= u64::from(b & 0x7f) << s;
            s += 7;

            i += 1;
        }
    }

    fn read_str_onto(&mut self, buffer: &mut Vec<u8>) -> Result<()> {
        let mut left = read_len(self)?;
        // The buffer holds the strings before this one too.
        if left > isize::MAX as usize - buffer.len() {
            return Err(Error::Driver(DriverError::Overflow));
        }
        // Grown in parts as the bytes arrive, so that a corrupt length
        // cannot allocate memory that the data never fills.
        while left > 0 {
            let part = left.min(MAX_EAGER_LEN);
            let start = buffer.len();
            buffer.resize(start + part, 0);
            self.read_bytes(&mut buffer[start..])?;
            left -= part;
        }
        Ok(())
    }
}

/// Strings up to this length are read into a buffer of their length at once;
/// a longer one grows as its bytes arrive, so a corrupt length cannot
/// allocate memory that the data never fills.
const MAX_EAGER_LEN: usize = 1 << 20;

/// A length as the server sends it, which must fit in memory addresses.
fn read_len<R: ReadEx + ?Sized>(reader: &mut R) -> Result<usize> {
    usize::try_from(reader.read_uvarint()?).map_err(|_| Error::Driver(DriverError::Overflow))
}

/// `len` bytes, read in parts past `MAX_EAGER_LEN`.
pub(crate) fn read_vec<R: ReadEx + ?Sized>(reader: &mut R, len: usize) -> Result<Vec<u8>> {
    // No buffer holds more; waiting for such bytes would never end.
    if len > isize::MAX as usize {
        return Err(Error::Driver(DriverError::Overflow));
    }
    if len <= MAX_EAGER_LEN {
        let mut buffer = vec![0_u8; len];
        reader.read_bytes(&mut buffer)?;
        return Ok(buffer);
    }
    let mut buffer = Vec::new();
    let mut part = vec![0_u8; MAX_EAGER_LEN];
    while buffer.len() < len {
        let size = (len - buffer.len()).min(MAX_EAGER_LEN);
        reader.read_bytes(&mut part[..size])?;
        buffer.extend_from_slice(&part[..size]);
    }
    Ok(buffer)
}

#[cfg(test)]
mod test {
    use std::io::{Cursor, Read};

    use super::*;
    use crate::binary::Encoder;

    #[test]
    fn test_read_uvarint() {
        let bytes = [194_u8, 10];
        let mut cursor = Cursor::new(bytes);

        let actual = cursor.read_uvarint().unwrap();

        assert_eq!(actual, 1346)
    }

    #[test]
    fn test_a_varint_longer_than_ten_bytes_is_an_error() {
        let mut cursor = Cursor::new([0xff_u8; 11]);
        let err = cursor.read_uvarint().unwrap_err();
        assert!(matches!(err, Error::Driver(DriverError::Overflow)), "{err}");
        // The largest value takes ten bytes.
        let mut encoder = Encoder::new();
        encoder.uvarint(u64::MAX);
        let bytes = encoder.get_buffer();
        assert_eq!(bytes.len(), 10);
        assert_eq!(Cursor::new(bytes).read_uvarint().unwrap(), u64::MAX);
    }

    /// A declared length of `len` followed by `data`.
    fn declared(len: u64, data: &[u8]) -> Vec<u8> {
        let mut encoder = Encoder::new();
        encoder.uvarint(len);
        encoder.write_bytes(data);
        encoder.get_buffer()
    }

    #[test]
    fn test_huge_lengths_wait_for_their_bytes() {
        // A length no data fills waits for more bytes instead of allocating it.
        let bytes = declared(1 << 30, b"only a few bytes");
        assert!(Cursor::new(&bytes)
            .read_string()
            .unwrap_err()
            .is_would_block());
        assert!(Cursor::new(&bytes)
            .skip_string()
            .unwrap_err()
            .is_would_block());
        let mut buffer = Vec::new();
        let err = Cursor::new(&bytes).read_str_onto(&mut buffer).unwrap_err();
        assert!(err.is_would_block());
        assert!(
            buffer.len() <= MAX_EAGER_LEN,
            "no more is allocated than a part ahead of the bytes"
        );

        // Long strings that are there are read whole.
        let long = vec![b'x'; MAX_EAGER_LEN * 2 + 3];
        let bytes = declared(long.len() as u64, &long);
        assert_eq!(Cursor::new(&bytes).read_string().unwrap().len(), long.len());
        let mut cursor = Cursor::new(&bytes);
        cursor.skip_string().unwrap();
        assert_eq!(
            cursor.read(&mut [0_u8; 1]).unwrap(),
            0,
            "all of it is skipped"
        );
        let mut buffer = b"before".to_vec();
        Cursor::new(&bytes).read_str_onto(&mut buffer).unwrap();
        assert_eq!(&buffer[..6], b"before");
        assert_eq!(&buffer[6..], &long[..]);

        // A length no buffer can hold is an error, not a wait.
        let bytes = declared(u64::MAX, b"");
        let err = Cursor::new(&bytes).read_string().unwrap_err();
        assert!(matches!(err, Error::Driver(DriverError::Overflow)), "{err}");
        let err = Cursor::new(&bytes)
            .read_str_onto(&mut Vec::new())
            .unwrap_err();
        assert!(matches!(err, Error::Driver(DriverError::Overflow)), "{err}");
    }
}
