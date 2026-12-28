//! Records as they travel and as the agent keeps them on disk.

use record::{Id, Origin, Record};

use crate::Failure;
use crate::proto::forklore as wire;

pub fn id(bytes: &[u8]) -> Result<Id, Failure> {
    bytes.try_into().map_err(|_| format!("{} bytes are no id", bytes.len()).into())
}

fn maybe_id(bytes: Option<&Vec<u8>>) -> Result<Option<Id>, Failure> {
    bytes.map(|bytes| id(bytes)).transpose()
}

pub fn hash(bytes: &[u8]) -> Result<record::Hash, Failure> {
    bytes.try_into().map_err(|_| format!("{} bytes are no hash", bytes.len()).into())
}

pub fn to_wire(record: &Record) -> wire::Record {
    let bytes = |id: &Option<Id>| id.map(|id| id.to_vec());
    wire::Record {
        parent: record.parent.to_vec(),
        before: bytes(&record.before),
        after: bytes(&record.after),
        origin_generation: bytes(&record.origin.generation),
        source: record.origin.source.to_vec(),
        epoch: record.origin.epoch,
        start: record.origin.start,
        end: record.origin.end,
        doubt: record.doubt.into(),
        nonce: record.nonce.to_vec(),
        monotonic: record.monotonic,
        wall: record.wall,
        stream: record.stream.clone(),
        body: record.body.clone(),
        newline: record.newline,
    }
}

pub fn from_wire(record: wire::Record) -> Result<Record, Failure> {
    Ok(Record {
        parent: hash(&record.parent)?,
        before: maybe_id(record.before.as_ref())?,
        after: maybe_id(record.after.as_ref())?,
        origin: Origin {
            generation: maybe_id(record.origin_generation.as_ref())?,
            source: id(&record.source)?,
            epoch: record.epoch,
            start: record.start,
            end: record.end,
        },
        doubt: u8::try_from(record.doubt)?,
        nonce: id(&record.nonce)?,
        monotonic: record.monotonic,
        wall: record.wall,
        stream: record.stream,
        body: record.body,
        newline: record.newline,
    })
}
