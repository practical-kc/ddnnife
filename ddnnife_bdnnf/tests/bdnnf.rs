use ddnnife::{Ddnnf, DdnnfKind};
use ddnnife_bdnnf::{Arc, Error, Frame, FrameContent, FromBDNNFFile, Header, NodeRecord};
use std::assert_matches;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

/// Parses the header of the reference circuit at the repository root.
#[test]
fn parse_circuit_header() {
    let path = Path::new("./tests/circuit.bdnnf");
    let mut reader = BufReader::new(File::open(&path).unwrap());

    let header = Header::parse(&mut reader).unwrap();

    assert_eq!(header.version, 2);
    assert_eq!(header.n_variables, 2513);
    assert_eq!(header.metadata.len(), 10);
    assert!(
        header
            .metadata
            .get("producer")
            .unwrap()
            .starts_with("ganak 2.10.1 ")
    );
    assert!(
        header
            .metadata
            .get("input")
            .unwrap()
            .ends_with("automotive01.dimacs")
    );

    // after the header the reader must sit at the first frame, a node block
    let frame = Frame::parse(&mut reader, 2).unwrap();
    assert!(matches!(frame.content, FrameContent::Nodes(_)));
}

/// Parses the first frame of the reference circuit (zstd-compressed node
/// block), checking decompression, raw length and CRC-32C along the way.
#[test]
fn parse_circuit_first_frame() {
    let path = Path::new("./tests/circuit.bdnnf");
    let mut reader = BufReader::new(File::open(&path).unwrap());

    let _header = Header::parse(&mut reader).unwrap();
    let frame = Frame::parse(&mut reader, 2).unwrap();

    assert_eq!(frame.n_nodes, 2354);
    assert_eq!(frame.stored_len, 23856);
    assert_eq!(frame.raw_len, 47987);
    assert_eq!(frame.crc, 0x54b7_738d);

    let FrameContent::Nodes(nodes) = frame.content else {
        panic!("expected node records");
    };
    assert_eq!(nodes.len(), 2354);

    // first nodes, cross-validated against an independent decoder
    assert_eq!(
        nodes[0],
        NodeRecord::And {
            children: vec![],
            units: vec![],
            free: vec![500]
        }
    );
    assert_eq!(
        nodes[1],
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
    assert_eq!(
        nodes[5],
        NodeRecord::Or {
            arcs: vec![
                Arc {
                    literals: vec![-302, 1062],
                    child: 1
                },
                Arc {
                    literals: vec![302],
                    child: 6
                },
            ]
        }
    );
}

/// Builds a full ddnnife Ddnnf from the reference circuit and checks its
/// model count against an independently computed structural count.
#[test]
fn build_circuit_ddnnf() {
    let path = Path::new("./tests/circuit.bdnnf");
    let ddnnf = Ddnnf::from_bdnnf_file(&path).unwrap();

    assert_eq!(ddnnf.kind, DdnnfKind::NonTrivial);
    assert_eq!(ddnnf.number_of_variables, 2513);
    assert_eq!(
        ddnnf.rc().to_string(),
        "54337953889526644797436357304783500234473556203012469981705794070419609376066883019\
         863858681556047971579366711252721976681982553481954710208375451836305175948768348959659\
         511355551303323044387225600000000000000000000000"
    );
}

#[test]
fn non_bdnnf_input() {
    let input = b"nnf 42 100 3\nL 1\n";
    let err = Header::parse(&mut &input[..]).unwrap_err();
    assert_matches!(err, Error::BadMagic(_));
}
