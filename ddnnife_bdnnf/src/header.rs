use crate::{Error, cursor::Cursor};
use std::collections::HashMap;
use std::io::Read;

/// The 8-byte magic at the start of every BDNNF file.
pub const BDNNF_MAGIC: [u8; 8] = [0x89, b'B', b'D', b'N', b'N', b'F', 0x0D, 0x0A];

/// The supported BDNNF format version.
pub const BDNNF_VERSION: u32 = 2;

/// The maximum number of supported metadata entries.
pub const MAX_METADATA_ENTRIES: usize = 100;

/// The parsed header of a BDNNF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// BDNNF format version.
    pub version: u32,
    /// Number of variables.
    pub n_variables: usize,
    /// Metadata entries, e.g. `producer`.
    pub metadata: HashMap<String, String>,
}

impl Header {
    /// Parses a BDNNF header from a reader of binary data.
    ///
    /// On success, `reader` is left positioned at the first byte after the
    /// header.
    pub fn parse<R: Read>(reader: &mut R) -> Result<Self, Error> {
        // Read the first 16 bytes with fixed length metadata.
        let mut fixed = [0u8; 16];
        reader.read_exact(&mut fixed)?;
        let mut cursor = Cursor::new(&fixed);

        // 8 bytes: The BDNNF magic.
        let mut magic = [0u8; 8];
        magic.copy_from_slice(cursor.bytes(8)?);

        // Ensure the magic is correct.
        if magic != BDNNF_MAGIC {
            return Err(Error::BadMagic(magic));
        }

        // 4 bytes: Version number.
        let version = cursor.u32_le()?;

        // Ensure the version is supported.
        if version != BDNNF_VERSION {
            return Err(Error::UnsupportedVersion(version));
        }

        // 4 bytes: The length of the header payload.
        let payload_length = cursor.u32_le()? as usize;

        // Variable length: The header payload.
        let mut payload = vec![0u8; payload_length];
        reader.read_exact(&mut payload)?;
        let mut cursor = Cursor::new(&payload);

        // First header value: Number of variables.
        let n_variables = cursor.varint()?;

        // Second header value: Number of metadata entries.
        let n_metadata = cursor.varint()?;

        // Ensure the number of metadata entries is not higher than the allowed maximum.
        if n_metadata > MAX_METADATA_ENTRIES {
            return Err(Error::TooManyMetadataEntries(n_metadata));
        }

        // Read metadata entries.
        let metadata: HashMap<String, String> = (0..n_metadata)
            .map(|_| {
                let key_len = cursor.varint()?;
                let key = cursor.utf8(key_len)?.to_string();

                let value_len = cursor.varint()?;
                let value = cursor.utf8(value_len)?.to_string();

                Ok((key, value))
            })
            .collect::<Result<_, Error>>()?;

        // Ensure all data is read.
        if !cursor.is_empty() {
            return Err(Error::TrailingHeaderBytes(cursor.remaining()));
        }

        Ok(Header {
            version,
            n_variables,
            metadata,
        })
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use std::assert_matches;

    fn encode_varint(mut v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let mut byte = (v & 0x7F) as u8;
            v >>= 7;

            if v == 0 {
                out.push(byte);
                return out;
            }

            byte |= 0x80;
            out.push(byte);
        }
    }

    fn encode_kv(key: &str, value: &str) -> Vec<u8> {
        let mut out = encode_varint(key.len() as u64);
        out.extend_from_slice(key.as_bytes());
        out.extend(encode_varint(value.len() as u64));
        out.extend_from_slice(value.as_bytes());
        out
    }

    fn build_file(version: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = BDNNF_MAGIC.to_vec();
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn build_payload(nvars: u64, meta: &[(&str, &str)]) -> Vec<u8> {
        let mut out = encode_varint(nvars);
        out.extend(encode_varint(meta.len() as u64));
        for (k, v) in meta {
            out.extend(encode_kv(k, v));
        }
        out
    }

    #[test]
    fn parse() {
        let payload = build_payload(3, &[("producer", "compiler"), ("input", "file.cnf")]);
        let file = build_file(2, &payload);

        let header = Header::parse(&mut &file[..]).unwrap();
        assert_eq!(header.version, 2);
        assert_eq!(header.n_variables, 3);
        assert_eq!(header.metadata.len(), 2);
        assert_eq!(header.metadata.get("producer"), Some(&"compiler".into()));
        assert_eq!(header.metadata.get("input"), Some(&"file.cnf".into()));
    }

    #[test]
    fn empty_metadata() {
        let payload = build_payload(12345, &[]);
        let file = build_file(2, &payload);

        let header = Header::parse(&mut &file[..]).unwrap();
        assert_eq!(header.n_variables, 12345);
        assert!(header.metadata.is_empty());
    }

    #[test]
    fn remaining_data() {
        let payload = build_payload(1, &[]);
        let mut file = build_file(2, &payload);
        file.extend(&[1, 2]);

        let mut cursor = &file[..];
        let header = Header::parse(&mut cursor).unwrap();
        assert_eq!(header.n_variables, 1);

        let mut rest = [0u8; 2];
        cursor.read_exact(&mut rest).unwrap();
        assert_eq!(rest, [1, 2]);
    }

    #[test]
    fn bad_magic() {
        let mut file = build_file(2, &build_payload(1, &[]));
        file[0] = 0;
        let result = Header::parse(&mut &file[..]).unwrap_err();
        assert_matches!(result, Error::BadMagic(_));
    }

    #[test]
    fn unsupported_version() {
        let file = build_file(1, &build_payload(1, &[]));
        let result = Header::parse(&mut &file[..]).unwrap_err();
        assert_matches!(result, Error::UnsupportedVersion(1));
    }

    #[test]
    fn truncated_input() {
        let file = build_file(2, &build_payload(1, &[("producer", "ganak")]));
        for cut in [0, 4, 8, 12, 15, 16, file.len() - 1] {
            let result = Header::parse(&mut &file[..cut]);
            assert!(result.is_err());

            let error = result.unwrap_err();
            assert_matches!(error, Error::Io(e) if e.kind() == std::io::ErrorKind::UnexpectedEof);
        }
    }

    #[test]
    fn truncated_payload() {
        // Payload with n_variables = 1 and n_metadata = 1 but actually empty content.
        let mut payload = encode_varint(1);
        payload.extend(encode_varint(1));
        let file = build_file(2, &payload);
        let err = Header::parse(&mut &file[..]).unwrap_err();
        assert_matches!(err, Error::UnexpectedEof);
    }

    #[test]
    fn trailing_payload_bytes() {
        let mut payload = build_payload(1, &[]);
        payload.push(0);
        let file = build_file(2, &payload);
        let err = Header::parse(&mut &file[..]).unwrap_err();
        assert_matches!(err, Error::TrailingHeaderBytes(1));
    }

    #[test]
    fn invalid_utf8_key() {
        let mut payload = encode_varint(1);
        payload.extend(encode_varint(1));
        payload.push(1);
        payload.push(0xFF);
        payload.extend(encode_varint(0));
        let file = build_file(2, &payload);
        let err = Header::parse(&mut &file[..]).unwrap_err();
        assert_matches!(err, Error::InvalidUtf8(_));
    }

    #[test]
    fn too_many_metadata_entries() {
        let mut payload = encode_varint(1);
        payload.extend(encode_varint(u64::MAX));
        let file = build_file(2, &payload);
        let err = Header::parse(&mut &file[..]).unwrap_err();
        assert_matches!(err, Error::TooManyMetadataEntries(usize::MAX));
    }
}
