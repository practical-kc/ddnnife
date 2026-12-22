mod block;
mod build;
mod cursor;
mod footer;
mod frame;
mod header;

pub use block::{Arc, NodeRecord};
pub use footer::Footer;
pub use frame::{Frame, FrameContent};
pub use header::Header;

use ddnnife::Ddnnf;
use header::{BDNNF_MAGIC, BDNNF_VERSION};
use std::{
    fs::File,
    io::{BufReader, Read},
    path::Path,
};

use crate::build::DdnnfBuilder;

/// Ability to parse a d-DNNF in the BDNNF format.
pub trait FromBDNNF<R: Read> {
    /// Parses the BDNNF format from the given reader and constructs a d-DNNF.
    fn from_bdnnf(reader: &mut R) -> Result<Ddnnf, Error>;
}

/// Ability to parse a d-DNNF from a BDNNF file.
pub trait FromBDNNFFile {
    /// Parses the given BDNNF file and constructs a d-DNNF.
    fn from_bdnnf_file(path: &Path) -> Result<Ddnnf, Error>;
}

impl<R: Read> FromBDNNF<R> for Ddnnf {
    fn from_bdnnf(reader: &mut R) -> Result<Ddnnf, Error> {
        let header = Header::parse(reader)?;

        let n_variables = u32::try_from(header.n_variables)
            .map_err(|_| Error::TooManyVariables(header.n_variables))?;

        let mut builder = DdnnfBuilder::new(n_variables);

        let root = loop {
            let frame = Frame::parse(reader, builder.next_id)?;
            match frame.content {
                FrameContent::Nodes(nodes) => builder.add_records(nodes)?,
                FrameContent::Definition => return Err(Error::DefinitionsUnsupported),
                FrameContent::Footer(footer) => {
                    if footer.defs_size != 0 {
                        return Err(Error::DefinitionsUnsupported);
                    }

                    let actual = builder.next_id - 2;

                    if footer.n_nodes != actual {
                        return Err(Error::NodeCountMismatch {
                            expected: footer.n_nodes,
                            actual,
                        });
                    }

                    break footer.root;
                }
            }
        };

        builder.finish(root, n_variables)
    }
}

impl FromBDNNFFile for Ddnnf {
    fn from_bdnnf_file(path: &Path) -> Result<Ddnnf, Error> {
        let file = File::open(path)?;
        Ddnnf::from_bdnnf(&mut BufReader::new(file))
    }
}

/// Errors that can occur while parsing a BDNNF file.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error while reading BDNNF: {0}")]
    Io(#[from] std::io::Error),
    #[error("Bad magic {0:02x?}, expected {expected:02x?}", expected = BDNNF_MAGIC)]
    BadMagic([u8; 8]),
    #[error("Unsupported BDNNF version {0}, expected {expected}", expected = BDNNF_VERSION)]
    UnsupportedVersion(u32),
    #[error("Unknown frame kind {0} (expected 1 = node block, 2 = footer, 3 = definitions)")]
    UnknownFrameKind(u8),
    #[error("Unknown codec {0} (expected 0 = raw, 1 = zstd)")]
    UnknownCodec(u8),
    #[error("Reserved field must be 0, found {0:#06x}")]
    ReservedNotZero(usize),
    #[error("CRC-32C mismatch: expected {expected:#010x}, computed {computed:#010x}")]
    CrcMismatch { expected: u32, computed: u32 },
    #[error("Frame tail length {found} does not match stored length {expected}")]
    FrameTailMismatch { expected: u32, found: u32 },
    #[error("Payload length {actual} does not match raw length {expected}")]
    RawLengthMismatch { expected: u32, actual: usize },
    #[error("Invalid node tag {0:#04x}")]
    InvalidNodeTag(u8),
    #[error("Reserved node kind {0} (expected 0 = AND, 1 = OR)")]
    ReservedNodeKind(u8),
    #[error("Invalid child reference {reference} in node {node}")]
    InvalidRef { node: usize, reference: usize },
    #[error("Node id overflow")]
    NodeIdOverflow,
    #[error("Invalid literal code {0}")]
    InvalidLiteral(usize),
    #[error("Invalid variable {0}")]
    InvalidVariable(usize),
    #[error("{0} trailing bytes in a frame payload")]
    TrailingFrameBytes(usize),
    #[error("Invalid root {root}: the file has {n_nodes} stored nodes")]
    InvalidRoot { root: usize, n_nodes: usize },
    #[error("{0} trailing bytes in the footer payload")]
    TrailingFooterBytes(usize),
    #[error("Definitions frames are not supported")]
    DefinitionsUnsupported,
    #[error("Too many variables: {0}")]
    TooManyVariables(usize),
    #[error("Footer claims {expected} stored nodes, but {actual} were parsed")]
    NodeCountMismatch { expected: usize, actual: usize },
    #[error("Unexpected end of a BDNNF payload")]
    UnexpectedEof,
    #[error("Varint too long for this platform's usize")]
    VarintTooLong,
    #[error("Varint overflow")]
    VarintOverflow,
    #[error("Invalid UTF-8 in key or value: {0}")]
    InvalidUtf8(#[from] std::str::Utf8Error),
    #[error("{0} trailing bytes in the header payload")]
    TrailingHeaderBytes(usize),
    #[error("There are too many header metadata entries: {0}")]
    TooManyMetadataEntries(usize),
}
