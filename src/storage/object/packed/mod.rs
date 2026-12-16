//! This module deals with packfiles
//!
//! References:
//! - <https://git-scm.com/docs/pack-format>
//! - <https://git-scm.com/book/en/v2/Git-Internals-Packfiles>
//!
//! In particular, this deals with version 2 of the packfile format.

#[cfg(feature = "native")]
pub mod builder;
pub mod delta;
pub mod idx;
#[cfg(feature = "native")]
pub mod idx_builder;
mod object;
pub mod stream;

pub use object::*;

use std::collections::HashSet;
#[cfg(feature = "native")]
use std::{fs::File, path::PathBuf, sync::Arc};

#[cfg(feature = "native")]
use memmap2::Mmap;
use winnow::token::take;
use winnow::{ModalResult, Parser, binary::be_u32, combinator::seq, error::StrContext, token::any};

#[cfg(feature = "native")]
use crate::storage::object::{LazyObject, ObjectDb, packed::stream::PackStream};
use crate::{
    TinygitError,
    ende::{Decode, Encode},
    error::ParserContext,
    object::hash::ObjectHash,
    parsing::{ParseNextExt, Stream},
    storage::object::{
        RawObject,
        packed::{delta::Instruction, idx::PackIndex},
    },
};

/// Holds a handle to an memory-mapped packfile along with its [PackIndex].
///
/// It should be noted that this does not support indexless packfiles. For operations where they are
/// required (which are very rare), one should prefer to use the parser manually.
#[cfg(feature = "native")]
#[derive(Debug)]
pub struct Packfile {
    pub pack: (PathBuf, Mmap),
    pub idx: PackIndex,

    /// The amount of objects contained in the packfile.
    pub objects_count: u32,

    /// The name of the packfile, excluding the "pack-" extension. This is generally a hash, but we
    /// don't parse it or treat it as such at the moment.
    pub name: String,
}

#[cfg(feature = "native")]
impl Packfile {
    /// Creates an instance of [Packfile]. This memory maps the pack and (if present) index file,
    /// and parses their headers.
    pub fn open(pack_path: PathBuf, idx_path: PathBuf) -> Result<Self, TinygitError> {
        // open packfile
        let pack_file = File::open(&pack_path)?;
        let pack_buf = unsafe { Mmap::map(&pack_file) }?;

        // extract pack name
        let stem = pack_path.file_stem().unwrap_or_default().to_string_lossy();

        let name = stem
            .strip_prefix("pack-")
            .map(str::to_owned)
            .unwrap_or_else(|| stem.to_string());

        let pack = (pack_path, pack_buf);

        // read packfile header
        let pack_header = PackfileHeader::decode_bytes_with_context(
            pack.1.get(..12).ok_or(TinygitError::InvalidPackIndex)?,
            ParserContext::File(pack.0.to_owned()),
        )?;

        // if present, open idx
        let idx = PackIndex::open(idx_path)?;

        Ok(Self {
            pack,
            idx,
            name,
            objects_count: pack_header.objects,
        })
    }

    /// Returns an iterator over the objects of the packfile.
    pub fn objects<'a>(&'a self) -> PackStream<'a> {
        let mut buf = Stream::new(&self.pack.1[..]);
        let _: ModalResult<_> = take(12usize).parse_next(&mut buf);

        PackStream::new_from_stream(
            buf,
            self.objects_count as usize,
            ParserContext::File(self.path().to_owned()),
        )
    }

    /// Returns an iterator over the objects of the packfile as [LazyObject]s.
    pub fn lazy_objects(self: Arc<Self>) -> impl Iterator<Item = LazyObject> {
        let count = self.idx.len();

        (0..count).map(move |i| {
            let offset = self.idx.offset_at(i);
            LazyObject::Packed(Arc::clone(&self), offset)
        })
    }

    /// Reads an object at a specific offset of the packfile and returns it.
    ///
    /// This does not resolve the deltas.
    pub fn read_object_at_offset(&self, offset: usize) -> Result<PackedObject, TinygitError> {
        read_object_at_offset(
            &self.pack.1,
            offset,
            &ParserContext::File(self.path().to_owned()),
        )
    }

    /// Reads an object by its ID ([ObjectHash]) from the packfile and returns it.
    ///
    /// This does not resolve the deltas.
    pub fn read_object_by_id(&self, hash: ObjectHash) -> Result<PackedObject, TinygitError> {
        let offset = self.idx.lookup(hash).ok_or(TinygitError::ObjectNotFound)?;

        self.read_object_at_offset(offset)
    }

    /// Reads and resolves a [`RawObject`] by its ID ([`ObjectHash`]) from the packfile.
    pub fn raw_object(&self, hash: &ObjectHash) -> Result<RawObject, TinygitError> {
        let packed = self.read_object_by_id(hash.clone())?;
        self.resolve(packed)
    }

    /// Resolves a [PackedObject] into a [RawObject], resolving the deltas if it is deltified.
    pub fn resolve(&self, object: PackedObject) -> Result<RawObject, TinygitError> {
        resolve(
            &self.pack.1,
            &self.idx,
            object,
            &ParserContext::File(self.path().to_owned()),
        )
    }

    /// Returns the path of the packfile.
    pub fn path(&self) -> &PathBuf {
        &self.pack.0
    }
}

/// Reads and resolves an object from a pack and its index.
pub fn raw_object_from_pack(
    pack: &[u8],
    index: &PackIndex,
    hash: &ObjectHash,
    context: ParserContext,
) -> Result<RawObject, TinygitError> {
    let header = pack.get(..12).ok_or(TinygitError::InvalidPackIndex)?;
    let header = PackfileHeader::decode_bytes_with_context(header, context.clone())?;
    let checksum: &[u8] = (&index.pack_checksum).into();
    if header.objects as usize != index.len() || !pack.ends_with(checksum) {
        return Err(TinygitError::InvalidPackIndex);
    }

    let offset = index
        .lookup(hash.clone())
        .ok_or(TinygitError::ObjectNotFound)?;
    let object = read_object_at_offset(pack, offset, &context)?;
    resolve(pack, index, object, &context)
}

fn read_object_at_offset(
    pack: &[u8],
    offset: usize,
    context: &ParserContext,
) -> Result<PackedObject, TinygitError> {
    let end = pack.len().saturating_sub(20);
    if !(12..end).contains(&offset) {
        return Err(TinygitError::InvalidPackIndex);
    }

    let mut stream = Stream::new(&pack[..end]);
    take(offset)
        .parse_next(&mut stream)
        .context_err(context.clone(), &stream)?;
    PackedObject::parse
        .parse_next(&mut stream)
        .context_err(context.clone(), &stream)
}

fn resolve(
    pack: &[u8],
    index: &PackIndex,
    mut object: PackedObject,
    context: &ParserContext,
) -> Result<RawObject, TinygitError> {
    let mut seen = HashSet::new();
    let mut deltas = Vec::new();
    let mut raw = loop {
        match object {
            PackedObject::Undeltified(_, object) => break object.into_inner(),
            PackedObject::Deltified(offset, deltified) => {
                if !seen.insert(offset) {
                    return Err(TinygitError::InvalidInstruction);
                }
                let (base, delta) = deltified.into_inner();
                let offset = match base {
                    BaseObject::Ref(id) => index.lookup(id).ok_or(TinygitError::ObjectNotFound)?,
                    BaseObject::Ofs(offset) => usize::try_from(offset)?,
                };
                deltas.push(delta);
                object = read_object_at_offset(pack, offset, context)?;
            }
        }
    };

    while let Some(delta) = deltas.pop() {
        let len = raw.bytes.len() as u64;
        if delta.base_object_size != len || delta.deltified_object_size > MAX_BUF_SIZE {
            return Err(TinygitError::InvalidInstruction);
        }
        let mut size = 0;
        for instruction in &delta.instructions {
            size += match instruction {
                Instruction::Insert(data) => data.0.len() as u64,
                Instruction::Copy(copy) if copy.offset <= len && copy.size <= len - copy.offset => {
                    copy.size
                }
                Instruction::Copy(_) => return Err(TinygitError::InvalidInstruction),
            };
            if size > delta.deltified_object_size {
                return Err(TinygitError::InvalidInstruction);
            }
        }
        if size != delta.deltified_object_size {
            return Err(TinygitError::InvalidInstruction);
        }
        raw = raw.apply_delta(delta);
    }

    Ok(raw)
}

#[cfg(feature = "native")]
impl PartialEq for Packfile {
    fn eq(&self, other: &Self) -> bool {
        self.path() == other.path()
            && self.idx == other.idx
            && self.objects_count == other.objects_count
    }
}

#[cfg(feature = "native")]
impl Eq for Packfile {}

#[cfg(feature = "native")]
impl ObjectDb for Packfile {
    fn raw_object(&self, hash: &ObjectHash) -> Result<RawObject, TinygitError> {
        self.raw_object(hash)
    }
}

#[derive(Debug, PartialEq)]
pub struct PackfileHeader {
    /// The amount of objects contained in the packfile.
    pub objects: u32,
}

impl PackfileHeader {
    pub fn new(objects: u32) -> Self {
        Self { objects }
    }
}

impl Encode for PackfileHeader {
    fn encode<W: std::io::prelude::Write>(&self, writer: &mut W) -> Result<(), TinygitError> {
        write!(writer, "PACK")?;
        writer.write_all(&[0x00, 0x00, 0x00, 0x02])?;
        writer.write_all(&self.objects.to_be_bytes())?;

        Ok(())
    }
}

impl Decode for PackfileHeader {
    fn parse(input: &mut Stream<'_>) -> ModalResult<Self> {
        seq! {PackfileHeader {
            _: "PACK".context(StrContext::Label("magic bytes")),
            _: seq!(0x00, 0x00, 0x00, 0x02).context(StrContext::Label("packfile version")),
            objects: be_u32.context(StrContext::Label("objects amount"))
        }}
        .context(StrContext::Label("packfile header"))
        .parse_next(input)
    }
}

pub fn offset(input: &mut Stream<'_>) -> ModalResult<u64> {
    let mut current_byte = any.parse_next(input)?;
    let mut value = (current_byte & 0b0111_1111) as u64;

    while current_byte >= 128 {
        current_byte = any.parse_next(input)?;

        let chunk = (current_byte & 0b0111_1111) as u64;

        match value.checked_add(1) {
            Some(val) => value = val,
            None => break,
        }
        value = (value << 7) | chunk;
    }

    Ok(value)
}

pub fn size(input: &mut Stream<'_>) -> ModalResult<u64> {
    let mut current_byte = any.parse_next(input)?;
    let mut value = (current_byte & 0b0111_1111) as u64;
    let mut pos = 7;

    while current_byte >= 128 && pos < 70 {
        current_byte = any.parse_next(input)?;

        // these are the bits that constitute the size, which is the byte as-is, but with the first
        // bit masked off as it's the continuation bit
        let chunk = (current_byte & 0b0111_1111) as u64;

        value |= chunk << pos;
        pos += 7;
    }

    Ok(value)
}
