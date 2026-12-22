use crate::{Error, cursor::Cursor};

static TAG_HAS_UNITS: u8 = 0x04;
static TAG_HAS_FREE: u8 = 0x08;
static TAG_TYPE: u8 = 0x03;

/// An arc of an OR node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arc {
    /// The literals of the arc.
    pub literals: Vec<i32>,
    /// The child node ID.
    pub child: usize,
}

/// A node block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeRecord {
    And {
        /// Child node IDs.
        children: Vec<usize>,
        /// Unit literals.
        units: Vec<i32>,
        /// Free variables.
        free: Vec<usize>,
    },
    Or {
        /// The arcs of the OR node.
        arcs: Vec<Arc>,
    },
}

impl NodeRecord {
    /// Parses a single node record.
    pub fn parse(cursor: &mut Cursor, self_id: usize) -> Result<Self, Error> {
        // The tag decides the type of node.
        let tag = cursor.u8()?;

        if tag & 0xF0 != 0 {
            return Err(Error::ReservedNotZero(usize::from(tag >> 4)));
        }

        // Extra data encoded into the tag.
        // Currently, both are only relevant for AND nodes.
        let has_units = tag & TAG_HAS_UNITS != 0;
        let has_free = tag & TAG_HAS_FREE != 0;

        match tag & TAG_TYPE {
            // AND
            0 => {
                let n_children = cursor.varint()?;
                let children = (0..n_children)
                    .map(|_| Self::parse_reference(cursor, self_id))
                    .collect::<Result<Vec<_>, _>>()?;

                let units = if has_units {
                    cursor.litlist()?
                } else {
                    Vec::new()
                };

                let free = if has_free {
                    cursor.varlist()?
                } else {
                    Vec::new()
                };

                Ok(NodeRecord::And {
                    children,
                    units,
                    free,
                })
            }
            // OR
            1 => {
                if has_units || has_free {
                    return Err(Error::InvalidNodeTag(tag));
                }

                let n_arcs = cursor.varint()?;
                let arcs = (0..n_arcs)
                    .map(|_| {
                        let lits = cursor.litlist()?;
                        let child = Self::parse_reference(cursor, self_id)?;
                        Ok(Arc {
                            literals: lits,
                            child,
                        })
                    })
                    .collect::<Result<Vec<_>, Error>>()?;

                Ok(NodeRecord::Or { arcs })
            }
            k => Err(Error::ReservedNodeKind(k)),
        }
    }

    /// Parses a block of node records from a frame payload.
    pub fn parse_block(
        raw_payload: &[u8],
        first_node_id: usize,
        n_nodes: usize,
    ) -> Result<Vec<Self>, Error> {
        let mut cursor = Cursor::new(raw_payload);

        let nodes = (0..n_nodes)
            .map(|i| {
                let self_id = first_node_id.checked_add(i).ok_or(Error::NodeIdOverflow)?;
                NodeRecord::parse(&mut cursor, self_id)
            })
            .collect::<Result<Vec<_>, Error>>()?;

        if !cursor.is_empty() {
            return Err(Error::TrailingFrameBytes(cursor.remaining()));
        }

        Ok(nodes)
    }

    /// Parses a child reference relative to the current node and resolves it to an
    /// absolute node id.
    fn parse_reference(cursor: &mut Cursor, self_id: usize) -> Result<usize, Error> {
        match cursor.varint()? {
            // False
            0 => Ok(0),
            // True
            1 => Ok(1),
            reference => {
                // Ensure the reference is valid, i.e. to a smaller index.
                if reference > self_id.saturating_sub(1) {
                    return Err(Error::InvalidRef {
                        node: self_id,
                        reference,
                    });
                }

                Ok(self_id - reference + 1)
            }
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::{Frame, FrameContent};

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

    fn lit_code(l: i32) -> usize {
        2 * l.unsigned_abs() as usize + usize::from(l < 0)
    }

    fn litlist_bytes(lits: &[i32]) -> Vec<u8> {
        let mut codes: Vec<usize> = lits.iter().map(|&l| lit_code(l)).collect();
        codes.sort_unstable();
        let mut out = encode_varint(lits.len() as u64);
        let mut prev: Option<usize> = None;
        for code in codes {
            match prev {
                None => out.extend(encode_varint(code as u64)),
                Some(p) => out.extend(encode_varint((code - p - 1) as u64)),
            }
            prev = Some(code);
        }
        out
    }

    fn varlist_bytes(vars: &[usize]) -> Vec<u8> {
        let mut out = encode_varint(vars.len() as u64);
        let mut prev: Option<usize> = None;
        for &var in vars {
            match prev {
                None => out.extend(encode_varint(var as u64)),
                Some(p) => out.extend(encode_varint((var - p - 1) as u64)),
            }
            prev = Some(var);
        }
        out
    }

    fn ref_bytes(child: usize, self_id: usize) -> Vec<u8> {
        let r = match child {
            0 => 0,
            1 => 1,
            _ => (self_id - child + 1) as u64,
        };
        encode_varint(r)
    }

    fn and_bytes(self_id: usize, children: &[usize], units: &[i32], free: &[usize]) -> Vec<u8> {
        let mut tag = 0x00;
        if !units.is_empty() {
            tag |= 0x04;
        }
        if !free.is_empty() {
            tag |= 0x08;
        }
        let mut out = vec![tag];
        out.extend(encode_varint(children.len() as u64));
        for &child in children {
            out.extend(ref_bytes(child, self_id));
        }
        if tag & 0x04 != 0 {
            out.extend(litlist_bytes(units));
        }
        if tag & 0x08 != 0 {
            out.extend(varlist_bytes(free));
        }
        out
    }

    fn or_bytes(self_id: usize, arcs: &[(Vec<i32>, usize)]) -> Vec<u8> {
        let mut out = vec![0x01];
        out.extend(encode_varint(arcs.len() as u64));
        for (lits, child) in arcs {
            out.extend(litlist_bytes(lits));
            out.extend(ref_bytes(*child, self_id));
        }
        out
    }

    #[test]
    fn parses_and_with_free_vars() {
        // node 2: AND with free variable 500
        let raw = and_bytes(2, &[], &[], &[500]);
        let nodes = NodeRecord::parse_block(&raw, 2, 1).unwrap();
        assert_eq!(
            nodes,
            vec![NodeRecord::And {
                children: vec![],
                units: vec![],
                free: vec![500]
            }]
        );
    }

    #[test]
    fn parses_and_with_children_and_units() {
        // node 5: AND(children 3 and FALSE; units [1, -2])
        let raw = and_bytes(5, &[3, 0], &[1, -2], &[]);
        let nodes = NodeRecord::parse_block(&raw, 5, 1).unwrap();
        assert_eq!(
            nodes,
            vec![NodeRecord::And {
                children: vec![3, 0],
                units: vec![1, -2],
                free: vec![]
            }]
        );
    }

    #[test]
    fn parses_or_with_arcs() {
        // node 3: OR(([503] -> 2), ([-500, -503] -> TRUE))
        let raw = or_bytes(3, &[(vec![503], 2), (vec![-500, -503], 1)]);
        let nodes = NodeRecord::parse_block(&raw, 3, 1).unwrap();
        assert_eq!(
            nodes[0],
            NodeRecord::Or {
                arcs: vec![
                    Arc {
                        literals: vec![503],
                        child: 2
                    },
                    Arc {
                        literals: vec![-500, -503],
                        child: 1
                    },
                ]
            }
        );
    }

    #[test]
    fn parses_multiple_records_with_sequential_ids() {
        let mut raw = and_bytes(2, &[], &[], &[500]);
        raw.extend(or_bytes(3, &[(vec![503], 2)]));
        let nodes = NodeRecord::parse_block(&raw, 2, 2).unwrap();
        assert_eq!(nodes.len(), 2);
        assert!(matches!(&nodes[0], NodeRecord::And { free, .. } if free == &vec![500]));
        assert!(matches!(&nodes[1], NodeRecord::Or { arcs } if arcs.len() == 1));
    }

    #[test]
    fn rejects_reserved_node_kind() {
        for tag in [0x02u8, 0x03] {
            let err = NodeRecord::parse_block(&[tag], 2, 1).unwrap_err();
            assert!(matches!(err, Error::ReservedNodeKind(k) if k == tag & 3));
        }
    }

    #[test]
    fn rejects_reserved_tag_bits() {
        let err = NodeRecord::parse_block(&[0x10], 2, 1).unwrap_err();
        assert!(matches!(err, Error::ReservedNotZero(1)));
    }

    #[test]
    fn rejects_or_with_and_flags() {
        let err = NodeRecord::parse_block(&[0x05], 2, 1).unwrap_err();
        assert!(matches!(err, Error::InvalidNodeTag(0x05)));
    }

    #[test]
    fn rejects_invalid_ref() {
        // node 2 referring to r = 2 would be node 1... wait: self - r + 1 = 1, not in [2, self-1]
        let raw = and_bytes(2, &[0], &[], &[]); // ref r = 0 is fine
        assert!(NodeRecord::parse_block(&raw, 2, 1).is_ok());
        // r = 2 for node 2 is invalid (must be <= self - 1 = 1)
        let raw = {
            let mut out = vec![0x00, 0x01];
            out.extend(encode_varint(2));
            out
        };
        let err = NodeRecord::parse_block(&raw, 2, 1).unwrap_err();
        assert!(matches!(
            err,
            Error::InvalidRef {
                node: 2,
                reference: 2
            }
        ));
    }

    #[test]
    fn rejects_zero_literal() {
        // AND with units, litlist containing code 0 (literal 0)
        let raw = [0x04, 0x00, 0x01, 0x00];
        let err = NodeRecord::parse_block(&raw, 2, 1).unwrap_err();
        assert!(matches!(err, Error::InvalidLiteral(0)));
    }

    #[test]
    fn rejects_zero_variable() {
        // AND with free, varlist containing variable 0
        let raw = [0x08, 0x00, 0x01, 0x00];
        let err = NodeRecord::parse_block(&raw, 2, 1).unwrap_err();
        assert!(matches!(err, Error::InvalidVariable(0)));
    }

    #[test]
    fn rejects_trailing_bytes() {
        let mut raw = and_bytes(2, &[], &[], &[500]);
        raw.push(0x00);
        let err = NodeRecord::parse_block(&raw, 2, 1).unwrap_err();
        assert!(matches!(err, Error::TrailingFrameBytes(1)));
    }

    #[test]
    fn rejects_truncated_records() {
        // claims 2 nodes but holds only 1
        let raw = and_bytes(2, &[], &[], &[500]);
        let err = NodeRecord::parse_block(&raw, 2, 2).unwrap_err();
        assert!(matches!(err, Error::UnexpectedEof));
    }

    fn build_frame(codec: u8, raw: &[u8], n_nodes: u32) -> Vec<u8> {
        let stored = if codec == 1 {
            zstd::encode_all(raw, 0).unwrap()
        } else {
            raw.to_vec()
        };
        let mut out = vec![1, codec];
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&n_nodes.to_le_bytes());
        out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(&crc32c::crc32c(raw).to_le_bytes());
        out.extend_from_slice(&stored);
        out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        out
    }

    #[test]
    fn parses_node_frame_raw_and_zstd() {
        // node 2: AND with free variable 500
        let raw = and_bytes(2, &[], &[], &[500]);
        let expected = vec![NodeRecord::And {
            children: vec![],
            units: vec![],
            free: vec![500],
        }];

        for codec in [0u8, 1] {
            let file = build_frame(codec, &raw, 1);
            let frame = Frame::parse(&mut &file[..], 2).unwrap();
            assert_eq!(frame.n_nodes, 1);
            assert_eq!(frame.content, FrameContent::Nodes(expected.clone()));
        }
    }

    #[test]
    fn rejects_bad_tail() {
        let raw = and_bytes(2, &[], &[], &[500]);
        let mut file = build_frame(0, &raw, 1);
        let n = file.len();
        file[n - 1] ^= 0xFF; // corrupt the tail stored_len
        let err = Frame::parse(&mut &file[..], 2).unwrap_err();
        assert!(matches!(err, Error::FrameTailMismatch { .. }));
    }

    #[test]
    fn rejects_crc_mismatch() {
        let raw = and_bytes(2, &[], &[], &[500]);
        let mut file = build_frame(0, &raw, 1);
        file[19] ^= 0xFF; // corrupt the crc field
        let err = Frame::parse(&mut &file[..], 2).unwrap_err();
        assert!(matches!(err, Error::CrcMismatch { .. }));
    }

    #[test]
    fn rejects_raw_len_mismatch() {
        let raw = and_bytes(2, &[], &[], &[500]);
        let mut file = build_frame(0, &raw, 1);
        file[12] ^= 0xFF; // corrupt raw_len (little-endian bytes 12..16)
        let err = Frame::parse(&mut &file[..], 2).unwrap_err();
        assert!(matches!(err, Error::RawLengthMismatch { .. }));
    }
}
