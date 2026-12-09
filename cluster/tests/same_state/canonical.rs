//! A state written out in one fixed way: its own encoding, with the entries
//! of every map, at any depth, put in one order. Two states that are the same
//! give the same bytes, and the same bytes are the same state; the state's
//! own encoding cannot say that, since a map encodes in no set order.

use prost::Message;
use prost_reflect::{DescriptorPool, MessageDescriptor};

/// The descriptor of the cluster's state, read from the protocol's own
/// files.
pub fn descriptor() -> MessageDescriptor {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = protox::compile(
        [
            "virtax/cluster/cluster.proto",
            "virtax/cluster/ingress.proto",
            "virtax/cluster/services.proto",
            "virtax/cluster/hosted.proto",
            "virtax/cluster/access.proto",
            "virtax/cluster/storage.proto",
            "virtax/cluster/replica.proto",
            "virtax/cluster/nodes.proto",
            "virtax/cluster/changes.proto",
        ],
        [here.join("proto"), here.join("../machine/proto")],
    )
    .expect("the protocol compiles");
    DescriptorPool::from_file_descriptor_set(files)
        .expect("the protocol's descriptors")
        .get_message_by_name("virtax.cluster.State")
        .expect("the state's descriptor")
}

/// What a field of a message is, for writing the message out: a map, whose
/// entries are put in order, a message to write out the same way, or
/// anything else, kept as it is encoded.
#[derive(Clone)]
enum Field {
    Map(Option<String>),
    Message(String),
    Other,
}

/// The fields of every message the state is made of, by name and number.
pub struct Shape(std::collections::HashMap<String, std::collections::HashMap<u32, Field>>);

impl Shape {
    pub fn of(state: &MessageDescriptor) -> Self {
        let mut shape = std::collections::HashMap::new();
        let mut waiting = vec![state.clone()];
        while let Some(message) = waiting.pop() {
            if shape.contains_key(message.full_name()) {
                continue;
            }
            let mut fields = std::collections::HashMap::new();
            for field in message.fields() {
                let kind = match field.kind() {
                    prost_reflect::Kind::Message(inner) if field.is_map() => {
                        let value = inner.map_entry_value_field();
                        let value = match value.kind() {
                            prost_reflect::Kind::Message(of) => {
                                waiting.push(of.clone());
                                Some(of.full_name().to_owned())
                            }
                            _ => None,
                        };
                        Field::Map(value)
                    }
                    prost_reflect::Kind::Message(inner) => {
                        waiting.push(inner.clone());
                        Field::Message(inner.full_name().to_owned())
                    }
                    _ => Field::Other,
                };
                fields.insert(field.number(), kind);
            }
            shape.insert(message.full_name().to_owned(), fields);
        }
        Self(shape)
    }
}

/// `state` written out in the one fixed way: its own encoding, in which only
/// the entries of each map, at any depth, are put in one order.
pub fn canonical(shape: &Shape, state: &impl Message) -> Vec<u8> {
    let mut out = Vec::new();
    written(
        shape,
        "virtax.cluster.State",
        &state.encode_to_vec(),
        &mut out,
    );
    out
}

fn varint(bytes: &[u8], at: &mut usize) -> u64 {
    let mut value = 0u64;
    let mut shift = 0;
    loop {
        let byte = bytes[*at];
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return value;
        }
        shift += 7;
    }
}

fn put_varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn written(shape: &Shape, message: &str, bytes: &[u8], out: &mut Vec<u8>) {
    let fields = &shape.0[message];
    let mut at = 0;
    let mut entries: Vec<Vec<u8>> = Vec::new();
    let mut entries_of: Option<u64> = None;
    let flush = |entries: &mut Vec<Vec<u8>>, of: &mut Option<u64>, out: &mut Vec<u8>| {
        if let Some(tag) = of.take() {
            entries.sort();
            for entry in entries.drain(..) {
                put_varint(tag, out);
                put_varint(entry.len() as u64, out);
                out.extend_from_slice(&entry);
            }
        }
    };
    while at < bytes.len() {
        let tag = varint(bytes, &mut at);
        let number = (tag >> 3) as u32;
        let field = fields.get(&number).cloned().unwrap_or(Field::Other);
        if entries_of.is_some_and(|of| of != tag) {
            flush(&mut entries, &mut entries_of, out);
        }
        match tag & 7 {
            0 => {
                let begun = at;
                varint(bytes, &mut at);
                put_varint(tag, out);
                out.extend_from_slice(&bytes[begun..at]);
            }
            1 => {
                put_varint(tag, out);
                out.extend_from_slice(&bytes[at..at + 8]);
                at += 8;
            }
            5 => {
                put_varint(tag, out);
                out.extend_from_slice(&bytes[at..at + 4]);
                at += 4;
            }
            _ => {
                let length = varint(bytes, &mut at) as usize;
                let inner = &bytes[at..at + length];
                at += length;
                match field {
                    Field::Map(value) => {
                        entries_of = Some(tag);
                        entries.push(entry(shape, value.as_deref(), inner));
                    }
                    Field::Message(of) => {
                        let mut done = Vec::new();
                        written(shape, &of, inner, &mut done);
                        put_varint(tag, out);
                        put_varint(done.len() as u64, out);
                        out.extend_from_slice(&done);
                    }
                    Field::Other => {
                        put_varint(tag, out);
                        put_varint(length as u64, out);
                        out.extend_from_slice(inner);
                    }
                }
            }
        }
    }
    flush(&mut entries, &mut entries_of, out);
}

/// A map's entry with its value written out the one way, when it is a
/// message.
fn entry(shape: &Shape, value: Option<&str>, bytes: &[u8]) -> Vec<u8> {
    let Some(value) = value else {
        return bytes.to_vec();
    };
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let tag = varint(bytes, &mut at);
        match (tag >> 3, tag & 7) {
            (2, 2) => {
                let length = varint(bytes, &mut at) as usize;
                let mut done = Vec::new();
                written(shape, value, &bytes[at..at + length], &mut done);
                at += length;
                put_varint(tag, &mut out);
                put_varint(done.len() as u64, &mut out);
                out.extend_from_slice(&done);
            }
            (_, 0) => {
                let begun = at;
                varint(bytes, &mut at);
                put_varint(tag, &mut out);
                out.extend_from_slice(&bytes[begun..at]);
            }
            (_, 1) => {
                put_varint(tag, &mut out);
                out.extend_from_slice(&bytes[at..at + 8]);
                at += 8;
            }
            (_, 5) => {
                put_varint(tag, &mut out);
                out.extend_from_slice(&bytes[at..at + 4]);
                at += 4;
            }
            _ => {
                let length = varint(bytes, &mut at) as usize;
                put_varint(tag, &mut out);
                put_varint(length as u64, &mut out);
                out.extend_from_slice(&bytes[at..at + length]);
                at += length;
            }
        }
    }
    out
}
