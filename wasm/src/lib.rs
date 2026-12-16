use serde::Serialize;
use serde_bytes::ByteBuf;
use tinygit::{
    ParserContext, TinygitError,
    ende::{Decode, Encode},
    object::{Object, ObjectType, hash::ObjectHash},
    storage::{
        index::{Flags, Index, IndexEntry, Mode, ObjectType as IndexObjectType},
        object::{
            RawObject,
            packed::{idx::PackIndex, raw_object_from_pack},
        },
        reference::{RefPointer, db},
    },
};
use wasm_bindgen::prelude::*;

fn js_error(error: TinygitError) -> JsError {
    JsError::new(&error.to_string())
}

#[wasm_bindgen]
pub struct GitObject(RawObject);

impl GitObject {
    fn checked(raw: RawObject, expected: ObjectHash) -> Result<Self, JsError> {
        if raw.clone().hash().map_err(js_error)? != expected {
            return Err(JsError::new("object does not match its ID"));
        }
        Ok(Self(raw))
    }
}

#[wasm_bindgen]
impl GitObject {
    #[wasm_bindgen(getter, js_name = type)]
    pub fn kind(&self) -> String {
        let kind: &str = self.0.r#type.into();
        kind.into()
    }

    #[wasm_bindgen(getter)]
    pub fn bytes(&self) -> Vec<u8> {
        self.0.bytes.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn size(&self) -> usize {
        self.0.bytes.len()
    }

    pub fn parse(&self) -> Result<JsValue, JsError> {
        let parsed = match self.0.into_object(ParserContext::None).map_err(js_error)? {
            Object::Blob(blob) => Parsed::Blob {
                bytes: blob.0.into(),
            },
            Object::Commit(commit) => Parsed::Commit {
                commit: CommitView {
                    tree: commit.tree.to_string(),
                    parents: commit.parents.iter().map(ToString::to_string).collect(),
                    description: Vec::from(commit.description).into(),
                },
            },
            Object::Tree(tree) => Parsed::Tree {
                entries: tree
                    .entries
                    .into_iter()
                    .map(|(key, entry)| TreeEntry {
                        name: Vec::from(key.name.into_inner()).into(),
                        mode: key.mode,
                        hash: entry.object.to_string(),
                    })
                    .collect(),
            },
            Object::Tag(tag) => Parsed::Tag {
                target: tag.target.0.to_string(),
                name: tag.name.into_inner(),
            },
        };
        serde_wasm_bindgen::to_value(&parsed).map_err(|error| JsError::new(&error.to_string()))
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Parsed {
    Blob { bytes: ByteBuf },
    Tree { entries: Vec<TreeEntry> },
    Commit { commit: CommitView },
    Tag { target: String, name: String },
}

#[derive(Serialize)]
struct CommitView {
    tree: String,
    parents: Vec<String>,
    description: ByteBuf,
}

#[derive(Serialize)]
struct TreeEntry {
    name: ByteBuf,
    mode: u16,
    hash: String,
}

#[wasm_bindgen]
pub struct Reference(RefPointer);

#[wasm_bindgen]
impl Reference {
    #[wasm_bindgen(getter)]
    pub fn hash(&self) -> Option<String> {
        match &self.0 {
            RefPointer::Hash(hash) => Some(hash.to_string()),
            RefPointer::Symbolic(_) => None,
        }
    }

    #[wasm_bindgen(getter)]
    pub fn target(&self) -> Option<String> {
        match &self.0 {
            RefPointer::Symbolic(target) => Some(target.clone()),
            RefPointer::Hash(_) => None,
        }
    }
}

#[wasm_bindgen(js_name = decodeRef)]
pub fn decode_ref(input: &[u8]) -> Result<Reference, JsError> {
    RefPointer::decode_bytes(input)
        .map(Reference)
        .map_err(js_error)
}

#[wasm_bindgen(js_name = lookupPackedRef)]
pub fn lookup_packed_ref(input: &[u8], name: &str) -> Result<Option<Reference>, JsError> {
    match db::lookup_bytes(input, name, ParserContext::None) {
        Ok(reference) => Ok(Some(Reference(reference.pointer))),
        Err(TinygitError::RefNotFound) => Ok(None),
        Err(err) => Err(js_error(err)),
    }
}

#[wasm_bindgen]
pub struct LooseBlob {
    hash: String,
    compressed: Vec<u8>,
}

#[wasm_bindgen]
impl LooseBlob {
    #[wasm_bindgen(getter)]
    pub fn hash(&self) -> String {
        self.hash.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn compressed(&self) -> Vec<u8> {
        self.compressed.clone()
    }
}

#[wasm_bindgen(js_name = prepareBlob)]
pub fn prepare_blob(bytes: Vec<u8>) -> Result<LooseBlob, JsError> {
    let raw = RawObject::new(ObjectType::Blob, bytes);
    let mut compressed = Vec::new();
    raw.encode_compressed(&mut compressed).map_err(js_error)?;
    let hash = raw.hash().map_err(js_error)?.to_string();
    Ok(LooseBlob { hash, compressed })
}

#[wasm_bindgen(js_name = decodeLooseObject)]
pub fn decode_loose_object(bytes: &[u8], id: &str) -> Result<GitObject, JsError> {
    let expected: ObjectHash = id.parse().map_err(js_error)?;
    let raw = RawObject::decode_compressed(bytes, ParserContext::None).map_err(js_error)?;
    GitObject::checked(raw, expected)
}

#[wasm_bindgen]
pub struct IndexedPack(PackIndex);

#[wasm_bindgen]
impl IndexedPack {
    #[wasm_bindgen(constructor)]
    pub fn new(path: String, bytes: &[u8]) -> Result<Self, JsError> {
        PackIndex::from_bytes(path.into(), bytes)
            .map(Self)
            .map_err(js_error)
    }

    pub fn contains(&self, id: &str) -> Result<bool, JsError> {
        Ok(self.0.lookup(id.parse().map_err(js_error)?).is_some())
    }

    pub fn read(&self, pack: &PackData, id: &str) -> Result<GitObject, JsError> {
        let id = id.parse().map_err(js_error)?;
        let raw = raw_object_from_pack(
            &pack.0,
            &self.0,
            &id,
            ParserContext::File(self.0.path.with_extension("pack")),
        )
        .map_err(js_error)?;
        GitObject::checked(raw, id)
    }
}

#[wasm_bindgen]
pub struct PackData(Vec<u8>);

#[wasm_bindgen]
impl PackData {
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

#[wasm_bindgen(js_name = stageFile)]
pub fn stage_file(
    index: Option<Vec<u8>>,
    path: Vec<u8>,
    hash: &str,
    size: u32,
    mode: u16,
) -> Result<Vec<u8>, JsError> {
    if path.split(|byte| *byte == b'/').any(|part| {
        part.is_empty()
            || part == b"."
            || part == b".."
            || part.eq_ignore_ascii_case(b".git")
            || part.contains(&0)
    }) {
        return Err(JsError::new("invalid index path"));
    }
    let mut index = match index {
        Some(bytes) => Index::from_bytes("index".into(), &bytes).map_err(js_error)?,
        None => Index::new("index".into()),
    };
    if index.has_extensions()
        || index
            .entries()
            .any(|entry| entry.flags.stage() != 0 || entry.flags.extended())
    {
        return Err(JsError::new(
            "cannot rewrite an index with extensions or conflict entries",
        ));
    }
    let mode = match mode {
        0o100644 | 0o100755 => {
            Mode::try_new(IndexObjectType::Regular, mode & 0o777).map_err(js_error)?
        }
        _ => return Err(JsError::new("expected a regular file mode")),
    };

    index.retain(|entry| {
        let existing = entry.path_name.as_slice();
        !(existing.starts_with(&path) && existing.get(path.len()) == Some(&b'/')
            || path.starts_with(existing) && path.get(existing.len()) == Some(&b'/'))
    });
    index.add_entry(IndexEntry {
        ctime_seconds: 0,
        ctime_ns_fractions: 0,
        mtime_seconds: 0,
        mtime_ns_fractions: 0,
        dev: 0,
        ino: 0,
        mode,
        uid: 0,
        gid: 0,
        file_size: size,
        hash: hash.parse().map_err(js_error)?,
        flags: Flags::try_new(false, false, 0, path.len().min(0xfff) as u16).map_err(js_error)?,
        path_name: path.into(),
    });
    let mut bytes = Vec::new();
    index.encode(&mut bytes).map_err(js_error)?;
    Ok(bytes)
}
