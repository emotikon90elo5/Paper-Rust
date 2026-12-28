//! Item stacks in vanilla's saved form, for `ItemStack.serializeAsBytes`, `serialize` and the
//! plugin host's readers of single components. The server itself holds components as their
//! network bytes; [`schema`] describes how each of them is persisted.

pub(crate) mod codec;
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

/// Gives every item in `tag` (a block entity, an entity, a player), which holds its components
/// in this server's form, those of vanilla's too, so that vanilla and Paper can read the world.
/// Reading takes this server's; others drop them when they save the item.
pub(crate) fn add_vanilla_components(tag: &mut Compound) {
    if tag.compound("paper-rs:components").is_some() {
        if let Some(stack) = crate::server::playerdata::item_from_nbt(tag).0 {
            if let Some(components) = stack::to_nbt(&Ctx::new(false), &stack, true).ok().and_then(|mut c| c.remove("components")) {
                tag.insert("components", components);
            }
        }
        return;
    }
    for value in tag.0.values_mut() {
        match value {
            Tag::Compound(c) => add_vanilla_components(c),
            Tag::List(items) => items.iter_mut().filter_map(|t| if let Tag::Compound(c) = t { Some(c) } else { None }).for_each(add_vanilla_components),
            _ => {}
        }
    }
}

/// Where an item keeps, in its custom data, what could not be read of it.
const UNREAD: &str = "paper-rs:unread";

/// Reads the `components` of an item in a world vanilla or Paper saved into `stack`. Each is
/// read by itself: one that cannot be read costs no other, and stays in the custom data.
pub(crate) fn read_saved_components(stack: &mut ItemStack, components: &Compound) {
    let ctx = Ctx::new(false);
    let mut unread = Compound::new();
    for (key, value) in components.iter() {
        let (name, removal) = key.strip_prefix('!').map_or((key.as_str(), false), |k| (k, true));
        let name = codec::qualified(name);
        let read = || -> Result<(i32, Vec<u8>)> {
            let id = codec::registry_id("minecraft:data_component_type", &name)?;
            let mut data = Vec::new();
            if !removal {
                let kind = schema::component(&name).ok_or_else(|| anyhow!("no persistent form"))?;
                kind.encode(&ctx, &modern(&name, value), &mut data)?;
            }
            Ok((id, data))
        };
        match read() {
            Ok((id, _)) if removal => stack.removed.push(id),
            Ok((id, data)) => stack.added.push((id, data)),
            Err(e) => {
                log::warn!("Could not read {name} of a saved {}: {e:#}; kept in its custom data", paper_data::items::get(stack.item as u32).map_or("item", |i| i.name));
                unread.insert(key.clone(), value.clone());
            }
        }
    }
    keep_unread(stack, unread);
    stack.added.sort();
    stack.removed.sort();
}

/// Keeps in the custom data of an item what of it this server cannot read.
pub(crate) fn keep_unread(stack: &mut ItemStack, unread: Compound) {
    let Some(ty) = paper_data::registries::id("minecraft:data_component_type", "minecraft:custom_data").map(|i| i as i32).filter(|_| !unread.is_empty()) else { return };
    let at = stack.added.iter().position(|(t, _)| *t == ty);
    let old = at.map(|at| stack.added.remove(at).1);
    let mut custom = match old.map(|data| paper_nbt::read_network(&mut data.as_slice(), LIMIT)) {
        Some(Ok(Some(Tag::Compound(custom)))) => custom,
        _ => Compound::new(),
    };
    custom.insert(UNREAD, Tag::Compound(unread));
    let mut data = Vec::new();
    paper_nbt::write_network(&mut data, &Tag::Compound(custom));
    stack.added.push((ty, data));
}

/// A component as 1.20.5 to 1.21.4 saved it, in today's form: enchantments had their levels
/// in a field of their own, and texts were JSON.
fn modern(name: &str, value: &Tag) -> Tag {
    let text = |t: &Tag| match t {
        Tag::String(s) if s.starts_with(['{', '[', '"']) => paper_protocol::text::Component::from_json_str(s).map_or_else(|_| t.clone(), |c| c.to_nbt()),
        other => other.clone(),
    };
    match (name, value) {
        ("minecraft:enchantments" | "minecraft:stored_enchantments", Tag::Compound(c)) => c.get("levels").unwrap_or(value).clone(),
        ("minecraft:custom_name" | "minecraft:item_name", t) => text(t),
        ("minecraft:lore", Tag::List(lines)) => codec::list_tag(codec::elements(&Tag::List(lines.clone())).unwrap_or_default().iter().map(text).collect()),
        _ => value.clone(),
    }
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
