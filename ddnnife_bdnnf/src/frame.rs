use crate::Error;
use crate::block::NodeRecord;
use crate::cursor::Cursor;
use crate::footer::Footer;
use crc32c::crc32c;
use std::io::Read;

/// Length of a frame head in bytes.
const FRAME_HEAD_LEN: usize = 20;

/// The kind of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    /// A block of node records.
    NodeBlock,
    /// The footer (last frame).
    Footer,
    /// The optional definitions frame (before footer).
    Definitions,
}

/// The codec of a frame's payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Codec {
    /// The payload is stored raw.
    Raw,
    /// The payload is compressed using zstd.
    Zstd,
}

/// The parsed content of a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameContent {
    /// Nodes of a node block.
    Nodes(Vec<NodeRecord>),
    /// A BDNNF footer.
    Footer(Footer),
    /// A definitions frame.
    ///
    /// Actual definitions are currently not parsed.
    Definition,
}

/// A BDNNF frame, which can have variable content (see [`FrameContent`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Number of node records in this frame.
    pub n_nodes: u32,
    /// Length of the stored payload in bytes.
    pub stored_len: u32,
    /// Length of the payload after decompression in bytes.
    pub raw_len: u32,
    /// CRC-32C of the raw (decompressed) payload.
    pub crc: u32,
    /// The parsed payload content.
    pub content: FrameContent,
}

impl Frame {
    /// Parses a frame (head, payload and tail) from `reader`.
    /// Additionally parses the content itself.
    ///
    /// `first_node_id` is the ID to assume for the first node encountered in the block.
    /// This would be `2` for the first node block.
    ///
    /// On success, `reader` is left positioned after the frame.
    pub fn parse<R: Read>(reader: &mut R, first_node_id: usize) -> Result<Self, Error> {
        // Read the fixed-length frame head.
        let mut buf = [0u8; FRAME_HEAD_LEN];
        reader.read_exact(&mut buf)?;
        let mut cursor = Cursor::new(&buf);

        // Read the kind of payload to expect.
        let kind = match cursor.u8()? {
            1 => FrameKind::NodeBlock,
            2 => FrameKind::Footer,
            3 => FrameKind::Definitions,
            k => return Err(Error::UnknownFrameKind(k)),
        };

        // The representation of the payload.
        let codec = match cursor.u8()? {
            0 => Codec::Raw,
            1 => Codec::Zstd,
            c => return Err(Error::UnknownCodec(c)),
        };

        // Two reserved bytes, must be 0.
        match cursor.u16_le()? {
            0 => {}
            r => return Err(Error::ReservedNotZero(usize::from(r))),
        }

        let n_nodes = cursor.u32_le()?;
        let stored_len = cursor.u32_le()?;
        let raw_len = cursor.u32_le()?;
        let crc = cursor.u32_le()?;

        // Read and check the raw payload.
        let raw = read_payload(reader, codec, stored_len, raw_len, crc)?;

        // Transform it based on its kind.
        let content = match kind {
            FrameKind::NodeBlock => FrameContent::Nodes(NodeRecord::parse_block(
                &raw,
                first_node_id,
                n_nodes as usize,
            )?),
            FrameKind::Footer => FrameContent::Footer(Footer::parse(&raw)?),
            FrameKind::Definitions => FrameContent::Definition,
        };

        Ok(Frame {
            n_nodes,
            stored_len,
            raw_len,
            crc,
            content,
        })
    }
}

/// Reads the stored payload and the trailing length from `reader`.
///
/// Decompresses the payload when required by `codec` and checks the
/// payload size and checksum.
fn read_payload<R: Read>(
    reader: &mut R,
    codec: Codec,
    stored_len: u32,
    raw_len: u32,
    crc: u32,
) -> Result<Vec<u8>, Error> {
    // Read bytes as indicated by the given length.
    let mut data = vec![0u8; stored_len as usize];
    reader.read_exact(&mut data)?;

    // The length is repeated after the data.
    let mut length = [0u8; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length);

    // Check that it is the same as the indicated length.
    if length != stored_len {
        return Err(Error::FrameTailMismatch {
            expected: stored_len,
            found: length,
        });
    }

    // Optionally decompress using Zstd.
    let raw = match codec {
        Codec::Raw => data,
        Codec::Zstd => zstd::decode_all(&data[..])?,
    };

    // Check the (possibly decompressed) data length.
    if raw.len() != raw_len as usize {
        return Err(Error::RawLengthMismatch {
            expected: raw_len,
            actual: raw.len(),
        });
    }

    // Check the CRC.
    let computed = crc32c(&raw);
    if computed != crc {
        return Err(Error::CrcMismatch {
            expected: crc,
            computed,
        });
    }

    Ok(raw)
}

#[cfg(test)]
mod test {
    use super::*;

    fn encode_varint(mut v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let mut byte = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if v == 0 {
                return out;
            }
        }
    }

    fn build_frame(kind: u8, codec: u8, n_nodes: u32, raw: &[u8]) -> Vec<u8> {
        let stored = if codec == 1 {
            zstd::encode_all(raw, 0).unwrap()
        } else {
            raw.to_vec()
        };
        let mut out = vec![kind, codec];
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&n_nodes.to_le_bytes());
        out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(&crc32c(raw).to_le_bytes());
        out.extend_from_slice(&stored);
        out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        out
    }

    fn footer_payload(root: usize) -> Vec<u8> {
        let mut out = encode_varint(0); // n_nodes
        out.extend(encode_varint(0)); // n_edges
        out.extend(encode_varint(0)); // n_lits
        out.extend(encode_varint(root as u64));
        out.extend(encode_varint(0)); // n_frames
        out.extend(encode_varint(0)); // defs_size
        out.extend(encode_varint(0)); // n_kv
        out
    }

    #[test]
    fn parses_node_block_frame() {
        // node 2: AND with free variable 500
        let raw = [0x08, 0x00, 0x01, 0xF4, 0x03];
        let file = build_frame(1, 0, 1, &raw);

        let mut reader = &file[..];
        let frame = Frame::parse(&mut reader, 2).unwrap();
        assert_eq!(frame.n_nodes, 1);
        assert_eq!(frame.stored_len, 5);
        assert_eq!(frame.raw_len, 5);
        assert_eq!(frame.crc, crc32c(&raw));
        assert_eq!(
            frame.content,
            FrameContent::Nodes(vec![NodeRecord::And {
                children: vec![],
                units: vec![],
                free: vec![500]
            }])
        );

        // the reader must sit after the frame
        assert!(reader.is_empty());
    }

    #[test]
    fn parses_footer_frame() {
        let raw = footer_payload(1);
        let file = build_frame(2, 0, 0, &raw);
        let frame = Frame::parse(&mut &file[..], 2).unwrap();
        assert_eq!(
            frame.content,
            FrameContent::Footer(Footer {
                n_nodes: 0,
                n_edges: 0,
                n_literals: 0,
                root: 1,
                frames: vec![],
                defs_size: 0,
                metadata: Default::default(),
            })
        );
    }

    #[test]
    fn parses_definitions_frame_and_continues_after_it() {
        let defs = build_frame(3, 0, 0, &[0x00]);
        let footer = build_frame(2, 0, 0, &footer_payload(0));
        let mut file = defs;
        file.extend(&footer);

        let mut reader = &file[..];
        let frame = Frame::parse(&mut reader, 2).unwrap();
        assert_eq!(frame.content, FrameContent::Definition);

        // the reader is positioned after the definitions frame
        let frame = Frame::parse(&mut reader, 2).unwrap();
        assert!(matches!(frame.content, FrameContent::Footer(_)));
    }

    #[test]
    fn rejects_unknown_kind() {
        for kind in [0u8, 4, 255] {
            let file = build_frame(kind, 0, 0, &[]);
            let err = Frame::parse(&mut &file[..], 2).unwrap_err();
            assert!(
                matches!(err, Error::UnknownFrameKind(k) if k == kind),
                "kind {kind}: {err:?}"
            );
        }
    }

    #[test]
    fn rejects_unknown_codec() {
        let file = build_frame(1, 2, 0, &[]);
        let err = Frame::parse(&mut &file[..], 2).unwrap_err();
        assert!(matches!(err, Error::UnknownCodec(2)));
    }

    #[test]
    fn rejects_nonzero_reserved() {
        let mut file = build_frame(1, 0, 0, &[]);
        file[2] = 0xCD; // reserved byte
        file[3] = 0xAB;
        let err = Frame::parse(&mut &file[..], 2).unwrap_err();
        assert!(matches!(err, Error::ReservedNotZero(0xABCD)));
    }

    #[test]
    fn rejects_truncated_head() {
        let file = build_frame(1, 0, 1, &[0x08, 0x00, 0x01, 0xF4, 0x03]);
        for cut in [0, 1, 19] {
            let err = Frame::parse(&mut &file[..cut], 2).unwrap_err();
            match err {
                Error::Io(e) => {
                    assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof, "cut at {cut}")
                }
                other => panic!("cut at {cut}: expected io UnexpectedEof, got {other:?}"),
            }
        }
    }
}
