//! Item stacks as vanilla's `ItemStack.CODEC` writes them:
//! `{id, count, components: {type: value, "!type": {}}}`.
//!
//! Nothing may be lost. A component without a persistent form, or whose form would not give
//! back the same bytes, is kept as those bytes under `paper-rs:raw` beside `components`
//! (vanilla's codec ignores fields it does not know).

use super::codec::{compound, int, registry_id, registry_name, string, Ctx};
use super::schema;
use anyhow::{anyhow, bail, Context, Result};
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::{Reader, WriteExt};
use paper_protocol::types::ItemStack;

const RAW: &str = "paper-rs:raw";
const COMPONENT_TYPE: &str = "minecraft:data_component_type";

/// The persistent form of a component's bytes, if that form gives the same bytes back.
fn persistent(ctx: &Ctx, name: &str, data: &[u8]) -> (Option<Tag>, bool) {
    let Some(kind) = schema::component(name) else { return (None, false) };
    let mut r = Reader::new(data);
    let tag = match kind.decode(ctx, &mut r) {
        Ok(tag) if r.is_empty() => tag,
        Ok(_) => return (None, false),
        Err(e) => {
            log::warn!("Could not convert the item component {name} to NBT: {e:#}");
            return (None, false);
        }
    };
    let mut again = Vec::new();
    let exact = kind.encode(ctx, &tag, &mut again).is_ok() && again == data;
    (Some(tag), exact)
}

/// The NBT of a stack whose component values are network bytes.
pub fn to_nbt(ctx: &Ctx, stack: &ItemStack, always_count: bool) -> Result<Compound> {
    let item = paper_data::items::get(stack.item as u32).ok_or_else(|| anyhow!("unknown item {}", stack.item))?;
    let mut out = Compound::new().with("id", Tag::String(item.name.to_owned()));
    if always_count || stack.count != 1 {
        out.insert("count", Tag::Int(stack.count));
    }
    let mut components = Compound::new();
    let mut raw = Compound::new();
    for (ty, data) in &stack.added {
        let name = registry_name(COMPONENT_TYPE, *ty)?;
        let (tag, exact) = persistent(ctx, name, data);
        if let Some(tag) = tag {
            components.insert(name, tag);
        }
        if !exact {
            raw.insert(name, Tag::ByteArray(data.clone()));
        }
    }
    for ty in &stack.removed {
        components.insert(format!("!{}", registry_name(COMPONENT_TYPE, *ty)?), Tag::Compound(Compound::new()));
    }
    if !components.is_empty() {
        out.insert("components", Tag::Compound(components));
    }
    if !raw.is_empty() {
        out.insert(RAW, Tag::Compound(raw));
    }
    Ok(out)
}

/// The inverse of [`to_nbt`].
pub fn from_nbt(ctx: &Ctx, tag: &Compound) -> Result<ItemStack> {
    let name = tag.string("id").ok_or_else(|| anyhow!("an item without an id"))?;
    let item = paper_data::items::id(&super::codec::qualified(name)).ok_or_else(|| anyhow!("unknown item {name}"))?;
    let count = tag.get("count").map(int).transpose()?.unwrap_or(1);
    if !(1..=99).contains(&count) {
        bail!("an item count of {count}");
    }
    if ctx.strict {
        if let Some((key, _)) = tag.iter().find(|(k, _)| !matches!(k.as_str(), "id" | "count" | "components" | "DataVersion" | RAW)) {
            bail!("unknown field {key}");
        }
    }
    let mut added = std::collections::BTreeMap::new();
    let mut removed = std::collections::BTreeSet::new();
    let raw = tag.compound(RAW);
    if let Some(components) = tag.get("components") {
        for (key, value) in compound(components)?.iter() {
            if let Some(removal) = key.strip_prefix('!') {
                removed.insert(registry_id(COMPONENT_TYPE, removal)?);
                continue;
            }
            let name = super::codec::qualified(key);
            let id = registry_id(COMPONENT_TYPE, &name)?;
            if raw.is_some_and(|r| r.contains_key(&name)) {
                continue;
            }
            let kind = schema::component(&name).ok_or_else(|| anyhow!("component {name} has no persistent form"))?;
            let mut data = Vec::new();
            kind.encode(ctx, value, &mut data).with_context(|| format!("reading the component {name}"))?;
            added.insert(id, data);
        }
    }
    for (name, data) in raw.into_iter().flat_map(Compound::iter) {
        let data = data.as_byte_array().ok_or_else(|| anyhow!("{RAW} holds bytes"))?;
        added.insert(registry_id(COMPONENT_TYPE, string(&Tag::String(name.clone()))?)?, data.to_vec());
    }
    let mut stack = ItemStack::new(item as i32, count);
    stack.added = added.into_iter().collect();
    stack.removed = removed.into_iter().collect();
    Ok(stack)
}

/// An item template in another item's component, from its network form.
pub fn read_template(ctx: &Ctx, r: &mut Reader<'_>) -> Result<Tag> {
    Ok(Tag::Compound(to_nbt(ctx, &paper_compat::components::read_template(r)?, false)?))
}

pub fn write_template(ctx: &Ctx, tag: &Tag, w: &mut Vec<u8>) -> Result<()> {
    // The short form is the item's name.
    let stack = match tag {
        Tag::String(name) => from_nbt(ctx, &Compound::new().with("id", Tag::String(name.clone())))?,
        other => from_nbt(ctx, compound(other)?)?,
    };
    w.put_varint(stack.item);
    w.put_varint(stack.count);
    w.put_varint(stack.added.len() as i32);
    w.put_varint(stack.removed.len() as i32);
    for (ty, data) in &stack.added {
        w.put_varint(*ty);
        w.put_slice(data);
    }
    for ty in &stack.removed {
        w.put_varint(*ty);
    }
    Ok(())
}
