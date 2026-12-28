//! The attachments `outlook-pst` 1.2 cannot open, messages attached to a message
//! above all, read from the file's bytes: the block B-tree ([MS-PST] 2.2.2.7.7),
//! sub-node trees (2.2.2.8.3.3), then property and table contexts (`raw`). It
//! looks for an attached message among the sub-nodes of the message that holds
//! it, where the format puts it below the attachment's own node (2.4.6.2).

use std::{
    collections::BTreeMap,
    io::{self, Read as _, Seek as _, SeekFrom},
};

use outlook_pst::{
    PstFile as _, UnicodePstFile,
    ndb::{
        block_id::UnicodeBlockId, block_ref::BlockRef as _, byte_index::ByteIndex as _,
        header::Header as _, root::Root as _,
    },
};

use crate::{
    pim::Value,
    raw::{self, Raw},
};

const PR_ATTACH_DATA: u16 = 0x3701;
const PR_ATTACH_METHOD: u16 = 0x3705;
/// `afEmbeddedMessage`.
const EMBEDDED_MESSAGE: i64 = 5;
/// `NID_RECIPIENT_TABLE`.
const RECIPIENT_TABLE: u32 = 0x692;
/// `NID_TYPE_ATTACHMENT`, in the 5 low bits of a node id.
const ATTACHMENT_NODE: u32 = 0x05;
/// How deep messages attached to attached messages are followed.
const MAX_DEPTH: usize = 8;

const PAGE_SIZE: usize = 512;
const BLOCK_TREE_PAGE: u8 = 0x80;
const SUB_NODE_BLOCK: u8 = 0x02;
/// More levels than any tree of the format has.
const MAX_LEVELS: usize = 16;

fn invalid(what: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.into())
}

/// A sub-node: the blocks of its data and of its own sub-nodes (0 for none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SubNode {
    pub data: u64,
    pub sub_nodes: u64,
}

/// Sub-nodes by node id.
pub(crate) type SubNodes = BTreeMap<u32, SubNode>;

/// Where nodes' blocks are read.
pub(crate) trait Blocks {
    /// The data of a node, from the id of its first block.
    fn data(&self, block: u64) -> io::Result<Vec<u8>>;
    /// The bytes of one block, as they are in the file.
    fn block(&self, block: u64) -> io::Result<Vec<u8>>;
}

fn u16_at(data: &[u8], at: usize) -> io::Result<u16> {
    data.get(at..at + 2)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u16::from_le_bytes)
        .ok_or_else(|| invalid("a page or block ends before one of its fields"))
}

fn u32_at(data: &[u8], at: usize) -> io::Result<u32> {
    data.get(at..at + 4)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| invalid("a page or block ends before one of its fields"))
}

fn u64_at(data: &[u8], at: usize) -> io::Result<u64> {
    data.get(at..at + 8)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_le_bytes)
        .ok_or_else(|| invalid("a page or block ends before one of its fields"))
}

/// Where a block is: its offset in the file and its size. `page` gives the
/// B-tree page at an offset; `root` is the root page's.
fn locate(
    mut page: impl FnMut(u64) -> io::Result<Vec<u8>>,
    root: u64,
    block: u64,
) -> io::Result<(u64, usize)> {
    // The lowest bit is reserved.
    let key = block & !1;
    let missing = || invalid(format!("block {block:x} is not in the file"));
    let mut offset = root;
    for _ in 0..MAX_LEVELS {
        let data = page(offset)?;
        // BTPAGE: entries, cEnt, cEntMax, cbEnt, cLevel, padding, trailer.
        if data.len() != PAGE_SIZE || data[496] != BLOCK_TREE_PAGE {
            return Err(invalid("not a page of the block B-tree"));
        }
        let (count, size, level) = (usize::from(data[488]), usize::from(data[490]), data[491]);
        if size < 24 || count * size > 488 {
            return Err(invalid("a block B-tree page with entries out of it"));
        }
        let entries = data[..count * size].chunks_exact(size);
        if level == 0 {
            // BBTENTRY: bid, ib, cb.
            for entry in entries {
                if u64_at(entry, 0)? & !1 == key {
                    return Ok((u64_at(entry, 8)?, usize::from(u16_at(entry, 16)?)));
                }
            }
            return Err(missing());
        }
        // BTENTRY: the first key below, then the page's id and offset.
        let mut below = None;
        for entry in entries {
            if u64_at(entry, 0)? & !1 <= key {
                below = Some(u64_at(entry, 16)?);
            }
        }
        offset = below.ok_or_else(missing)?;
    }
    Err(invalid("a block B-tree with too many levels"))
}

impl Blocks for UnicodePstFile {
    fn data(&self, block: u64) -> io::Result<Vec<u8>> {
        self.read_block(UnicodeBlockId::from(block))
    }

    fn block(&self, block: u64) -> io::Result<Vec<u8>> {
        let mut reader = self
            .reader()
            .lock()
            .map_err(|_| io::Error::other("the PST reader is locked"))?;
        let mut read = |offset: u64, size: usize| {
            let mut data = vec![0; size];
            reader.seek(SeekFrom::Start(offset))?;
            reader.read_exact(&mut data)?;
            io::Result::Ok(data)
        };
        let root = self.header().root().block_btree().index().index();
        let (offset, size) = locate(|at| read(at, PAGE_SIZE), root, block)?;
        read(offset, size)
    }
}

/// The sub-nodes listed from `block` (0 for none).
pub(crate) fn sub_nodes(blocks: &dyn Blocks, block: u64) -> io::Result<SubNodes> {
    let mut found = SubNodes::new();
    if block != 0 {
        collect(blocks, block, MAX_LEVELS, &mut found)?;
    }
    Ok(found)
}

fn collect(blocks: &dyn Blocks, block: u64, levels: usize, found: &mut SubNodes) -> io::Result<()> {
    let data = blocks.block(block)?;
    // SLBLOCK or SIBLOCK: btype, cLevel, cEnt, padding, entries.
    if data.len() < 8 || data[0] != SUB_NODE_BLOCK {
        return Err(invalid("not a block of a sub-node tree"));
    }
    let (level, count) = (data[1], usize::from(u16_at(&data, 2)?));
    for i in 0..count {
        if level == 0 {
            // SLENTRY: nid (in 8 bytes), bidData, bidSub.
            let at = 8 + 24 * i;
            let node = SubNode {
                data: u64_at(&data, at + 8)?,
                sub_nodes: u64_at(&data, at + 16)?,
            };
            found.insert(u32_at(&data, at)?, node);
        } else if levels == 0 {
            return Err(invalid("a sub-node tree with too many levels"));
        } else {
            // SIENTRY: the first nid below (in 8 bytes), bid.
            collect(blocks, u64_at(&data, 8 + 16 * i + 8)?, levels - 1, found)?;
        }
    }
    Ok(())
}

/// A message read from its bytes.
#[derive(Debug, Default)]
pub(crate) struct RawMessage {
    pub properties: BTreeMap<u16, Value>,
    pub recipients: Vec<BTreeMap<u16, Value>>,
    pub attachments: Vec<RawAttachment>,
    /// The attachments that could not be read.
    pub unreadable: usize,
}

/// An attachment read from its bytes.
#[derive(Debug)]
pub(crate) struct RawAttachment {
    pub properties: BTreeMap<u16, Value>,
    pub content: RawContent,
}

/// What an attachment holds.
#[derive(Debug)]
pub(crate) enum RawContent {
    /// A file's bytes.
    File(Vec<u8>),
    /// A message.
    Message(Box<RawMessage>),
}

/// Properties with those kept in sub-nodes read, and the object's sub-node of
/// [`PR_ATTACH_DATA`], when it has one. A value whose sub-node is missing is left
/// out.
fn resolve(
    blocks: &dyn Blocks,
    raw: BTreeMap<u16, Raw>,
    nodes: &SubNodes,
) -> io::Result<(BTreeMap<u16, Value>, Option<SubNode>)> {
    let mut values = BTreeMap::new();
    let mut object = None;
    for (id, property) in raw {
        match property {
            Raw::Value(value) => {
                values.insert(id, value);
            }
            Raw::SubNode { node, prop_type } => {
                if let Some(node) = nodes.get(&node) {
                    let value = raw::value(prop_type, &blocks.data(node.data)?)?;
                    values.insert(id, value);
                }
            }
            Raw::Object(node) => {
                if id == PR_ATTACH_DATA {
                    object = nodes.get(&node).copied();
                }
            }
        }
    }
    Ok((values, object))
}

/// The attachment kept in `node`: its properties, and its file or message.
pub(crate) fn attachment(blocks: &dyn Blocks, node: SubNode) -> io::Result<RawAttachment> {
    attachment_at(blocks, node, 0)
}

fn attachment_at(blocks: &dyn Blocks, node: SubNode, depth: usize) -> io::Result<RawAttachment> {
    if depth >= MAX_DEPTH {
        return Err(invalid("messages attached to one another too deep"));
    }
    let nodes = sub_nodes(blocks, node.sub_nodes)?;
    let context = raw::property_context(&blocks.data(node.data)?)?;
    let (mut properties, object) = resolve(blocks, context, &nodes)?;
    let method = properties
        .get(&PR_ATTACH_METHOD)
        .and_then(Value::as_integer);
    let content = match (object, properties.remove(&PR_ATTACH_DATA)) {
        (Some(object), _) if method == Some(EMBEDDED_MESSAGE) => {
            RawContent::Message(Box::new(message_at(blocks, object, depth + 1)?))
        }
        // An OLE object: its storage, whole.
        (Some(object), _) => RawContent::File(blocks.data(object.data)?),
        (None, Some(Value::Binary(data))) => RawContent::File(data),
        (None, _) => return Err(invalid("an attachment without data")),
    };
    Ok(RawAttachment {
        properties,
        content,
    })
}

fn message_at(blocks: &dyn Blocks, node: SubNode, depth: usize) -> io::Result<RawMessage> {
    let nodes = sub_nodes(blocks, node.sub_nodes)?;
    let context = raw::property_context(&blocks.data(node.data)?)?;
    let (properties, _) = resolve(blocks, context, &nodes)?;
    let mut message = RawMessage {
        properties,
        ..RawMessage::default()
    };
    if let Some(table) = nodes.get(&RECIPIENT_TABLE) {
        let below = sub_nodes(blocks, table.sub_nodes)?;
        let rows = raw::table_context(&blocks.data(table.data)?, &|node| {
            let node = below
                .get(&node)
                .ok_or_else(|| invalid("a table names a sub-node it does not have"))?;
            blocks.data(node.data)
        })?;
        for row in rows {
            message.recipients.push(resolve(blocks, row, &below)?.0);
        }
    }
    for (id, node) in &nodes {
        if id & 0x1F == ATTACHMENT_NODE {
            match attachment_at(blocks, *node, depth) {
                Ok(attachment) => message.attachments.push(attachment),
                Err(_) => message.unreadable += 1,
            }
        }
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::testing;

    /// Blocks kept in memory, by id.
    #[derive(Default)]
    struct Memory(BTreeMap<u64, Vec<u8>>);

    impl Blocks for Memory {
        fn data(&self, block: u64) -> io::Result<Vec<u8>> {
            self.block(block)
        }

        fn block(&self, block: u64) -> io::Result<Vec<u8>> {
            self.0
                .get(&block)
                .cloned()
                .ok_or_else(|| invalid(format!("no block {block:x}")))
        }
    }

    fn sub_node_block(entries: &[(u32, u64, u64)]) -> Vec<u8> {
        let mut out = vec![SUB_NODE_BLOCK, 0];
        out.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        for (node, data, below) in entries {
            out.extend_from_slice(&u64::from(*node).to_le_bytes());
            out.extend_from_slice(&data.to_le_bytes());
            out.extend_from_slice(&below.to_le_bytes());
        }
        out
    }

    /// A page of the block B-tree, its entries of 24 bytes.
    fn page(level: u8, entries: &[[u64; 3]]) -> Vec<u8> {
        let mut out: Vec<u8> = entries
            .iter()
            .flatten()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        out.resize(PAGE_SIZE, 0);
        out[488] = u8::try_from(entries.len()).unwrap();
        out[490] = 24;
        out[491] = level;
        out[496] = BLOCK_TREE_PAGE;
        out
    }

    #[test]
    fn finds_a_block_through_the_levels_of_the_tree() {
        let pages = BTreeMap::from([
            (0x400, page(1, &[[4, 0, 0x600], [40, 0, 0x800]])),
            (0x600, page(0, &[[4, 0x1000, 100], [8, 0x2000, 200]])),
            (0x800, page(0, &[[40, 0x3000, 300], [46, 0x4000, 400]])),
        ]);
        let find = |block| locate(|at| Ok(pages[&at].clone()), 0x400, block);
        assert_eq!(find(8).unwrap(), (0x2000, 200));
        assert_eq!(find(46).unwrap(), (0x4000, 400));
        // The lowest bit of a block id is reserved.
        assert_eq!(find(41).unwrap(), (0x3000, 300));
        assert!(find(12).is_err());
        assert!(find(2).is_err());
        assert!(locate(|_| Ok(vec![0; PAGE_SIZE]), 0, 4).is_err());
    }

    #[test]
    fn lists_sub_nodes_below_an_index() {
        let mut index = vec![SUB_NODE_BLOCK, 1, 2, 0, 0, 0, 0, 0];
        for (node, block) in [(0x25u64, 10u64), (0x692, 12)] {
            index.extend_from_slice(&node.to_le_bytes());
            index.extend_from_slice(&block.to_le_bytes());
        }
        let blocks = Memory(BTreeMap::from([
            (2, index),
            (10, sub_node_block(&[(0x25, 100, 0), (0x45, 104, 6)])),
            (12, sub_node_block(&[(0x692, 108, 0)])),
        ]));
        let nodes = sub_nodes(&blocks, 2).unwrap();
        assert_eq!(
            nodes.keys().copied().collect::<Vec<_>>(),
            [0x25, 0x45, 0x692]
        );
        assert_eq!(
            nodes[&0x45],
            SubNode {
                data: 104,
                sub_nodes: 6
            }
        );
        assert!(sub_nodes(&blocks, 0).unwrap().is_empty());
        assert!(sub_nodes(&blocks, 99).is_err());
    }

    #[test]
    fn opens_a_message_below_its_attachment_with_its_own_file() {
        // An attachment whose object is below its own node; the message has its
        // body in a sub-node, a recipient and a file.
        let mut object = 0x81C4u32.to_le_bytes().to_vec();
        object.extend_from_slice(&0u32.to_le_bytes());
        let blocks = Memory(BTreeMap::from([
            (
                4,
                testing::context(&[
                    (0x3001, raw::UNICODE, testing::utf16("Devis")),
                    (PR_ATTACH_DATA, raw::OBJECT, object),
                    (PR_ATTACH_METHOD, raw::INTEGER32, vec![5, 0, 0, 0]),
                ]),
            ),
            (6, sub_node_block(&[(0x81C4, 8, 10)])),
            (
                8,
                testing::context(&[
                    (0x0037, raw::UNICODE, testing::utf16("Devis")),
                    (
                        0x1000,
                        testing::IN_SUB_NODE | raw::UNICODE,
                        vec![0x3F, 0x81, 0, 0],
                    ),
                ]),
            ),
            (
                10,
                sub_node_block(&[(0x692, 12, 0), (0x8025, 16, 0), (0x813F, 20, 0)]),
            ),
            (
                12,
                testing::table(&[(0x3003, "a@example.test"), (0x3003, "b@example.test")]),
            ),
            (
                16,
                testing::context(&[
                    (PR_ATTACH_DATA, raw::BINARY, vec![1, 2, 3]),
                    (0x3704, raw::UNICODE, testing::utf16("a.bin")),
                    (PR_ATTACH_METHOD, raw::INTEGER32, vec![1, 0, 0, 0]),
                ]),
            ),
            (20, testing::utf16("Bonjour")),
        ]));
        let node = SubNode {
            data: 4,
            sub_nodes: 6,
        };
        let found = attachment(&blocks, node).unwrap();
        assert_eq!(found.properties[&0x3001], Value::Text("Devis".into()));
        let RawContent::Message(message) = found.content else {
            panic!("not a message");
        };
        assert_eq!(message.properties[&0x1000], Value::Text("Bonjour".into()));
        assert_eq!(message.recipients.len(), 2);
        assert_eq!(
            message.recipients[1][&0x3003],
            Value::Text("b@example.test".into())
        );
        assert_eq!(message.unreadable, 0);
        assert_eq!(message.attachments.len(), 1);
        assert!(
            matches!(&message.attachments[0].content, RawContent::File(data) if data == &[1, 2, 3])
        );

        // Without its object's node, there is nothing to give.
        let orphan = SubNode {
            data: 4,
            sub_nodes: 0,
        };
        assert!(attachment(&blocks, orphan).is_err());
    }
}
