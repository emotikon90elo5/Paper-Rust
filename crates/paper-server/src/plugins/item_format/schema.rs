//! The data components of 26.3, each as vanilla's stream codec and persistent codec write it.
//! Checked against vanilla's own codecs: see the test data next to this module.

use super::codec::{compound, elements, int, list_tag, qualified, registry_id, registry_name, string, Ctx, Field, Kind, Rule};
use super::{snbt, stack};
use anyhow::{anyhow, bail, Result};
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::{Reader, WriteExt};

use Kind::{Bool, Double, Float, Ident, Int, Nbt, Str, Unit, VarInt};
use Rule::{Def, Opt, Req};

/// The names of an enum whose network ids count from 0.
macro_rules! names {
    ($($name:literal),*) => {{
        const NAMES: &[&str] = &[$($name),*];
        const IDS: [(i32, &str); NAMES.len()] = {
            let mut out = [(0, ""); NAMES.len()];
            let mut i = 0;
            while i < NAMES.len() {
                out[i] = (i as i32, NAMES[i]);
                i += 1;
            }
            out
        };
        &Kind::Enum(&IDS)
    }};
}

const DYE: &Kind = names!("white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black");
const RARITY: &Kind = names!("common", "uncommon", "rare", "epic");
const USE_ANIMATION: &Kind = names!("none", "eat", "drink", "block", "bow", "trident", "crossbow", "spyglass", "toot_horn", "brush", "bundle", "spear");
const SWING_TYPE: &Kind = names!("none", "whack", "stab");
const SHAPE: &Kind = names!("small_ball", "large_ball", "star", "creeper", "burst");
const FOX: &Kind = names!("red", "snow");
const SALMON: &Kind = names!("small", "medium", "large");
const PARROT: &Kind = names!("red_blue", "blue", "green", "yellow_blue", "gray");
const MOOSHROOM: &Kind = names!("red", "brown");
const RABBIT: &Kind = &Kind::Enum(&[(0, "brown"), (1, "white"), (2, "black"), (3, "white_splotched"), (4, "gold"), (5, "salt"), (99, "evil")]);
const HORSE: &Kind = names!("white", "creamy", "chestnut", "brown", "black", "gray", "dark_brown");
const LLAMA: &Kind = names!("creamy", "white", "brown", "gray");
const AXOLOTL: &Kind = names!("lucy", "wild", "gold", "cyan", "blue");
/// The network id is the fish's size plus the pattern's index shifted by eight.
const TROPICAL_PATTERN: &Kind = &Kind::Enum(&[
    (0, "kob"),
    (0x100, "sunstreak"),
    (0x200, "snooper"),
    (0x300, "dasher"),
    (0x400, "brinely"),
    (0x500, "spotty"),
    (1, "flopper"),
    (0x101, "stripey"),
    (0x201, "glitter"),
    (0x301, "blockfish"),
    (0x401, "betty"),
    (0x501, "clayfish"),
]);
const SLOT_GROUP: &Kind = names!("any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor", "body", "saddle");
const EQUIPMENT_SLOT: &Kind = &Kind::Enum(&[(0, "mainhand"), (5, "offhand"), (1, "feet"), (2, "legs"), (3, "chest"), (4, "head"), (6, "body"), (7, "saddle")]);
const OPERATION: &Kind = names!("add_value", "add_multiplied_base", "add_multiplied_total");

const SOUND: &Kind = &Kind::Holder("minecraft:sound_event", Some(&Kind::Struct(&[Field("sound_id", &Ident, Req), Field("range", &Float, Opt)])));
const BLOCKS: &Kind = &Kind::HolderSet("minecraft:block");
const DAMAGE_TYPES: &Kind = &Kind::HolderSet("minecraft:damage_type");
const ENTITY_TYPES: &Kind = &Kind::HolderSet("minecraft:entity_type");
const ITEMS: &Kind = &Kind::HolderSet("minecraft:item");
const EMPTY_LIST: Rule = Def("[]");

/// An unsigned byte that the network form has as a varint.
const BYTE: &Kind = &Kind::Custom(
    |_, r| Ok(Tag::Byte(r.varint()? as u8 as i8)),
    |_, tag, w| {
        w.put_varint(i32::from(int(tag)? as u8));
        Ok(())
    },
);

static EFFECT_DETAILS: Kind = Kind::Struct(&[
    Field("amplifier", BYTE, Def("0b")),
    Field("duration", &VarInt, Def("0")),
    Field("ambient", &Bool, Def("0b")),
    Field("show_particles", &Bool, Def("1b")),
    Field("show_icon", &Bool, Req),
    Field("hidden_effect", &EFFECT_DETAILS, Opt),
]);
const EFFECT: &Kind = &Kind::Struct(&[
    Field("id", &Kind::Reg("minecraft:mob_effect"), Req),
    Field("amplifier", BYTE, Def("0b")),
    Field("duration", &VarInt, Def("0")),
    Field("ambient", &Bool, Def("0b")),
    Field("show_particles", &Bool, Def("1b")),
    Field("show_icon", &Bool, Def("1b")),
    Field("hidden_effect", &EFFECT_DETAILS, Opt),
]);
/// [`EFFECT`], whose codec writes `show_icon` even when true.
const EFFECT_ENTRY: &Kind = &Kind::Custom(
    |ctx, r| {
        let mut tag = EFFECT.decode(ctx, r)?;
        if let Some(c) = tag.as_compound_mut() {
            if !c.contains_key("show_icon") {
                c.insert("show_icon", Tag::Byte(1));
            }
        }
        Ok(tag)
    },
    |ctx, tag, w| EFFECT.encode(ctx, tag, w),
);

/// A consume effect: its type, then the type's own fields.
const CONSUME_EFFECT: &Kind = &Kind::Custom(
    |ctx, r| {
        let name = registry_name("minecraft:consume_effect_type", r.varint()?)?;
        let mut out = Compound::new().with("type", Tag::String(name.to_owned()));
        if let Tag::Compound(fields) = consume_effect(name)?.decode(ctx, r)? {
            out.0.extend(fields.0);
        }
        Ok(Tag::Compound(out))
    },
    |ctx, tag, w| {
        let mut fields = compound(tag)?.clone();
        let name = qualified(string(&fields.remove("type").ok_or_else(|| anyhow!("consume effect without a type"))?)?);
        w.put_varint(registry_id("minecraft:consume_effect_type", &name)?);
        consume_effect(&name)?.encode(ctx, &Tag::Compound(fields), w)
    },
);

fn consume_effect(name: &str) -> Result<&'static Kind> {
    Ok(match name {
        "minecraft:apply_effects" => &Kind::Struct(&[Field("effects", &Kind::List(EFFECT_ENTRY), Req), Field("probability", &Float, Def("1.0f"))]),
        "minecraft:remove_effects" => &Kind::Struct(&[Field("effects", &Kind::HolderSet("minecraft:mob_effect"), Req)]),
        "minecraft:clear_all_effects" => &Kind::Struct(&[]),
        "minecraft:teleport_randomly" => &Kind::Struct(&[Field("diameter", &Float, Def("16.0f")), Field("directional_particles", &Bool, Def("1b"))]),
        "minecraft:play_sound" => &Kind::Struct(&[Field("sound", SOUND, Req)]),
        other => bail!("unknown consume effect {other}"),
    })
}

/// `ResolvableInt` and `ResolvableFloat`: a number, or the name of a provider.
macro_rules! resolvable {
    ($kind:ident) => {
        &Kind::Custom(
            |ctx, r| if r.bool()? { $kind.decode(ctx, r) } else { Ident.decode(ctx, r) },
            |ctx, tag, w| {
                let constant = !matches!(tag, Tag::String(_));
                w.put_bool(constant);
                if constant {
                    $kind.encode(ctx, tag, w)
                } else {
                    Ident.encode(ctx, tag, w)
                }
            },
        )
    };
}
const RESOLVABLE_INT: &Kind = resolvable!(Int);
const RESOLVABLE_FLOAT: &Kind = resolvable!(Float);

/// `Filterable`: the raw value and, maybe, a filtered one.
const FILTERABLE_STR: &Kind = &Kind::Custom(
    |ctx, r| filterable_read(ctx, r, &Str),
    |ctx, tag, w| filterable_write(ctx, tag, w, &Str),
);
const FILTERABLE_TEXT: &Kind = &Kind::Custom(
    |ctx, r| filterable_read(ctx, r, &Nbt),
    |ctx, tag, w| filterable_write(ctx, tag, w, &Nbt),
);

fn filterable_read(ctx: &Ctx, r: &mut Reader<'_>, of: &Kind) -> Result<Tag> {
    let mut out = Compound::new().with("raw", of.decode(ctx, r)?);
    if r.bool()? {
        out.insert("filtered", of.decode(ctx, r)?);
    }
    Ok(Tag::Compound(out))
}

fn filterable_write(ctx: &Ctx, tag: &Tag, w: &mut Vec<u8>, of: &Kind) -> Result<()> {
    let (raw, filtered) = match tag.as_compound().and_then(|c| Some((c.get("raw")?, c.get("filtered")))) {
        Some(full) => full,
        None => (tag, None),
    };
    of.encode(ctx, raw, w)?;
    w.put_bool(filtered.is_some());
    filtered.map_or(Ok(()), |f| of.encode(ctx, f, w))
}

/// How an attribute modifier is shown: left out of NBT when the default.
const DISPLAY: &Kind = &Kind::Custom(
    |ctx, r| {
        let id = r.varint()?;
        let mut out = Compound::new();
        match id {
            0 => out.insert("type", Tag::String("default".into())),
            1 => out.insert("type", Tag::String("hidden".into())),
            2 => {
                out.insert("type", Tag::String("override".into()));
                out.insert("value", Nbt.decode(ctx, r)?)
            }
            _ => bail!("unknown attribute display {id}"),
        };
        Ok(Tag::Compound(out))
    },
    |ctx, tag, w| {
        let c = compound(tag)?;
        match c.string("type") {
            Some("default") => w.put_varint(0),
            Some("hidden") => w.put_varint(1),
            Some("override") => {
                w.put_varint(2);
                Nbt.encode(ctx, c.get("value").ok_or_else(|| anyhow!("display without a value"))?, w)?;
            }
            _ => bail!("unknown attribute display {}", snbt::print(tag)),
        }
        Ok(())
    },
);

/// A list whose single element stands for itself in NBT (vanilla's compact list codec).
const BLOCK_PREDICATES: &Kind = &Kind::Custom(
    |ctx, r| {
        let mut items = elements(&Kind::List(BLOCK_PREDICATE).decode(ctx, r)?)?;
        Ok(if items.len() == 1 { items.remove(0) } else { list_tag(items) })
    },
    |ctx, tag, w| match tag {
        Tag::Compound(_) => Kind::List(BLOCK_PREDICATE).encode(ctx, &Tag::List(vec![tag.clone()]), w),
        _ => Kind::List(BLOCK_PREDICATE).encode(ctx, tag, w),
    },
);
const BLOCK_PREDICATE: &Kind = &Kind::Struct(&[
    Field("blocks", BLOCKS, Opt),
    Field("state", STATE_MATCHERS, Opt),
    Field("nbt", SNBT_STRING, Opt),
    Field("components", EXACT_COMPONENTS, Def("{}")),
    Field("predicates", PARTIAL_PREDICATES, Def("{}")),
]);

/// Block state properties: each an exact value or a range.
const STATE_MATCHERS: &Kind = &Kind::Custom(
    |_, r| {
        let mut out = Compound::new();
        for _ in 0..r.len(256)? {
            let name = r.string(32767)?;
            let value = if r.bool()? {
                Tag::String(r.string(32767)?)
            } else {
                let mut range = Compound::new();
                for key in ["min", "max"] {
                    if r.bool()? {
                        range.insert(key, Tag::String(r.string(32767)?));
                    }
                }
                Tag::Compound(range)
            };
            out.insert(name, value);
        }
        Ok(Tag::Compound(out))
    },
    |_, tag, w| {
        let map = compound(tag)?;
        w.put_varint(map.len() as i32);
        for (name, value) in map.iter() {
            w.put_string(name);
            w.put_bool(matches!(value, Tag::String(_)));
            match value {
                Tag::String(exact) => w.put_string(exact),
                range => {
                    let range = compound(range)?;
                    for key in ["min", "max"] {
                        w.put_bool(range.get(key).is_some());
                        if let Some(v) = range.get(key) {
                            w.put_string(string(v)?);
                        }
                    }
                }
            }
        }
        Ok(())
    },
);

/// An NBT predicate: a compound in the network form, SNBT text in NBT.
const SNBT_STRING: &Kind = &Kind::Custom(
    |ctx, r| Ok(Tag::String(snbt::print(&Nbt.decode(ctx, r)?))),
    |ctx, tag, w| match tag {
        Tag::String(text) => Nbt.encode(ctx, &snbt::parse(text)?, w),
        other => Nbt.encode(ctx, other, w),
    },
);

/// Components a predicate matches exactly: types and values.
const EXACT_COMPONENTS: &Kind = &Kind::Custom(
    |ctx, r| {
        let mut out = Compound::new();
        for _ in 0..r.len(256)? {
            let name = registry_name("minecraft:data_component_type", r.varint()?)?;
            let kind = component(name).ok_or_else(|| anyhow!("{name} has no persistent form"))?;
            out.insert(name, kind.decode(ctx, r)?);
        }
        Ok(Tag::Compound(out))
    },
    |ctx, tag, w| {
        let map = compound(tag)?;
        w.put_varint(map.len() as i32);
        for (name, value) in map.iter() {
            let name = qualified(name);
            w.put_varint(registry_id("minecraft:data_component_type", &name)?);
            component(&name).ok_or_else(|| anyhow!("{name} has no persistent form"))?.encode(ctx, value, w)?;
        }
        Ok(())
    },
);

/// Component predicates, by predicate type, or by component type for "has any value".
const PARTIAL_PREDICATES: &Kind = &Kind::Custom(
    |ctx, r| {
        let mut out = Compound::new();
        for _ in 0..r.len(64)? {
            let registry = if r.bool()? { "minecraft:data_component_predicate_type" } else { "minecraft:data_component_type" };
            let name = registry_name(registry, r.varint()?)?;
            out.insert(name, Nbt.decode(ctx, r)?);
        }
        Ok(Tag::Compound(out))
    },
    |ctx, tag, w| {
        let map = compound(tag)?;
        w.put_varint(map.len() as i32);
        for (name, value) in map.iter() {
            let predicate = registry_id("minecraft:data_component_predicate_type", name);
            w.put_bool(predicate.is_ok());
            w.put_varint(match predicate {
                Ok(id) => id,
                Err(_) => registry_id("minecraft:data_component_type", name)?,
            });
            Nbt.encode(ctx, value, w)?;
        }
        Ok(())
    },
);

/// An entity's or block entity's data: the type ahead of the NBT, or in it as `id`.
macro_rules! typed_data {
    ($registry:literal) => {
        &Kind::Custom(
            |ctx, r| {
                let name = registry_name($registry, r.varint()?)?;
                let Tag::Compound(mut data) = Nbt.decode(ctx, r)? else { bail!("entity data is not a compound") };
                data.insert("id", Tag::String(name.to_owned()));
                Ok(Tag::Compound(data))
            },
            |ctx, tag, w| {
                let mut data = compound(tag)?.clone();
                let id = data.remove("id").ok_or_else(|| anyhow!("entity data without an id"))?;
                w.put_varint(registry_id($registry, string(&id)?)?);
                Nbt.encode(ctx, &Tag::Compound(data), w)
            },
        )
    };
}
const ENTITY_DATA: &Kind = typed_data!("minecraft:entity_type");
const BLOCK_ENTITY_DATA: &Kind = typed_data!("minecraft:block_entity_type");

const BLOCK_POS: &Kind = &Kind::Custom(
    |_, r| {
        let pos = r.position()?;
        Ok(Tag::IntArray(vec![pos.x, pos.y, pos.z]))
    },
    |_, tag, w| {
        let v = elements(tag)?;
        if v.len() != 3 {
            bail!("a block position has three numbers");
        }
        w.put_i64(paper_protocol::codec::BlockPos { x: int(&v[0])?, y: int(&v[1])?, z: int(&v[2])? }.pack());
        Ok(())
    },
);

/// An item of another item's component: a template.
const TEMPLATE: &Kind = &Kind::Custom(stack::read_template, stack::write_template);

/// Container contents: in the network form every slot up to the last one used.
const CONTAINER: &Kind = &Kind::Custom(
    |ctx, r| {
        let mut out = Vec::new();
        for slot in 0..r.len(256)? {
            if r.bool()? {
                out.push(Tag::Compound(Compound::new().with("slot", Tag::Int(slot as i32)).with("item", stack::read_template(ctx, r)?)));
            }
        }
        Ok(Tag::List(out))
    },
    |ctx, tag, w| {
        let mut slots: Vec<Option<Tag>> = Vec::new();
        for entry in elements(tag)? {
            let c = compound(&entry)?;
            let slot = c.get("slot").map(int).transpose()?.and_then(|s| u8::try_from(s).ok()).ok_or_else(|| anyhow!("bad slot"))? as usize;
            if slots.len() <= slot {
                slots.resize(slot + 1, None);
            }
            slots[slot] = Some(c.get("item").ok_or_else(|| anyhow!("slot without an item"))?.clone());
        }
        w.put_varint(slots.len() as i32);
        for item in slots {
            w.put_bool(item.is_some());
            if let Some(item) = item {
                stack::write_template(ctx, &item, w)?;
            }
        }
        Ok(())
    },
);

/// A player profile with an optional skin patch.
const PROFILE: &Kind = &Kind::Custom(
    |ctx, r| {
        let mut out = Compound::new();
        let complete = r.bool()?;
        if complete {
            out.insert("id", uuid_tag(r.uuid()?));
            out.insert("name", Tag::String(r.string(16)?));
        } else {
            if r.bool()? {
                out.insert("name", Tag::String(r.string(16)?));
            }
            if r.bool()? {
                out.insert("id", uuid_tag(r.uuid()?));
            }
        }
        let mut properties = Vec::new();
        for _ in 0..r.len(16)? {
            let mut p = Compound::new().with("name", Tag::String(r.string(64)?)).with("value", Tag::String(r.string(32767)?));
            if r.bool()? {
                p.insert("signature", Tag::String(r.string(1024)?));
            }
            properties.push(Tag::Compound(p));
        }
        if !properties.is_empty() {
            out.insert("properties", Tag::List(properties));
        }
        for key in ["texture", "cape", "elytra"] {
            if r.bool()? {
                out.insert(key, Ident.decode(ctx, r)?);
            }
        }
        if r.bool()? {
            out.insert("model", Tag::String(if r.bool()? { "slim" } else { "wide" }.into()));
        }
        Ok(Tag::Compound(out))
    },
    |ctx, tag, w| {
        // The short form is a player's name.
        let short;
        let c = match tag {
            Tag::String(name) => {
                short = Compound::new().with("name", Tag::String(name.clone()));
                &short
            }
            other => compound(other)?,
        };
        let name = c.get("name").map(string).transpose()?;
        let id = c.get("id").map(uuid_of).transpose()?;
        w.put_bool(name.is_some() && id.is_some());
        match (id, name) {
            (Some(id), Some(name)) => {
                w.put_uuid(id);
                w.put_string(name);
            }
            _ => {
                w.put_bool(name.is_some());
                if let Some(name) = name {
                    w.put_string(name);
                }
                w.put_bool(id.is_some());
                if let Some(id) = id {
                    w.put_uuid(id);
                }
            }
        }
        write_properties(c.get("properties"), w)?;
        for key in ["texture", "cape", "elytra"] {
            w.put_bool(c.get(key).is_some());
            if let Some(v) = c.get(key) {
                Ident.encode(ctx, v, w)?;
            }
        }
        let model = c.get("model").map(string).transpose()?;
        w.put_bool(model.is_some());
        if let Some(model) = model {
            w.put_bool(model == "slim");
        }
        Ok(())
    },
);

/// Profile properties, given as a list or as a map of names to values.
fn write_properties(tag: Option<&Tag>, w: &mut Vec<u8>) -> Result<()> {
    let mut all: Vec<(String, String, Option<String>)> = Vec::new();
    match tag {
        None => {}
        Some(Tag::Compound(map)) => {
            for (name, values) in map.iter() {
                for value in elements(values)? {
                    all.push((name.clone(), string(&value)?.to_owned(), None));
                }
            }
        }
        Some(other) => {
            for p in elements(other)? {
                let p = compound(&p)?;
                let text = |k: &str| p.string(k).map(str::to_owned);
                let (Some(name), Some(value)) = (text("name"), text("value")) else { bail!("a profile property needs a name and a value") };
                all.push((name, value, text("signature")));
            }
        }
    }
    w.put_varint(all.len() as i32);
    for (name, value, signature) in all {
        w.put_string(&name);
        w.put_string(&value);
        w.put_bool(signature.is_some());
        if let Some(s) = signature {
            w.put_string(&s);
        }
    }
    Ok(())
}

fn uuid_tag(id: uuid::Uuid) -> Tag {
    let v = id.as_u128();
    Tag::IntArray((0..4).map(|i| (v >> (96 - 32 * i)) as u32 as i32).collect())
}

fn uuid_of(tag: &Tag) -> Result<uuid::Uuid> {
    let v = elements(tag)?;
    if v.len() != 4 {
        bail!("a UUID has four numbers");
    }
    let mut out = 0u128;
    for part in &v {
        out = out << 32 | u128::from(int(part)? as u32);
    }
    Ok(uuid::Uuid::from_u128(out))
}

const PROBABILITY_LIST: &Kind = &Kind::List(CONSUME_EFFECT);
const COLORS: &Kind = &Kind::List(&Int);
const EXPLOSION: &Kind = &Kind::Struct(&[
    Field("shape", SHAPE, Req),
    Field("colors", COLORS, EMPTY_LIST),
    Field("fade_colors", COLORS, EMPTY_LIST),
    Field("has_trail", &Bool, Def("0b")),
    Field("has_twinkle", &Bool, Def("0b")),
]);
const CONDITION: &Kind = &Kind::Struct(&[Field("max_duration_ticks", &VarInt, Req), Field("min_speed", &Float, Def("0.0f")), Field("min_relative_speed", &Float, Def("0.0f"))]);
const TEMPLATES: &Kind = &Kind::List(TEMPLATE);
const SIGN_LINES: &Kind = &Kind::Fixed(4, &Nbt);
const SIGN_TEXT: &Kind = &Kind::Struct(&[Field("messages", SIGN_LINES, Req), Field("filtered_messages", SIGN_LINES, Opt), Field("color", DYE, Req), Field("has_glowing_text", &Bool, Req)]);
const ENCHANTMENTS: &Kind = &Kind::Map(&Kind::Reg("minecraft:enchantment"), &VarInt);
const SWING: &Kind = &Kind::Struct(&[Field("type", SWING_TYPE, Def("\"whack\"")), Field("duration", &VarInt, Def("6"))]);
const TRIM_MATERIAL: &Kind = &Kind::Holder("minecraft:trim_material", Some(&Kind::Struct(&[Field("palette_id", &Ident, Req), Field("description", &Nbt, Req)])));
const TRIM_PATTERN: &Kind =
    &Kind::Holder("minecraft:trim_pattern", Some(&Kind::Struct(&[Field("asset_id", &Ident, Req), Field("description", &Nbt, Req), Field("decal", &Bool, Req)])));
const BANNER_PATTERN: &Kind = &Kind::Holder("minecraft:banner_pattern", Some(&Kind::Struct(&[Field("asset_id", &Ident, Req), Field("translation_key", &Str, Req)])));
const INSTRUMENT: &Kind = &Kind::Holder(
    "minecraft:instrument",
    Some(&Kind::Struct(&[
        Field("sound_event", SOUND, Req),
        Field("use_duration", &Float, Req),
        Field("range", &Float, Req),
        Field("durability_damage", &VarInt, Def("0")),
        Field("description", &Nbt, Req),
    ])),
);

macro_rules! variant {
    ($registry:literal) => {
        &Kind::Reg(concat!("minecraft:", $registry))
    };
}

/// The form of a component's value, or `None` if vanilla does not persist the component (or it
/// is not one of 26.3's).
pub fn component(name: &str) -> Option<&'static Kind> {
    Some(match name.strip_prefix("minecraft:")? {
        "custom_data" | "bucket_entity_data" | "map_decorations" | "debug_stick_state" | "lock" | "container_loot" | "recipes" | "intangible_projectile" | "custom_name" | "item_name" => &Nbt,
        "max_stack_size" | "max_damage" | "damage" | "repair_cost" | "map_id" | "ominous_bottle_amplifier" => &VarInt,
        "unbreakable" | "glider" | "waxed" => &Unit,
        "use_effects" => &Kind::Struct(&[Field("can_sprint", &Bool, Def("0b")), Field("interact_vibrations", &Bool, Def("1b")), Field("speed_multiplier", &Float, Def("0.2f"))]),
        "minimum_attack_charge" | "potion_duration_scale" => &Float,
        "damage_type" => &Kind::Reg("minecraft:damage_type"),
        "item_model" | "tooltip_style" | "note_block_sound" => &Ident,
        "lore" => &Kind::List(&Nbt),
        "rarity" => RARITY,
        "enchantments" | "stored_enchantments" => ENCHANTMENTS,
        "can_place_on" | "can_break" => BLOCK_PREDICATES,
        "attribute_modifiers" => &Kind::List(&Kind::Struct(&[
            Field("type", &Kind::Reg("minecraft:attribute"), Req),
            Field("id", &Ident, Req),
            Field("amount", &Double, Req),
            Field("operation", OPERATION, Req),
            Field("slot", SLOT_GROUP, Def("\"any\"")),
            Field("display", DISPLAY, Def("{type:\"default\"}")),
        ])),
        "custom_model_data" => &Kind::Struct(&[
            Field("floats", &Kind::List(&Float), EMPTY_LIST),
            Field("flags", &Kind::List(&Bool), EMPTY_LIST),
            Field("strings", &Kind::List(&Str), EMPTY_LIST),
            Field("colors", COLORS, EMPTY_LIST),
        ]),
        "tooltip_display" => &Kind::Struct(&[Field("hide_tooltip", &Bool, Def("0b")), Field("hidden_components", &Kind::List(&Kind::Reg("minecraft:data_component_type")), EMPTY_LIST)]),
        "enchantment_glint_override" => &Bool,
        "food" => &Kind::Struct(&[Field("nutrition", &VarInt, Req), Field("saturation", &Float, Req), Field("can_always_eat", &Bool, Def("0b"))]),
        "consumable" => &Kind::Struct(&[
            Field("consume_seconds", &Float, Def("1.6f")),
            Field("animation", USE_ANIMATION, Def("\"eat\"")),
            Field("sound", SOUND, Def("\"minecraft:entity.generic.eat\"")),
            Field("has_consume_particles", &Bool, Def("1b")),
            Field("on_consume_effects", PROBABILITY_LIST, EMPTY_LIST),
        ]),
        "use_remainder" | "sulfur_cube_content" => TEMPLATE,
        "use_cooldown" => &Kind::Struct(&[Field("seconds", &Float, Req), Field("cooldown_group", &Ident, Opt)]),
        "damage_resistant" => &Kind::Struct(&[Field("types", DAMAGE_TYPES, Req)]),
        "tool" => &Kind::Struct(&[
            Field("rules", &Kind::List(&Kind::Struct(&[Field("blocks", BLOCKS, Req), Field("speed", &Float, Opt), Field("correct_for_drops", &Bool, Opt)])), Req),
            Field("default_mining_speed", &Float, Def("1.0f")),
            Field("damage_per_block", &VarInt, Def("1")),
            Field("can_destroy_blocks_in_creative", &Bool, Def("1b")),
        ]),
        "weapon" => &Kind::Struct(&[Field("item_damage_per_attack", &VarInt, Def("1")), Field("disable_blocking_for_seconds", &Float, Def("0.0f"))]),
        "attack_range" => &Kind::Struct(&[
            Field("min_reach", &Float, Def("0.0f")),
            Field("max_reach", &Float, Def("3.0f")),
            Field("min_creative_reach", &Float, Def("0.0f")),
            Field("max_creative_reach", &Float, Def("5.0f")),
            Field("hitbox_margin", &Float, Def("0.3f")),
            Field("mob_factor", &Float, Def("1.0f")),
        ]),
        "enchantable" => &Kind::Struct(&[Field("value", &VarInt, Req)]),
        "equippable" => &Kind::Struct(&[
            Field("slot", EQUIPMENT_SLOT, Req),
            Field("equip_sound", SOUND, Def("\"minecraft:item.armor.equip_generic\"")),
            Field("asset_id", &Ident, Opt),
            Field("camera_overlay", &Ident, Opt),
            Field("allowed_entities", ENTITY_TYPES, Opt),
            Field("dispensable", &Bool, Def("1b")),
            Field("swappable", &Bool, Def("1b")),
            Field("damage_on_hurt", &Bool, Def("1b")),
            Field("equip_on_interact", &Bool, Def("0b")),
            Field("can_be_sheared", &Bool, Def("0b")),
            Field("shearing_sound", SOUND, Def("\"minecraft:item.shears.snip\"")),
        ]),
        "repairable" => &Kind::Struct(&[Field("items", ITEMS, Req)]),
        "death_protection" => &Kind::Struct(&[Field("death_effects", PROBABILITY_LIST, EMPTY_LIST)]),
        "blocks_attacks" => &Kind::Struct(&[
            Field("block_delay_seconds", &Float, Def("0.0f")),
            Field("disable_cooldown_scale", &Float, Def("1.0f")),
            Field(
                "damage_reductions",
                &Kind::List(&Kind::Struct(&[
                    Field("horizontal_blocking_angle", &Float, Def("90.0f")),
                    Field("type", DAMAGE_TYPES, Opt),
                    Field("base", &Float, Req),
                    Field("factor", &Float, Req),
                ])),
                Def("[{base:0.0f,factor:1.0f}]"),
            ),
            Field(
                "item_damage",
                &Kind::Struct(&[Field("threshold", &Float, Req), Field("base", &Float, Req), Field("factor", &Float, Req)]),
                Def("{threshold:1.0f,base:0.0f,factor:1.0f}"),
            ),
            Field("bypassed_by", DAMAGE_TYPES, Opt),
            Field("block_sound", SOUND, Opt),
            Field("disabled_sound", SOUND, Opt),
        ]),
        "piercing_weapon" => &Kind::Struct(&[Field("deals_knockback", &Bool, Def("1b")), Field("dismounts", &Bool, Def("0b")), Field("sound", SOUND, Opt), Field("hit_sound", SOUND, Opt)]),
        "kinetic_weapon" => &Kind::Struct(&[
            Field("contact_cooldown_ticks", &VarInt, Def("10")),
            Field("delay_ticks", &VarInt, Def("0")),
            Field("dismount_conditions", CONDITION, Opt),
            Field("knockback_conditions", CONDITION, Opt),
            Field("damage_conditions", CONDITION, Opt),
            Field("forward_movement", &Float, Def("0.0f")),
            Field("damage_multiplier", &Float, Def("1.0f")),
            Field("sound", SOUND, Opt),
            Field("hit_sound", SOUND, Opt),
        ]),
        "attack_animation" | "interact_animation" => SWING,
        "block_transformer" => &Kind::Reg("minecraft:block_transformer"),
        "villager_food" => &Kind::Struct(&[Field("nutrition", &VarInt, Req)]),
        "dye" | "base_color" | "wolf/collar" | "tropical_fish/base_color" | "tropical_fish/pattern_color" | "cat/collar" | "sheep/color" | "shulker/color" | "cushion/color" => DYE,
        "dyed_color" => &Int,
        "charged_projectiles" | "bundle_contents" => TEMPLATES,
        "potion_contents" => &Kind::Custom(
            |ctx, r| POTION.decode(ctx, r),
            |ctx, tag, w| match tag {
                Tag::String(potion) => POTION.encode(ctx, &Tag::Compound(Compound::new().with("potion", Tag::String(potion.clone()))), w),
                other => POTION.encode(ctx, other, w),
            },
        ),
        "suspicious_stew_effects" => &Kind::List(&Kind::Struct(&[Field("id", &Kind::Reg("minecraft:mob_effect"), Req), Field("duration", &VarInt, Def("160"))])),
        "writable_book_content" => &Kind::Struct(&[Field("pages", &Kind::List(FILTERABLE_STR), EMPTY_LIST)]),
        "written_book_content" => &Kind::Struct(&[
            Field("title", FILTERABLE_STR, Req),
            Field("author", &Str, Req),
            Field("generation", &VarInt, Def("0")),
            Field("pages", &Kind::List(FILTERABLE_TEXT), EMPTY_LIST),
            Field("resolved", &Bool, Def("0b")),
        ]),
        "trim" => &Kind::Struct(&[Field("material", TRIM_MATERIAL, Req), Field("pattern", TRIM_PATTERN, Req)]),
        "provides_trim_material" => TRIM_MATERIAL,
        "entity_data" => ENTITY_DATA,
        "block_entity_data" => BLOCK_ENTITY_DATA,
        "instrument" => INSTRUMENT,
        "jukebox_playable" => &Kind::Holder("minecraft:jukebox_song", None),
        "provides_banner_patterns" => &Kind::HolderSet("minecraft:banner_pattern"),
        "lodestone_tracker" => &Kind::Struct(&[Field("target", &Kind::Struct(&[Field("dimension", &Ident, Req), Field("pos", BLOCK_POS, Req)]), Opt), Field("tracked", &Bool, Def("1b"))]),
        "firework_explosion" => EXPLOSION,
        "fireworks" => &Kind::Struct(&[Field("flight_duration", BYTE, Def("0b")), Field("explosions", &Kind::List(EXPLOSION), EMPTY_LIST)]),
        "profile" => PROFILE,
        "banner_patterns" => &Kind::List(&Kind::Struct(&[Field("pattern", BANNER_PATTERN, Req), Field("color", DYE, Req)])),
        "pot_decorations" => &Kind::Struct(&[Field("back", TEMPLATE, Opt), Field("left", TEMPLATE, Opt), Field("right", TEMPLATE, Opt), Field("front", TEMPLATE, Opt)]),
        "container" => CONTAINER,
        "block_state" => &Kind::Map(&Str, &Str),
        "bees" => &Kind::List(&Kind::Struct(&[Field("entity_data", ENTITY_DATA, Req), Field("ticks_in_hive", &VarInt, Req), Field("min_ticks_in_hive", &VarInt, Req)])),
        "break_sound" => SOUND,
        "compostable" => &Kind::Struct(&[Field("layers", RESOLVABLE_INT, Req)]),
        "cooking_fuel" => &Kind::Struct(&[Field("burn_time", RESOLVABLE_INT, Req), Field("speed_multiplier", RESOLVABLE_FLOAT, Req)]),
        "brewing_fuel" => &Kind::Struct(&[Field("uses", RESOLVABLE_INT, Req), Field("speed_multiplier", RESOLVABLE_FLOAT, Req)]),
        "mob_visibility" => &Kind::Struct(&[Field("targeting_entity_types", ENTITY_TYPES, Req), Field("visibility", &Float, Req)]),
        "villager/variant" => variant!("villager_type"),
        "wolf/variant" => variant!("wolf_variant"),
        "wolf/sound_variant" => variant!("wolf_sound_variant"),
        "pig/variant" => variant!("pig_variant"),
        "pig/sound_variant" => variant!("pig_sound_variant"),
        "cow/variant" => variant!("cow_variant"),
        "cow/sound_variant" => variant!("cow_sound_variant"),
        "chicken/variant" => variant!("chicken_variant"),
        "chicken/sound_variant" => variant!("chicken_sound_variant"),
        "zombie_nautilus/variant" => variant!("zombie_nautilus_variant"),
        "frog/variant" => variant!("frog_variant"),
        "painting/variant" => &Kind::Holder("minecraft:painting_variant", None),
        "cat/variant" => variant!("cat_variant"),
        "cat/sound_variant" => variant!("cat_sound_variant"),
        "provides_pottery_pattern" => variant!("decorated_pot_pattern"),
        "fox/variant" => FOX,
        "salmon/size" => SALMON,
        "parrot/variant" => PARROT,
        "tropical_fish/pattern" => TROPICAL_PATTERN,
        "mooshroom/variant" => MOOSHROOM,
        "rabbit/variant" => RABBIT,
        "horse/variant" => HORSE,
        "llama/variant" => LLAMA,
        "axolotl/variant" => AXOLOTL,
        "sign_text_front" | "sign_text_back" => SIGN_TEXT,
        _ => return None,
    })
}

const POTION: &Kind = &Kind::Struct(&[
    Field("potion", &Kind::Reg("minecraft:potion"), Opt),
    Field("custom_color", &Int, Opt),
    Field("custom_effects", &Kind::List(EFFECT_ENTRY), EMPTY_LIST),
    Field("custom_name", &Str, Opt),
]);
