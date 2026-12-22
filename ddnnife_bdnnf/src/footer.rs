use crate::{Error, cursor::Cursor};
use std::collections::HashMap;

/// The maximum number of supported metadata entries.
pub const MAX_METADATA_ENTRIES: usize = 100;

/// The footer of a BDNNF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Footer {
    /// Number of stored nodes.
    pub n_nodes: usize,
    /// Number of edges.
    pub n_edges: usize,
    /// Number of literals in units and arc literal lists, plus free variables.
    pub n_literals: usize,
    /// The root node id.
    pub root: usize,
    /// Frame size and number of nodes per node frame.
    pub frames: Vec<(usize, usize)>,
    /// Full size of the definitions frame in bytes, `0` if there is none.
    pub defs_size: usize,
    /// Metadata entries, e.g. `props`.
    pub metadata: HashMap<String, String>,
}

impl Footer {
    /// Parses the footer from a raw frame payload.
    pub fn parse(raw_payload: &[u8]) -> Result<Self, Error> {
        let mut cursor = Cursor::new(raw_payload);

        let n_nodes = cursor.varint()?;
        let n_edges = cursor.varint()?;
        let n_literals = cursor.varint()?;
        let root = cursor.varint()?;

        // Ensure the root index is valid.
        if root > n_nodes + 1 {
            return Err(Error::InvalidRoot { root, n_nodes });
        }

        let n_frames = cursor.varint()?;

        // Collect the size and number of nodes for each frame.
        let frames = (0..n_frames)
            .map(|_| {
                let frame_size = cursor.varint()?;
                let n_nodes = cursor.varint()?;
                Ok((frame_size, n_nodes))
            })
            .collect::<Result<_, Error>>()?;

        let defs_size = cursor.varint()?;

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
            return Err(Error::TrailingFooterBytes(cursor.remaining()));
        }

        Ok(Footer {
            n_nodes,
            n_edges,
            n_literals,
            root,
            frames,
            defs_size,
            metadata,
        })
    }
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

    fn kv(key: &str, value: &str) -> Vec<u8> {
        let mut out = encode_varint(key.len() as u64);
        out.extend_from_slice(key.as_bytes());
        out.extend(encode_varint(value.len() as u64));
        out.extend_from_slice(value.as_bytes());
        out
    }

    fn build_payload(
        n_nodes: usize,
        n_edges: usize,
        n_lits: usize,
        root: usize,
        frames: &[(usize, usize)],
        defs_size: usize,
        meta: &[(&str, &str)],
    ) -> Vec<u8> {
        let mut out = encode_varint(n_nodes as u64);
        out.extend(encode_varint(n_edges as u64));
        out.extend(encode_varint(n_lits as u64));
        out.extend(encode_varint(root as u64));
        out.extend(encode_varint(frames.len() as u64));
        for (size, nnodes) in frames {
            out.extend(encode_varint(*size as u64));
            out.extend(encode_varint(*nnodes as u64));
        }
        out.extend(encode_varint(defs_size as u64));
        out.extend(encode_varint(meta.len() as u64));
        for (k, v) in meta {
            out.extend(kv(k, v));
        }
        out
    }

    #[test]
    fn parses_footer() {
        let payload = build_payload(
            10,
            16,
            25,
            11,
            &[(98, 10)],
            0,
            &[("props", "DECOMPOSABLE DETERMINISTIC")],
        );
        let footer = Footer::parse(&payload).unwrap();
        assert_eq!(footer.n_nodes, 10);
        assert_eq!(footer.n_edges, 16);
        assert_eq!(footer.n_literals, 25);
        assert_eq!(footer.root, 11);
        assert_eq!(footer.frames, vec![(98, 10)]);
        assert_eq!(footer.defs_size, 0);
        assert_eq!(
            footer.metadata.get("props").map(String::as_str),
            Some("DECOMPOSABLE DETERMINISTIC")
        );
    }

    #[test]
    fn parses_root_constants() {
        for root in [0, 1] {
            let payload = build_payload(0, 0, 0, root, &[], 0, &[]);
            assert_eq!(Footer::parse(&payload).unwrap().root, root);
        }
    }

    #[test]
    fn rejects_invalid_root() {
        let payload = build_payload(10, 16, 25, 12, &[], 0, &[]);
        let err = Footer::parse(&payload).unwrap_err();
        assert!(matches!(
            err,
            Error::InvalidRoot {
                root: 12,
                n_nodes: 10
            }
        ));
    }

    #[test]
    fn rejects_trailing_bytes() {
        let mut payload = build_payload(0, 0, 0, 0, &[], 0, &[]);
        payload.push(0x00);
        let err = Footer::parse(&payload).unwrap_err();
        assert!(matches!(err, Error::TrailingFooterBytes(1)));
    }

    #[test]
    fn rejects_too_many_metadata_entries() {
        let mut payload = encode_varint(0); // n_nodes
        payload.extend(encode_varint(0)); // n_edges
        payload.extend(encode_varint(0)); // n_lits
        payload.extend(encode_varint(0)); // root
        payload.extend(encode_varint(0)); // n_frames
        payload.extend(encode_varint(0)); // defs_size
        payload.extend(encode_varint(101)); // n_kv > MAX_METADATA_ENTRIES
        let err = Footer::parse(&payload).unwrap_err();
        assert!(matches!(err, Error::TooManyMetadataEntries(101)));
    }
}
