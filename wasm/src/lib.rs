use tinygit::{
    ParserContext, TinygitError,
    object::{ObjectType, hash::ObjectHash},
    storage::object::RawObject,
};
use wasm_bindgen::prelude::*;

fn js_error(error: TinygitError) -> JsError {
    JsError::new(&error.to_string())
}

#[wasm_bindgen]
pub struct GitObject(RawObject);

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
    if raw.clone().hash().map_err(js_error)? != expected {
        return Err(JsError::new("loose object does not match its ID"));
    }
    Ok(GitObject(raw))
}
