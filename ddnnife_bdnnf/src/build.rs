use crate::{Arc, Error, NodeRecord};
use ddnnife::int_hash::IntMap;
use ddnnife::{Ddnnf, DdnnfKind, Node, NodeType};
use num::BigUint;
use std::collections::{HashMap, HashSet};

/// Helper structure to incrementally build a [`Ddnnf`] from node records.
#[derive(Default)]
pub struct DdnnfBuilder {
    nodes: Vec<Node>,
    /// Maps node IDs to the corresponding position in `nodes`.
    ///
    /// `false` (`0`) and `true` (`1`) have no node and are assigned [`usize::MAX`].
    id_to_pos: Vec<usize>,
    /// Marker for whether a node is actually constant (`false` or `true`).
    is_const: Vec<Option<bool>>,
    /// Maps a literal to a shared node ID.
    literals: HashMap<i32, usize>,
    /// Maps a free variable to the node of its `OR(L v, L -v)` triangle.
    free_or_nodes: HashMap<usize, usize>,
    /// The ID of the next node.
    ///
    /// Starts at 2, `0` and `1` are used for `true` and `false`.
    pub next_id: usize,
    /// Total number of variables in this d-DNNF.
    n_variables: u32,
}

impl DdnnfBuilder {
    /// Creates a new builder.
    pub fn new(n_variables: u32) -> Self {
        DdnnfBuilder {
            // The first two nodes are the `false` and `true` nodes.
            id_to_pos: vec![usize::MAX; 2],
            is_const: vec![Some(false), Some(true)],
            next_id: 2,
            n_variables,
            ..Default::default()
        }
    }

    /// Position of the given literal, creating it on demand.
    fn literal(&mut self, literal: i32) -> usize {
        // Check whether there already is a node for this literal.
        if let Some(&position) = self.literals.get(&literal) {
            return position;
        }

        // Insert a new node for the literal.
        let position = self.nodes.len();
        self.nodes.push(Node::new_literal(literal));
        self.literals.insert(literal, position);

        position
    }

    /// Position of the shared `OR(L v, L -v)` node for the given free variable.
    fn free_or(&mut self, variable: usize) -> usize {
        if let Some(&position) = self.free_or_nodes.get(&variable) {
            return position;
        }

        // Get the literals for both polarities of the variable.
        let positive = self.literal(variable as i32);
        let negative = self.literal(-(variable as i32));
        let position = self.nodes.len();

        // Push the new node representing the `OR(L v, L -v)` triangle.
        self.nodes
            .push(Node::new_or(BigUint::ZERO, vec![positive, negative]));

        self.free_or_nodes.insert(variable, position);
        position
    }

    fn lit_kids(&mut self, lits: &[i32]) -> Vec<usize> {
        lits.iter().map(|&lit| self.literal(lit)).collect()
    }

    /// Processes multiple node records.
    pub fn add_records(&mut self, records: Vec<NodeRecord>) -> Result<(), Error> {
        records
            .into_iter()
            .try_for_each(|record| self.add_record(record))
    }

    /// Processes a new node record.
    fn add_record(&mut self, record: NodeRecord) -> Result<(), Error> {
        self.id_to_pos.push(usize::MAX);
        self.is_const.push(None);

        match record {
            NodeRecord::And {
                children,
                units,
                free,
            } => {
                let is_false = children
                    .iter()
                    .any(|&child| self.is_const[child] == Some(true));

                if is_false {
                    self.mark_const(self.next_id, false, NodeType::And { children: vec![] });
                    return Ok(());
                }

                let mut children_ids =
                    Vec::with_capacity(children.len() + units.len() + free.len());

                children_ids.extend(children.iter().filter_map(|&child| {
                    match self.is_const[child] {
                        None => Some(self.id_to_pos[child]),
                        _ => None,
                    }
                }));

                children_ids.extend(units.iter().map(|&unit| self.literal(unit)));

                for unit in units {
                    children_ids.push(self.literal(unit));
                }

                for var in free {
                    children_ids.push(self.free_or(var));
                }

                self.push_node(
                    self.next_id,
                    NodeType::And {
                        children: children_ids,
                    },
                );
            }
            NodeRecord::Or { arcs } => {
                let mut kids = Vec::with_capacity(arcs.len());
                for Arc {
                    literals: lits,
                    child,
                } in arcs
                {
                    let child_const = self.is_const[child];

                    match child_const {
                        // the arc contributes FALSE
                        Some(false) => continue,
                        // the arc is the conjunction of its literals
                        Some(true) => {
                            let lit_kids = self.lit_kids(&lits);
                            if lit_kids.is_empty() {
                                // the arc is TRUE, so the OR is TRUE
                                self.mark_const(
                                    self.next_id,
                                    true,
                                    NodeType::Or { children: vec![] },
                                );
                                return Ok(());
                            }
                            let pos = self.nodes.len();
                            self.nodes
                                .push(new_node(NodeType::And { children: lit_kids }));
                            kids.push(pos);
                        }
                        None => {
                            let child_pos = self.id_to_pos[child];
                            let lit_kids = self.lit_kids(&lits);
                            if lit_kids.is_empty() {
                                kids.push(child_pos);
                            } else {
                                let mut and_kids = lit_kids;
                                and_kids.push(child_pos);
                                let pos = self.nodes.len();
                                self.nodes
                                    .push(new_node(NodeType::And { children: and_kids }));
                                kids.push(pos);
                            }
                        }
                    }
                }

                self.push_node(self.next_id, NodeType::Or { children: kids });
            }
        }

        self.next_id += 1;
        Ok(())
    }

    fn push_node(&mut self, slot: usize, ntype: NodeType) {
        self.id_to_pos[slot] = self.nodes.len();
        self.nodes.push(new_node(ntype));
    }

    /// Marks the given node as being constant (true or false).
    ///
    /// Inserts a placeholder node.
    fn mark_const(&mut self, slot: usize, is_true: bool, ntype: NodeType) {
        self.is_const[slot] = Some(is_true);
        self.push_node(slot, ntype);
    }

    /// Builds the final [`Ddnnf`] from the parsed records and the root id.
    pub fn finish(self, root: usize, nvars: u32) -> Result<Ddnnf, Error> {
        // Check whether the root is actually a constant (ids 0 and 1 included).
        let root_const = self.is_const[root];

        // When the root is a constant the resulting d-DNNF is trivial.
        if let Some(is_true) = root_const {
            let kind = if is_true {
                DdnnfKind::Tautology
            } else {
                DdnnfKind::Contradiction
            };

            let mut ddnnf = empty_ddnnf(kind, nvars);
            ddnnf.calculate_core();
            return Ok(ddnnf);
        }

        let root_pos = self.id_to_pos[root];

        // backward reachability from the root (children have smaller
        // positions, so one reverse sweep suffices); drops dead nodes and
        // constant placeholders
        let mut reachable = vec![false; self.nodes.len()];
        reachable[root_pos] = true;
        for i in (0..=root_pos).rev() {
            if reachable[i]
                && let NodeType::And { children } | NodeType::Or { children } = &self.nodes[i].ntype
            {
                for &child in children {
                    reachable[child] = true;
                }
            }
        }

        // compact, remapping child positions; the root ends up last because
        // all its descendants have smaller positions
        let mut new_index = vec![usize::MAX; self.nodes.len()];
        let mut nodes: Vec<Node> = Vec::with_capacity(reachable.iter().filter(|&&r| r).count());
        for (i, node) in self.nodes.iter().enumerate() {
            if !reachable[i] {
                continue;
            }
            new_index[i] = nodes.len();
            let ntype = match &node.ntype {
                NodeType::And { children } => NodeType::And {
                    children: children.iter().map(|&c| new_index[c]).collect(),
                },
                NodeType::Or { children } => NodeType::Or {
                    children: children.iter().map(|&c| new_index[c]).collect(),
                },
                NodeType::Literal { literal } => NodeType::Literal { literal: *literal },
            };
            nodes.push(new_node(ntype));
        }
        debug_assert_eq!(new_index[root_pos], nodes.len() - 1);

        // one forward pass: counts (children are already counted), parent
        // references and the literal map
        let mut literals = IntMap::default();
        for i in 0..nodes.len() {
            let count: BigUint = match &nodes[i].ntype {
                NodeType::Literal { .. } => BigUint::ONE,
                NodeType::And { children } => {
                    children.iter().map(|&c| nodes[c].count.clone()).product()
                }
                NodeType::Or { children } => children.iter().map(|&c| nodes[c].count.clone()).sum(),
            };
            nodes[i].count = count;

            let (before, from_i) = nodes.split_at_mut(i);
            match &from_i[0].ntype {
                NodeType::And { children } | NodeType::Or { children } => {
                    for &child in children {
                        before[child].parents.push(i);
                    }
                }
                NodeType::Literal { literal } => {
                    literals.insert(*literal, i);
                }
            }
        }

        let mut ddnnf = Ddnnf {
            kind: DdnnfKind::NonTrivial,
            nodes,
            literals,
            core: HashSet::new(),
            md: Vec::new(),
            number_of_variables: nvars,
        };
        ddnnf.calculate_core();
        Ok(ddnnf)
    }
}

fn new_node(ntype: NodeType) -> Node {
    Node {
        marker: false,
        count: BigUint::ZERO,
        temp: BigUint::ZERO,
        parents: Vec::new(),
        ntype,
    }
}

fn empty_ddnnf(kind: DdnnfKind, number_of_variables: u32) -> Ddnnf {
    Ddnnf {
        kind,
        number_of_variables,
        ..Default::default()
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::FromBDNNF;
    use crate::header::BDNNF_MAGIC;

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

    fn header_bytes(nvars: u64) -> Vec<u8> {
        let payload = {
            let mut p = encode_varint(nvars);
            p.extend(encode_varint(0)); // nkv
            p
        };
        let mut out = BDNNF_MAGIC.to_vec();
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    fn frame_bytes(kind: u8, codec: u8, n_nodes: u32, raw: &[u8]) -> Vec<u8> {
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
        out.extend_from_slice(&crc32c::crc32c(raw).to_le_bytes());
        out.extend_from_slice(&stored);
        out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        out
    }

    fn footer_frame(n_nodes: usize, root: usize, frames: &[(usize, usize)]) -> Vec<u8> {
        let mut payload = encode_varint(n_nodes as u64);
        payload.extend(encode_varint(0)); // n_edges
        payload.extend(encode_varint(0)); // n_lits
        payload.extend(encode_varint(root as u64));
        payload.extend(encode_varint(frames.len() as u64));
        for (size, nnodes) in frames {
            payload.extend(encode_varint(*size as u64));
            payload.extend(encode_varint(*nnodes as u64));
        }
        payload.extend(encode_varint(0)); // defs_size
        payload.extend(encode_varint(0)); // nkv
        frame_bytes(2, 0, 0, &payload)
    }

    /// The spec section 7 example: `(x1 OR x2)` over 3 variables, count 6.
    /// node 2 = AND free [2]; node 3 = OR(1 -> 2; -1 2 -> T); node 4 = AND(3, free 3); root 4.
    fn spec_example_file(codec: u8) -> Vec<u8> {
        let mut raw = vec![0x08, 0x00, 0x01, 0x02]; // node 2
        raw.extend([0x01, 0x02, 0x01, 0x02, 0x02, 0x02, 0x03, 0x00, 0x01]); // node 3
        raw.extend([0x08, 0x01, 0x02, 0x01, 0x03]); // node 4
        let frame = frame_bytes(1, codec, 3, &raw);
        let frame_size = frame.len();
        let mut file = header_bytes(3);
        file.extend(&frame);
        file.extend(footer_frame(3, 4, &[(frame_size, 3)]));
        file
    }

    #[test]
    fn builds_spec_example_raw() {
        let file = spec_example_file(0);
        let ddnnf = Ddnnf::from_bdnnf(&mut &file[..]).unwrap();
        assert_eq!(ddnnf.kind, DdnnfKind::NonTrivial);
        assert_eq!(ddnnf.number_of_variables, 3);
        assert_eq!(ddnnf.rc(), BigUint::from(6u32));
    }

    #[test]
    fn builds_spec_example_zstd() {
        let file = spec_example_file(1);
        let ddnnf = Ddnnf::from_bdnnf(&mut &file[..]).unwrap();
        assert_eq!(ddnnf.rc(), BigUint::from(6u32));
    }

    #[test]
    fn built_ddnnf_answers_queries() {
        let file = spec_example_file(0);
        let ddnnf = Ddnnf::from_bdnnf(&mut &file[..]).unwrap();
        // (x1 OR x2) over 3 variables
        assert_eq!(ddnnf.count(&[1]), BigUint::from(4u32)); // x1 true: x2, x3 free
        assert_eq!(ddnnf.count(&[-1, 2]), BigUint::from(2u32)); // x1 false, x2 true: x3 free
        assert_eq!(ddnnf.count(&[-1, -2]), BigUint::ZERO);
    }

    #[test]
    fn builds_tautology_and_contradiction() {
        for (root, kind, count) in [
            (1, DdnnfKind::Tautology, 8u32), // 2^3
            (0, DdnnfKind::Contradiction, 0),
        ] {
            let mut file = header_bytes(3);
            file.extend(footer_frame(0, root, &[]));
            let ddnnf = Ddnnf::from_bdnnf(&mut &file[..]).unwrap();
            assert_eq!(ddnnf.kind, kind);
            assert_eq!(ddnnf.rc(), BigUint::from(count));
            assert!(ddnnf.nodes.is_empty());
        }
    }

    #[test]
    fn rejects_definitions_frame() {
        let mut file = header_bytes(3);
        file.extend(frame_bytes(3, 0, 0, &[0x00])); // definitions frame
        file.extend(footer_frame(0, 1, &[]));
        let err = Ddnnf::from_bdnnf(&mut &file[..]).unwrap_err();
        assert!(matches!(err, Error::DefinitionsUnsupported));
    }

    #[test]
    fn rejects_node_count_mismatch() {
        let file = spec_example_file(0);
        // corrupt the footer's n_nodes: it is the first payload byte of the footer frame
        let footer_start = file.len() - (20 + 9 + 4); // footer frame size for this payload
        let mut file = file;
        file[footer_start + 20] = 5; // n_nodes = 5 instead of 3
        // fix the crc so we reach the count check
        let raw_len = u32::from_le_bytes(
            file[footer_start + 12..footer_start + 16]
                .try_into()
                .unwrap(),
        ) as usize;
        let crc = crc32c::crc32c(&file[footer_start + 20..footer_start + 20 + raw_len]);
        file[footer_start + 16..footer_start + 20].copy_from_slice(&crc.to_le_bytes());
        let err = Ddnnf::from_bdnnf(&mut &file[..]).unwrap_err();
        assert!(matches!(
            err,
            Error::NodeCountMismatch {
                expected: 5,
                actual: 3
            }
        ));
    }
}
