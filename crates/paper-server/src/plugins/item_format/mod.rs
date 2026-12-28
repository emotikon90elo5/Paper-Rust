//! Item stacks in vanilla's saved form, for `ItemStack.serializeAsBytes`, `serialize` and the
//! plugin host's readers of single components. The server itself holds components as their
//! network bytes; [`schema`] describes how each of them is persisted.

mod codec;
mod schema;
mod snbt;
mod stack;
#[cfg(test)]
mod tests;

use super::api::{item_value, slot_from};
use anyhow::{anyhow, bail, Result};
use codec::Ctx;
use paper_bridge::{bmap, Value};
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::Reader;
use paper_protocol::types::{ItemStack, Slot};
use std::io::{Read, Write};

/// Unpacked item data larger than this is refused.
const LIMIT: usize = 16 << 20;

/// How strictly to read data of `version`: data of an older version is read in today's format,
/// and refused if it has anything that format does not.
fn context(version: Option<i32>) -> Result<Ctx> {
    let current = paper_data::DATA_VERSION as i32;
    match version {
        Some(v) if v > current => bail!("this item is from a newer version of Minecraft (data version {v}, this server's is {current})"),
        Some(v) => Ok(Ctx::new(v < current)),
        None => Ok(Ctx::new(true)),
    }
}

fn stack_of(slot: &Slot) -> Result<&ItemStack> {
    slot.0.as_ref().filter(|s| s.count > 0 && s.item != 0).ok_or_else(|| anyhow!("air cannot be serialized"))
}

/// Gzipped NBT with a `DataVersion`, as `ItemStack.serializeAsBytes` writes.
pub fn to_bytes(slot: &Slot) -> Result<Vec<u8>> {
    let mut tag = stack::to_nbt(&Ctx::new(false), stack_of(slot)?, true)?;
    tag.insert("DataVersion", Tag::Int(paper_data::DATA_VERSION as i32));
    let mut plain = Vec::new();
    paper_nbt::write_named(&mut plain, "", &tag);
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(&plain)?;
    Ok(gzip.finish()?)
}

pub fn from_bytes(bytes: &[u8]) -> Result<Slot> {
    let mut plain = Vec::new();
    flate2::read::GzDecoder::new(bytes).take(LIMIT as u64 + 1).read_to_end(&mut plain)?;
    if plain.len() > LIMIT {
        bail!("item data too large");
    }
    let (_, tag) = paper_nbt::read_named(&mut plain.as_slice(), LIMIT)?;
    let ctx = context(tag.i32("DataVersion"))?;
    Ok(Slot(Some(stack::from_nbt(&ctx, &tag)?)))
}

/// The map `ItemStack.serialize` returns: each component as SNBT text.
pub fn to_map(slot: &Slot) -> Result<Value> {
    let tag = stack::to_nbt(&Ctx::new(false), stack_of(slot)?, true)?;
    let text_map = |c: &Compound, f: &dyn Fn(&Tag) -> String| Value::Map(c.iter().map(|(k, v)| (k.clone(), Value::Str(f(v)))).collect());
    let mut out = bmap! {
        "DataVersion" => paper_data::DATA_VERSION as i32,
        "id" => tag.string("id").unwrap_or_default(),
        "count" => tag.i32("count").unwrap_or(1),
    };
    if let Some(components) = tag.compound("components") {
        out.set("components", text_map(components, &snbt::print));
    }
    if let Some(raw) = tag.compound("paper-rs:raw") {
        out.set("paper-rs:raw", text_map(raw, &|t| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, t.as_byte_array().unwrap_or_default())));
    }
    Ok(out)
}

pub fn from_map(map: &Value) -> Result<Slot> {
    let entries = |key: &str| match map.get(key) {
        Value::Null => Ok(Vec::new()),
        Value::Map(m) => m.iter().map(|(k, v)| v.as_str().map(|v| (k.to_string(), v)).ok_or_else(|| anyhow!("{key} holds text"))).collect(),
        _ => Err(anyhow!("{key} is not a map")),
    };
    let mut tag = Compound::new().with("id", Tag::String(map.str("id").ok_or_else(|| anyhow!("an item without an id"))?.to_owned()));
    if let Some(count) = map.i32("count") {
        tag.insert("count", Tag::Int(count));
    }
    let mut components = Compound::new();
    for (key, text) in entries("components")? {
        components.insert(key.clone(), snbt::parse(text).map_err(|e| anyhow!("component {key}: {e:#}"))?);
    }
    tag.insert("components", Tag::Compound(components));
    let mut raw = Compound::new();
    for (key, text) in entries("paper-rs:raw")? {
        raw.insert(key, Tag::ByteArray(base64::Engine::decode(&base64::engine::general_purpose::STANDARD, text)?));
    }
    if !raw.is_empty() {
        tag.insert("paper-rs:raw", Tag::Compound(raw));
    }
    let ctx = context(map.i32("DataVersion"))?;
    Ok(Slot(Some(stack::from_nbt(&ctx, &tag)?)))
}

/// A component's network bytes as the network bytes of its persistent form (one NBT tag).
pub fn component_to_nbt(name: &str, data: &[u8]) -> Result<Vec<u8>> {
    let kind = schema::component(name).ok_or_else(|| anyhow!("{name} has no persistent form"))?;
    let mut r = Reader::new(data);
    let tag = kind.decode(&Ctx::new(false), &mut r)?;
    r.finish()?;
    let mut out = Vec::new();
    paper_nbt::write_network(&mut out, &tag);
    Ok(out)
}

/// The inverse of [`component_to_nbt`].
pub fn component_from_nbt(name: &str, nbt: &[u8]) -> Result<Vec<u8>> {
    let kind = schema::component(name).ok_or_else(|| anyhow!("{name} has no persistent form"))?;
    let tag = paper_nbt::read_network(&mut { nbt }, LIMIT)?.ok_or_else(|| anyhow!("missing NBT"))?;
    let mut out = Vec::new();
    kind.encode(&Ctx::new(false), &tag, &mut out)?;
    Ok(out)
}

/// The plugin host's `item.*` calls.
pub(super) fn handle(method: &str, args: &Value) -> Result<Value> {
    let bytes = |key: &str| args.get(key).as_bytes().ok_or_else(|| anyhow!("missing {key}"));
    let name = || args.str("type").ok_or_else(|| anyhow!("missing type"));
    Ok(match method {
        "item.to_bytes" => Value::Bytes(to_bytes(&slot_from(args.get("item"))?)?.into()),
        "item.from_bytes" => item_value(&from_bytes(bytes("bytes")?)?),
        "item.to_map" => to_map(&slot_from(args.get("item"))?)?,
        "item.from_map" => item_value(&from_map(args.get("map"))?),
        "item.component_to_nbt" => Value::Bytes(component_to_nbt(name()?, bytes("data")?)?.into()),
        "item.component_from_nbt" => Value::Bytes(component_from_nbt(name()?, bytes("nbt")?)?.into()),
        other => bail!("unknown method {other}"),
    })
}
