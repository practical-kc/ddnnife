use crate::Error;

/// Bits in a [`usize`] on the current platform.
const USIZE_BITS: usize = usize::BITS as usize;

/// Maximum number of varint (LEB128) bytes that fits into a [`usize`]: 7 bits per byte.
const VARINT_MAX_BYTES: usize = USIZE_BITS.div_ceil(7);

/// Bits carried by the last byte of a varint.
const VARINT_LAST_BITS: usize = USIZE_BITS - 7 * (VARINT_MAX_BYTES - 1);

/// Maximum value of the last byte of a varint.
const VARINT_LAST_MAX: usize = (1 << VARINT_LAST_BITS) - 1;

/// A cursor over a byte slice, used to decode binary BDNNF payloads.
pub struct Cursor<'a> {
    /// The underlying byte slice.
    buf: &'a [u8],
    /// The current position of the cursor.
    pos: usize,
}

impl<'a> Cursor<'a> {
    /// Creates a new cursor over the given byte slice.
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    /// Number of bytes not yet consumed.
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Whether all bytes have been consumed.
    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    /// Consumes a single byte.
    pub fn u8(&mut self) -> Result<u8, Error> {
        let byte = *self.buf.get(self.pos).ok_or(Error::UnexpectedEof)?;
        self.pos += 1;
        Ok(byte)
    }

    /// Consumes `n` bytes.
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.pos.checked_add(n).ok_or(Error::UnexpectedEof)?;
        let slice = self.buf.get(self.pos..end).ok_or(Error::UnexpectedEof)?;
        self.pos = end;
        Ok(slice)
    }

    /// Consumes a little-endian [`u16`].
    pub fn u16_le(&mut self) -> Result<u16, Error> {
        let b = self.bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    /// Consumes a little-endian [`u32`].
    pub fn u32_le(&mut self) -> Result<u32, Error> {
        let b = self.bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// Consumes and decodes an unsigned [LEB128](https://en.wikipedia.org/wiki/LEB128)
    /// variable length integer.
    ///
    /// The maximum size depends on [`usize`], larger integers will fail decoding.
    pub fn varint(&mut self) -> Result<usize, Error> {
        let mut value: usize = 0;

        // Read bytes only as long as they could possibly fit into a `usize`.
        for i in 0..VARINT_MAX_BYTES {
            let byte = self.u8()?;
            let bits = usize::from(byte & 0x7F);

            // the last byte may only carry the remaining bits
            if i == VARINT_MAX_BYTES - 1 && bits > VARINT_LAST_MAX {
                return Err(Error::VarintOverflow);
            }

            value |= bits << (7 * i);

            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }

        Err(Error::VarintTooLong)
    }

    /// Consumes `n` bytes and decodes them as UTF-8.
    pub fn utf8(&mut self, n: usize) -> Result<&'a str, Error> {
        let bytes = self.bytes(n)?;
        std::str::from_utf8(bytes).map_err(Error::InvalidUtf8)
    }

    /// Parses a list of literals: `varint n`, then `n` literals.
    /// The literals are gap-encoded by their code:
    /// `c(l) = 2|l| + (l < 0 ? 1 : 0)`.
    pub fn litlist(&mut self) -> Result<Vec<i32>, Error> {
        // Read the number of literals.
        let n = self.varint()?;

        // Read each literal.
        let (literals, _) = (0..n).try_fold(
            (Vec::with_capacity(n), None::<usize>),
            |(mut literals, previous), _| {
                // Read the encoded value.
                let value = self.varint()?;

                // Decode it based on the previous value.
                let code = match previous {
                    // The first one is represented as-is.
                    None => value,
                    // Subsequent codes are represented as `c_i - c_{i-1} - 1`.
                    // Calculate the inverse to get the actual code.
                    Some(prev) => prev
                        .checked_add(value)
                        .and_then(|c| c.checked_add(1))
                        .ok_or(Error::VarintOverflow)?,
                };

                // Decode the gap-encoding.
                let literal = if code % 2 == 0 {
                    i32::try_from(code / 2).map_err(|_| Error::InvalidLiteral(code))?
                } else {
                    -i32::try_from((code - 1) / 2).map_err(|_| Error::InvalidLiteral(code))?
                };

                if literal == 0 {
                    return Err(Error::InvalidLiteral(code));
                }

                literals.push(literal);
                Ok((literals, Some(code)))
            },
        )?;

        Ok(literals)
    }

    /// Parses a list of varibles: `varint n`, then `n` strictly increasing variables.
    pub fn varlist(&mut self) -> Result<Vec<usize>, Error> {
        // Read the number of variables.
        let n = self.varint()?;

        // Read each variable.
        let (variables, _) = (0..n).try_fold(
            (Vec::with_capacity(n), None::<usize>),
            |(mut variables, previous), _| {
                // Read the encoded value.
                let value = self.varint()?;

                // Decode it based on the previous value.
                let variable = match previous {
                    // The first one is represented as-is.
                    None => value,
                    // Subsequent variables are represented as `v_i - v_{i-1} - 1`.
                    // Calculate the inverse to get the actual variable.
                    Some(previous) => previous
                        .checked_add(value)
                        .and_then(|v| v.checked_add(1))
                        .ok_or(Error::VarintOverflow)?,
                };

                if variable == 0 {
                    return Err(Error::InvalidVariable(variable));
                }

                variables.push(variable);
                Ok((variables, Some(variable)))
            },
        )?;

        Ok(variables)
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn varint_single_byte() {
        let mut c = Cursor::new(&[0x00, 0x7F]);
        assert_eq!(c.varint().unwrap(), 0);
        assert_eq!(c.varint().unwrap(), 0x7F);
        assert!(c.is_empty());
    }

    #[test]
    fn varint_multi_byte() {
        // classic LEB128 example: 624485 = 0xE5 0x8E 0x26
        let mut c = Cursor::new(&[0xE5, 0x8E, 0x26]);
        assert_eq!(c.varint().unwrap(), 624485);
    }

    #[test]
    fn varint_max_usize() {
        // usize::MAX needs VARINT_MAX_BYTES bytes on this platform
        // (10 on 64-bit, 5 on 32-bit)
        let mut bytes = vec![0xFFu8; VARINT_MAX_BYTES - 1];
        bytes.push(VARINT_LAST_MAX as u8);
        let mut c = Cursor::new(&bytes);
        assert_eq!(c.varint().unwrap(), usize::MAX);
    }

    #[test]
    fn varint_beyond_usize_fails() {
        // one more than usize::MAX cannot be represented, on any platform
        let mut v = usize::MAX as u128 + 1;
        let mut bytes = Vec::new();
        loop {
            let mut byte = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            bytes.push(byte);
            if v == 0 {
                break;
            }
        }
        let mut c = Cursor::new(&bytes);
        assert!(c.varint().is_err());
    }

    #[test]
    fn varint_too_long() {
        // last byte still has the continuation bit set
        let mut bytes = vec![0xFFu8; VARINT_MAX_BYTES - 1];
        bytes.push((VARINT_LAST_MAX | 0x80) as u8);
        let mut c = Cursor::new(&bytes);
        assert!(matches!(c.varint(), Err(Error::VarintTooLong)));
    }

    #[test]
    fn varint_overflow() {
        // last byte carries more than the remaining bits
        let mut bytes = vec![0xFFu8; VARINT_MAX_BYTES - 1];
        bytes.push((VARINT_LAST_MAX + 1) as u8);
        let mut c = Cursor::new(&bytes);
        assert!(matches!(c.varint(), Err(Error::VarintOverflow)));
    }

    #[test]
    fn varint_eof() {
        let mut c = Cursor::new(&[]);
        assert!(matches!(c.varint(), Err(Error::UnexpectedEof)));
        let mut c = Cursor::new(&[0x80]);
        assert!(matches!(c.varint(), Err(Error::UnexpectedEof)));
    }

    #[test]
    fn little_endian_u32() {
        let mut c = Cursor::new(&[0x01, 0x02, 0x03, 0x04, 0x05, 0x06]);
        assert_eq!(c.u32_le().unwrap(), 0x0403_0201);
        assert_eq!(c.remaining(), 2);
    }

    #[test]
    fn bytes_eof() {
        let mut c = Cursor::new(&[0xAA]);
        assert!(matches!(c.bytes(2), Err(Error::UnexpectedEof)));
        assert_eq!(c.bytes(1).unwrap(), &[0xAA]);
        assert!(matches!(c.bytes(1), Err(Error::UnexpectedEof)));
    }
}
