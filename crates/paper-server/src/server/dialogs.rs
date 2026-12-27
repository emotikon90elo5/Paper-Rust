//! Dialogs: showing and closing them for plugins, and the clicks that come back.
//!
//! A dialog arrives from the plugin host in the form of a dialog data file (JSON), except
//! that the free-form tags in it (`additions` of a `dynamic/custom` action, the `payload`
//! of a `custom` click) are SNBT strings.

use crate::server::Server;
use anyhow::{anyhow, bail, Result};
use paper_bridge::{bmap, Value};
use paper_nbt::{parse_snbt, Tag};
use paper_protocol::packets::play;
use paper_protocol::text::json_to_nbt;

/// The id of the registry dialog called `key`.
fn registered(key: &str) -> Option<i32> {
    let (_, entries) = paper_data::synced::SYNCED_REGISTRIES.iter().find(|(registry, _)| *registry == "minecraft:dialog")?;
    entries.iter().position(|entry| *entry == key).map(|i| i as i32)
}

/// Turns the SNBT strings of a converted dialog into the tags they stand for.
fn expand_snbt(tag: &mut Tag) -> Result<()> {
    match tag {
        Tag::List(items) => items.iter_mut().try_for_each(expand_snbt),
        Tag::Compound(c) => {
            let key = match c.get("type").and_then(Tag::as_str) {
                Some("minecraft:dynamic/custom" | "dynamic/custom") => Some("additions"),
                Some("minecraft:custom" | "custom") => Some("payload"),
                _ => None,
            };
            if let Some(key) = key {
                if let Some(Tag::String(text)) = c.get(key) {
                    let parsed = parse_snbt(text).ok_or_else(|| anyhow!("invalid SNBT in the dialog's {key}: {text}"))?;
                    c.insert(key.to_owned(), parsed);
                }
            }
            c.0.values_mut().try_for_each(expand_snbt)
        }
        _ => Ok(()),
    }
}

/// `dialog.show` and `dialog.close`.
pub fn api(server: &mut Server, method: &str, args: &Value) -> Result<Value> {
    let uuid: uuid::Uuid = args.str("uuid").ok_or_else(|| anyhow!("missing uuid"))?.parse()?;
    let id = *server.by_uuid.get(&uuid).ok_or_else(|| anyhow!("player {uuid} is not online"))?;
    match method {
        "dialog.show" => {
            let packet = match args.str("key") {
                Some(key) => play::ShowDialog::Registered(registered(key).ok_or_else(|| anyhow!("no dialog {key} is registered"))?),
                None => {
                    let json = serde_json::from_str(args.str("dialog").ok_or_else(|| anyhow!("missing dialog"))?)?;
                    let mut tag = json_to_nbt(&json);
                    expand_snbt(&mut tag)?;
                    play::ShowDialog::Inline(tag)
                }
            };
            server.send(id, &packet);
        }
        "dialog.close" => server.send(id, &play::ClearDialog {}),
        other => bail!("unknown dialog method {other}"),
    }
    Ok(Value::Null)
}

/// A player clicked something with a `custom` action: a dialog's button, or text.
pub(super) fn custom_click(server: &mut Server, id: i32, click: play::CustomClickAction) {
    // The values of a compound, as a dialog's inputs send them.
    let mut fields = std::collections::BTreeMap::new();
    if let Some(Tag::Compound(c)) = &click.payload {
        for (key, value) in c.iter() {
            let value = match value {
                Tag::String(s) => Value::Str(s.clone()),
                Tag::Byte(v) => Value::Int(*v as i64),
                Tag::Short(v) => Value::Int(*v as i64),
                Tag::Int(v) => Value::Int(*v as i64),
                Tag::Long(v) => Value::Int(*v),
                Tag::Float(v) => Value::Float(*v as f64),
                Tag::Double(v) => Value::Float(*v),
                _ => continue,
            };
            fields.insert(key.clone(), value);
        }
    }
    let Some(player) = server.players.get(&id) else { return };
    let mut args = bmap! { "uuid" => player.uuid().to_string(), "key" => click.id.as_str(), "fields" => Value::Map(fields) };
    if let Some(payload) = &click.payload {
        args.set("payload", Value::Str(payload.to_string()));
    }
    crate::plugins::events::on_custom_click(server, &click.id, args);
}
