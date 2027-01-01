//! Factorio exchange strings consist of a version byte and base64-encoded zlib data.

use data_encoding::BASE64;
use flate2::{bufread::ZlibDecoder, write::ZlibEncoder, Compression};
use serde_json::Value;
use std::io::{Read, Write};

pub(crate) const BLUEPRINT_VERSION:u64=(2u64 << 48) | (1u64 << 32) | (25u64 << 16) | 10u64;
const MAX_DOCUMENT: usize = 64 << 20;

pub fn encode(doc: &Value) -> String {
    let mut zipped = ZlibEncoder::new(Vec::new(), Compression::fast());
    zipped
        .write_all(&serde_json::to_vec(doc).expect("JSON value"))
        .expect("in-memory stream");
    format!("0{}", BASE64.encode(&zipped.finish().expect("zlib stream")))
}

pub fn decode(text: &str) -> Result<Value, String> {
    let body = text.trim().strip_prefix('0').ok_or("不支持的蓝图版本")?;
    if body.len() > MAX_DOCUMENT {
        return Err("蓝图交换串过大".into());
    }
    let data = BASE64
        .decode(body.as_bytes())
        .map_err(|_| "蓝图 Base64 无效")?;
    let mut reader = ZlibDecoder::new(data.as_slice());
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take(MAX_DOCUMENT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "蓝图压缩数据不完整")?;
    if bytes.len() > MAX_DOCUMENT || reader.total_in() != data.len() as u64 {
        return Err("蓝图超出大小上限或含多余数据".into());
    }
    let doc: Value = serde_json::from_slice(&bytes).map_err(|e| format!("蓝图 JSON 无效 · {e}"))?;
    if !(doc.get("blueprint").is_some_and(Value::is_object)
        || doc.get("blueprint_book").is_some_and(Value::is_object))
    {
        return Err("交换串中缺少蓝图或蓝图书".into());
    }
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_and_exports() {
        let doc = decode(include_str!("../docs/figures/compact.txt")).unwrap();
        assert!(doc["blueprint"]["entities"].as_array().unwrap().len() > 1000);
        assert_eq!(decode(&encode(&doc)).unwrap(), doc);
        assert!(decode("1AAAA").is_err());
        assert!(decode("0*").is_err());
        assert!(decode(&encode(&serde_json::json!({}))).is_err());
    }
}
