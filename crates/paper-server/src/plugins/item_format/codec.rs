//! A description of a value that vanilla has in two forms: the network encoding (what this
//! server holds) and the NBT its persistent codec writes. One description converts both ways.

use super::snbt;
use anyhow::{anyhow, bail, Context, Result};
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::{Reader, WriteExt};

/// Deeper values are refused (items in items, hidden effects, ...).
const MAX_DEPTH: u32 = 64;

pub struct Ctx {
    /// Refuse fields the format does not have (data of an older version: they would be lost).
    pub strict: bool,
    depth: std::cell::Cell<u32>,
}

impl Ctx {
    pub fn new(strict: bool) -> Self {
        Self { strict, depth: Default::default() }
    }

    fn enter<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.depth.get() >= MAX_DEPTH {
            bail!("item data nested too deeply");
        }
        self.depth.set(self.depth.get() + 1);
        let out = f();
        self.depth.set(self.depth.get() - 1);
        out
    }
}

type Decode = fn(&Ctx, &mut Reader<'_>) -> Result<Tag>;
type Encode = fn(&Ctx, &Tag, &mut Vec<u8>) -> Result<()>;

pub enum Kind {
    /// No network bytes, `{}` in NBT.
    Unit,
    Bool,
    VarInt,
    /// A four byte int.
    Int,
    Float,
    Double,
    Str,
    /// An identifier: `minecraft:` may be left out.
    Ident,
    /// The same NBT in both forms (text components, custom data, ...).
    Nbt,
    /// A varint in the network form, one of these names in NBT.
    Enum(&'static [(i32, &'static str)]),
    /// A registry entry: its id in the network form, its name in NBT.
    Reg(&'static str),
    /// A registry entry or, if the kind is given, a value of its own.
    Holder(&'static str, Option<&'static Kind>),
    /// A tag (`#name`) or a list of registry entries.
    HolderSet(&'static str),
    List(&'static Kind),
    /// A list of this length, without a count in the network form.
    Fixed(usize, &'static Kind),
    /// A map from names (or what the key kind reads) to values.
    Map(&'static Kind, &'static Kind),
    Struct(&'static [Field]),
    Custom(Decode, Encode),
}

pub enum Rule {
    /// Always there.
    Req,
    /// A flag and the value in the network form; left out of NBT.
    Opt,
    /// Always in the network form; left out of NBT when it is this (SNBT).
    Def(&'static str),
}

pub struct Field(pub &'static str, pub &'static Kind, pub Rule);

pub fn registry_name(registry: &str, id: i32) -> Result<&'static str> {
    let index = usize::try_from(id).map_err(|_| anyhow!("negative id in {registry}"))?;
    paper_data::synced::entries(registry)
        .or_else(|| paper_data::registries::entries(registry))
        .and_then(|e| e.get(index).copied())
        .ok_or_else(|| anyhow!("no entry {id} in {registry}"))
}

pub fn registry_id(registry: &str, name: &str) -> Result<i32> {
    let name = qualified(name);
    paper_data::synced::id(registry, &name)
        .or_else(|| paper_data::registries::id(registry, &name).map(|i| i as i32))
        .ok_or_else(|| anyhow!("no {name} in {registry}"))
}

pub fn qualified(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

pub fn string(tag: &Tag) -> Result<&str> {
    tag.as_str().ok_or_else(|| anyhow!("expected a string, got {}", snbt::print(tag)))
}

pub fn int(tag: &Tag) -> Result<i32> {
    let value = tag.as_i64().or_else(|| tag.as_f64().map(|f| f as i64));
    value.and_then(|v| i32::try_from(v).ok()).ok_or_else(|| anyhow!("expected an int, got {}", snbt::print(tag)))
}

pub fn float(tag: &Tag) -> Result<f64> {
    tag.as_f64().or_else(|| tag.as_i64().map(|v| v as f64)).ok_or_else(|| anyhow!("expected a number, got {}", snbt::print(tag)))
}

pub fn boolean(tag: &Tag) -> Result<bool> {
    int(tag).map(|v| v != 0)
}

pub fn compound(tag: &Tag) -> Result<&Compound> {
    tag.as_compound().ok_or_else(|| anyhow!("expected a compound, got {}", snbt::print(tag)))
}

/// The elements of a list tag (or array), without the wrappers of mixed lists.
pub fn elements(tag: &Tag) -> Result<Vec<Tag>> {
    Ok(match tag {
        Tag::List(l) => l
            .iter()
            .map(|t| match t {
                Tag::Compound(c) if c.len() == 1 && c.get("").is_some() => c.get("").unwrap().clone(),
                other => other.clone(),
            })
            .collect(),
        Tag::IntArray(a) => a.iter().map(|v| Tag::Int(*v)).collect(),
        Tag::ByteArray(a) => a.iter().map(|v| Tag::Byte(*v as i8)).collect(),
        Tag::LongArray(a) => a.iter().map(|v| Tag::Long(*v)).collect(),
        other => bail!("expected a list, got {}", snbt::print(other)),
    })
}

/// A list tag; mixed types are wrapped as NBT stores them.
pub fn list_tag(items: Vec<Tag>) -> Tag {
    if items.windows(2).all(|w| w[0].type_id() == w[1].type_id()) {
        return Tag::List(items);
    }
    Tag::List(
        items
            .into_iter()
            .map(|t| match t {
                Tag::Compound(c) => Tag::Compound(c),
                other => Tag::Compound(Compound::new().with("", other)),
            })
            .collect(),
    )
}

/// One network NBT tag.
fn read_tag(r: &mut Reader<'_>) -> Result<Tag> {
    r.nbt()?.ok_or_else(|| anyhow!("missing NBT"))
}

impl Kind {
    pub fn decode(&self, ctx: &Ctx, r: &mut Reader<'_>) -> Result<Tag> {
        Ok(match self {
            Kind::Unit => Tag::Compound(Compound::new()),
            Kind::Bool => Tag::Byte(r.bool()? as i8),
            Kind::VarInt => Tag::Int(r.varint()?),
            Kind::Int => Tag::Int(r.i32()?),
            Kind::Float => Tag::Float(r.f32()?),
            Kind::Double => Tag::Double(r.f64()?),
            Kind::Str => Tag::String(r.string(32767)?),
            Kind::Ident => Tag::String(qualified(&r.string(32767)?)),
            Kind::Nbt => read_tag(r)?,
            Kind::Enum(names) => {
                let id = r.varint()?;
                Tag::String(names.iter().find(|(i, _)| *i == id).ok_or_else(|| anyhow!("unknown value {id}"))?.1.to_owned())
            }
            Kind::Reg(registry) => Tag::String(registry_name(registry, r.varint()?)?.to_owned()),
            Kind::Holder(registry, direct) => match (r.varint()?, direct) {
                (0, Some(direct)) => ctx.enter(|| direct.decode(ctx, r))?,
                (0, None) => bail!("an inline value of {registry}, which has no persistent form"),
                (id, _) => Tag::String(registry_name(registry, id - 1)?.to_owned()),
            },
            Kind::HolderSet(registry) => match r.varint()? {
                0 => Tag::String(format!("#{}", qualified(&r.string(32767)?))),
                n => {
                    let mut names = Vec::new();
                    for _ in 1..n {
                        names.push(Tag::String(registry_name(registry, r.varint()?)?.to_owned()));
                    }
                    if names.len() == 1 {
                        names.remove(0)
                    } else {
                        Tag::List(names)
                    }
                }
            },
            Kind::List(of) => {
                let n = r.len(65536)?;
                list_tag((0..n).map(|_| ctx.enter(|| of.decode(ctx, r))).collect::<Result<_>>()?)
            }
            Kind::Fixed(n, of) => list_tag((0..*n).map(|_| ctx.enter(|| of.decode(ctx, r))).collect::<Result<_>>()?),
            Kind::Map(key, value) => {
                let mut out = Compound::new();
                for _ in 0..r.len(65536)? {
                    let k = key.decode(ctx, r)?;
                    out.insert(string(&k)?.to_owned(), ctx.enter(|| value.decode(ctx, r))?);
                }
                Tag::Compound(out)
            }
            Kind::Struct(fields) => {
                let mut out = Compound::new();
                for Field(name, kind, rule) in fields.iter() {
                    if matches!(rule, Rule::Opt) && !r.bool()? {
                        continue;
                    }
                    let value = ctx.enter(|| kind.decode(ctx, r)).with_context(|| (*name).to_owned())?;
                    match rule {
                        Rule::Def(default) if value == snbt::parse(default)? => {}
                        _ => {
                            out.insert(*name, value);
                        }
                    }
                }
                Tag::Compound(out)
            }
            Kind::Custom(decode, _) => ctx.enter(|| decode(ctx, r))?,
        })
    }

    pub fn encode(&self, ctx: &Ctx, tag: &Tag, w: &mut Vec<u8>) -> Result<()> {
        match self {
            Kind::Unit => {
                compound(tag)?;
            }
            Kind::Bool => w.put_bool(boolean(tag)?),
            Kind::VarInt => w.put_varint(int(tag)?),
            Kind::Int => w.put_i32(int(tag)?),
            Kind::Float => w.put_f32(float(tag)? as f32),
            Kind::Double => w.put_f64(float(tag)?),
            Kind::Str => w.put_string(string(tag)?),
            Kind::Ident => w.put_string(&qualified(string(tag)?)),
            Kind::Nbt => paper_nbt::write_network(w, tag),
            Kind::Enum(names) => {
                let name = string(tag)?;
                w.put_varint(names.iter().find(|(_, n)| *n == name).ok_or_else(|| anyhow!("unknown value {name}"))?.0);
            }
            Kind::Reg(registry) => w.put_varint(registry_id(registry, string(tag)?)?),
            Kind::Holder(registry, direct) => match (tag, direct) {
                (Tag::String(name), _) => w.put_varint(registry_id(registry, name)? + 1),
                (other, Some(direct)) => {
                    w.put_varint(0);
                    ctx.enter(|| direct.encode(ctx, other, w))?;
                }
                (other, None) => bail!("expected a name of {registry}, got {}", snbt::print(other)),
            },
            Kind::HolderSet(registry) => match tag {
                Tag::String(tag) if tag.starts_with('#') => {
                    w.put_varint(0);
                    w.put_string(&qualified(&tag[1..]));
                }
                Tag::String(name) => {
                    w.put_varint(2);
                    w.put_varint(registry_id(registry, name)?);
                }
                other => {
                    let names = elements(other)?;
                    w.put_varint(names.len() as i32 + 1);
                    for name in names {
                        w.put_varint(registry_id(registry, string(&name)?)?);
                    }
                }
            },
            Kind::List(of) => {
                let items = elements(tag)?;
                w.put_varint(items.len() as i32);
                for item in &items {
                    ctx.enter(|| of.encode(ctx, item, w))?;
                }
            }
            Kind::Fixed(n, of) => {
                let items = elements(tag)?;
                if items.len() != *n {
                    bail!("expected {n} elements, got {}", items.len());
                }
                for item in &items {
                    ctx.enter(|| of.encode(ctx, item, w))?;
                }
            }
            Kind::Map(key, value) => {
                let map = compound(tag)?;
                w.put_varint(map.len() as i32);
                for (k, v) in map.iter() {
                    key.encode(ctx, &Tag::String(k.clone()), w)?;
                    ctx.enter(|| value.encode(ctx, v, w))?;
                }
            }
            Kind::Struct(fields) => {
                let map = compound(tag)?;
                if ctx.strict {
                    if let Some((unknown, _)) = map.iter().find(|(k, _)| !fields.iter().any(|f| f.0 == *k)) {
                        bail!("unknown field {unknown}");
                    }
                }
                for Field(name, kind, rule) in fields.iter() {
                    let value = map.get(name);
                    if matches!(rule, Rule::Opt) {
                        w.put_bool(value.is_some());
                    }
                    let default;
                    let value = match (value, rule) {
                        (Some(value), _) => value,
                        (None, Rule::Opt) => continue,
                        (None, Rule::Def(text)) => {
                            default = snbt::parse(text)?;
                            &default
                        }
                        (None, Rule::Req) => bail!("missing field {name}"),
                    };
                    ctx.enter(|| kind.encode(ctx, value, w)).with_context(|| (*name).to_owned())?;
                }
            }
            Kind::Custom(_, encode) => ctx.enter(|| encode(ctx, tag, w))?,
        }
        Ok(())
    }
}
