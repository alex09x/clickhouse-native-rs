use std::slice;

const AVG_STR_SIZE: usize = 80;
/// Rows per chunk when strings are appended to a pool built from a vector.
const APPEND_CAPACITY: usize = 1024;

#[derive(Copy, Clone)]
struct StringPtr {
    chunk: usize,
    shift: usize,
    len: usize,
}

#[derive(Clone)]
pub(crate) struct StringPool {
    chunks: Vec<Vec<u8>>,
    pointers: Vec<StringPtr>,
    position: usize,
    capacity: usize,
}

impl<T> From<Vec<T>> for StringPool
where
    T: AsRef<[u8]>,
{
    fn from(source: Vec<T>) -> Self {
        // One chunk of exactly the strings' total length, filled by copying
        // each string once, instead of a zeroed estimate filled in a second pass.
        let total = source.iter().map(|s| s.as_ref().len()).sum();
        let mut chunk = Vec::with_capacity(total);
        let mut pointers = Vec::with_capacity(source.len());
        for s in source.iter() {
            let bytes = s.as_ref();
            pointers.push(StringPtr {
                chunk: 0,
                shift: chunk.len(),
                len: bytes.len(),
            });
            chunk.extend_from_slice(bytes);
        }
        StringPool {
            position: chunk.len(),
            chunks: vec![chunk],
            pointers,
            // The growth hint for later appends: the chunk above is full, and
            // sizing the next one by the source length would undo the saving.
            capacity: APPEND_CAPACITY,
        }
    }
}

impl StringPool {
    pub(crate) fn with_capacity(capacity: usize) -> StringPool {
        StringPool {
            pointers: Vec::with_capacity(capacity),
            chunks: Vec::new(),
            position: 0,
            capacity,
        }
    }

    /// The strings of `chunk` that end at `ends`, one after another from the
    /// start of the chunk; `None` when an end goes back or past the chunk.
    pub(crate) fn from_chunk(chunk: Vec<u8>, ends: &[u64]) -> Option<StringPool> {
        let mut pointers = Vec::with_capacity(ends.len());
        let mut start = 0;
        for &end in ends {
            let end = usize::try_from(end).ok()?;
            if end < start || end > chunk.len() {
                return None;
            }
            pointers.push(StringPtr {
                chunk: 0,
                shift: start,
                len: end - start,
            });
            start = end;
        }
        Some(StringPool {
            position: chunk.len(),
            chunks: vec![chunk],
            pointers,
            capacity: APPEND_CAPACITY,
        })
    }

    pub(crate) fn allocate(&mut self, size: usize) -> &mut [u8] {
        if self.free_space() < size || self.chunks.is_empty() {
            self.reserve(size);
            return self.allocate(size);
        }

        self.try_allocate(size).unwrap()
    }

    fn free_space(&self) -> usize {
        if let Some(buffer) = self.chunks.last() {
            return buffer.len() - self.position;
        }

        0
    }

    fn try_allocate(&mut self, size: usize) -> Option<&mut [u8]> {
        if !self.chunks.is_empty() {
            let chunk = self.chunks.len() - 1;

            let position = self.position;
            self.position += size;
            self.pointers.push(StringPtr {
                len: size,
                shift: position,
                chunk,
            });

            let buffer = &mut self.chunks[chunk];
            return Some(&mut buffer[position..position + size]);
        }

        None
    }

    fn reserve(&mut self, size: usize) {
        use std::cmp::max;
        self.position = 0;
        self.chunks
            .push(vec![0_u8; max(self.capacity * AVG_STR_SIZE, size)]);
    }

    #[inline(always)]
    pub(crate) fn get(&self, index: usize) -> &[u8] {
        let pointer = &self.pointers[index];
        unsafe { self.get_by_pointer(pointer) }
    }

    #[inline(always)]
    pub(crate) unsafe fn get_unchecked(&self, index: usize) -> &[u8] {
        let pointer = self.pointers.get_unchecked(index);
        self.get_by_pointer(pointer)
    }

    #[inline(always)]
    unsafe fn get_by_pointer(&self, pointer: &StringPtr) -> &[u8] {
        let chunk = &self.chunks.get_unchecked(pointer.chunk);

        let ptr = chunk.as_ptr().add(pointer.shift);
        slice::from_raw_parts(ptr, pointer.len)
    }

    #[inline(always)]
    pub(crate) fn len(&self) -> usize {
        self.pointers.len()
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_allocate() {
        let mut pool = StringPool::with_capacity(10);
        for i in 1..1000 {
            let buffer = pool.allocate(i);
            assert_eq!(buffer.len(), i);
            assert_eq!(buffer[0], 0);
            buffer[0] = 1
        }
    }

    #[test]
    fn test_get() {
        let mut pool = StringPool::with_capacity(10);

        for i in 0..1000 {
            let s = format!("text-{i}");
            let mut buffer = pool.allocate(s.len());

            assert_eq!(buffer.len(), s.len());
            buffer.write_all(s.as_bytes()).unwrap();
        }

        for i in 0..1000 {
            let s = String::from_utf8(Vec::from(pool.get(i))).unwrap();
            assert_eq!(s, format!("text-{i}"));
        }
    }

    #[test]
    fn test_from_vec_then_allocate() {
        let source = vec!["", "a", "bcd", "", "efghij"];
        let mut pool = StringPool::from(source.clone());
        assert_eq!(pool.len(), source.len());
        for (i, s) in source.iter().enumerate() {
            assert_eq!(pool.get(i), s.as_bytes());
        }

        pool.allocate(3).copy_from_slice(b"xyz");
        assert_eq!(pool.get(source.len()), b"xyz");
        assert_eq!(pool.get(4), b"efghij");

        let empty = StringPool::from(Vec::<String>::new());
        assert_eq!(empty.len(), 0);
    }

    #[test]
    fn test_from_chunk() {
        let pool = StringPool::from_chunk(b"abcd".to_vec(), &[1, 1, 4]).unwrap();
        let strings: Vec<&[u8]> = (0..pool.len()).map(|i| pool.get(i)).collect();
        assert_eq!(strings, [&b"a"[..], b"", b"bcd"]);
        // Ends that go back or past the bytes are no pool.
        assert!(StringPool::from_chunk(b"abcd".to_vec(), &[2, 1]).is_none());
        assert!(StringPool::from_chunk(b"abcd".to_vec(), &[5]).is_none());
    }
}
