use std::{fs, path::PathBuf, sync::Arc};

use crate::{
    TinygitError,
    error::ParserContext,
    object::{Object, hash::ObjectHash},
    storage::object::{RawObject, packed::Packfile},
};

/// An object which has not been loaded yet.
///
/// At any given time it can be turned into a real [Object] using [`Self::into_object`].
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum LazyObject {
    Loose(PathBuf),
    Packed(Arc<Packfile>, usize),
}

impl LazyObject {
    #[must_use]
    pub fn loose(path: PathBuf) -> Self {
        Self::Loose(path)
    }

    /// Reads and decompresses the object into a [RawObject] container.
    pub fn into_raw(&self) -> Result<RawObject, TinygitError> {
        match self {
            Self::Loose(path) => {
                RawObject::decode_compressed(&fs::read(path)?, ParserContext::File(path.clone()))
            }
            Self::Packed(packfile, offset) => {
                let packed_obj = packfile.read_object_at_offset(*offset)?;

                packfile.resolve(packed_obj)
            }
        }
    }

    /// Reads and parses the full object.
    pub fn into_object(&self) -> Result<Object, TinygitError> {
        let raw = self.into_raw()?;

        let context = match self {
            LazyObject::Loose(path) => ParserContext::File(path.to_owned()),
            LazyObject::Packed(packfile, _) => ParserContext::File(packfile.path().to_owned()),
        };

        raw.into_object(context)
    }

    pub fn hash(&self) -> Result<ObjectHash, TinygitError> {
        match self {
            Self::Loose(path) => path.try_into(),
            Self::Packed(_packfile, _offset) => {
                let raw = self.into_raw()?;

                raw.hash()
            }
        }
    }
}
