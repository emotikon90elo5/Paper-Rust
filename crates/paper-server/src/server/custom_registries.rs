//! Registry entries and tags added by plugins (`RegistryEvents.ENCHANTMENT` and `DIALOG`,
//! `LifecycleEvents.TAGS` for those two registries). Plugins' bootstrappers make them, so
//! they are set once, before players are told the registries, and stay until a restart.
//!
//! Items keep enchantments as ids, so an enchantment a plugin once added keeps its id
//! (`paper-rs-registries.json` in the server's folder lists them in order). If no plugin
//! adds it any more, it stays as an entry that does nothing: items lose nothing.

use crate::net::ConfigPackets;
use crate::server::Server;
use anyhow::{anyhow, bail, Context, Result};
use paper_bridge::{bmap, Value};
use paper_nbt::Tag;
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;
use std::path::PathBuf;

const ENCHANTMENT: &str = "minecraft:enchantment";
const DIALOG: &str = "minecraft:dialog";
const FILE: &str = "paper-rs-registries.json";

/// Plugins' additions as installed: each registry's entries with their data, in id order.
#[derive(Default)]
pub struct Installed {
    entries: BTreeMap<&'static str, Vec<(String, Json)>>,
    /// Enchantments of the file that no plugin adds any more.
    retired: Vec<String>,
}

fn file(server: &Server) -> Option<PathBuf> {
    let root = &server.config.root;
    (!root.as_os_str().is_empty()).then(|| root.join(FILE))
}

fn known_enchantments(server: &Server) -> Result<Vec<String>> {
    let Some(path) = file(server) else { return Ok(Vec::new()) };
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<BTreeMap<String, Vec<String>>>(&bytes)
            .with_context(|| format!("reading {}", path.display()))
            .map(|mut f| f.remove("enchantment").unwrap_or_default()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Stands in for an enchantment whose plugin is gone. It goes on nothing new.
fn placeholder(key: &str) -> Json {
    json!({
        "description": {"text": key}, "supported_items": "minecraft:barrier", "weight": 1, "max_level": 255,
        "min_cost": {"base": 1, "per_level_above_first": 0}, "max_cost": {"base": 1, "per_level_above_first": 0},
        "anvil_cost": 1, "slots": []
    })
}

/// `registry.apply`: what the plugins' bootstrappers added.
pub fn api(server: &mut Server, args: &Value) -> Result<Value> {
    let additions = |name: &str| -> Result<Vec<(String, Json)>> {
        args.list(name)
            .unwrap_or(&[])
            .iter()
            .map(|entry| {
                let key = entry.at(0).as_str().ok_or_else(|| anyhow!("a registry entry without a key"))?;
                let data = serde_json::from_str(entry.at(1).as_str().ok_or_else(|| anyhow!("{key} has no data"))?)?;
                Ok((key.to_owned(), data))
            })
            .collect()
    };
    let mut tags = Vec::new();
    if let Value::Map(registries) = args.get("tags") {
        for (registry, of) in registries {
            if registry != ENCHANTMENT && registry != DIALOG {
                bail!("the tags of {registry} cannot be changed");
            }
            let Value::Map(of) = of else { continue };
            for (tag, keys) in of {
                let keys = match keys {
                    Value::List(keys) => keys.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
                    _ => Vec::new(),
                };
                tags.push((registry.clone(), tag.clone(), keys));
            }
        }
    }
    if server.custom_registries.is_none() {
        install(server, additions("enchantment")?, additions("dialog")?, tags)?;
    }
    let installed = server.custom_registries.as_ref().expect("just installed");
    let keys = |registry: &str| installed.entries.get(registry).map_or_else(Vec::new, |e| e.iter().map(|(k, _)| Value::Str(k.clone())).collect());
    for (registry, name) in [(ENCHANTMENT, "enchantment"), (DIALOG, "dialog")] {
        for (key, _) in additions(name)? {
            if !installed.entries.get(registry).is_some_and(|e| e.iter().any(|(k, _)| *k == key)) {
                log::warn!("Restart the server to add {key} to {registry}: registries are only set up when it starts");
            }
        }
    }
    Ok(bmap! {
        "enchantment" => Value::List(keys(ENCHANTMENT)),
        "dialog" => Value::List(keys(DIALOG)),
        // Vanilla's again: tags the plugins changed say what excludes what.
        "enchantments" => crate::plugins::api::enchantment_info(server),
        "retired" => Value::List(installed.retired.iter().map(|k| Value::Str(k.clone())).collect()),
    })
}

/// With no plugins adding any (no Java plugins, or none started), the enchantments the file
/// knows still have to exist for the items that hold them.
pub fn ensure(server: &mut Server) {
    if server.custom_registries.is_some() || known_enchantments(server).is_ok_and(|k| k.is_empty()) {
        return;
    }
    if let Err(e) = install(server, Vec::new(), Vec::new(), Vec::new()) {
        log::error!("Items with plugins' enchantments will not work: {e:#}");
    }
}

fn install(server: &mut Server, enchantments: Vec<(String, Json)>, dialogs: Vec<(String, Json)>, tags: Vec<(String, String, Vec<String>)>) -> Result<()> {
    // Ids stay: the file's order first, then what is new.
    let known = known_enchantments(server)?;
    let mut order = known.clone();
    for (key, _) in &enchantments {
        if !order.contains(key) {
            order.push(key.clone());
        }
    }
    for (registry, added) in [(ENCHANTMENT, &order), (DIALOG, &dialogs.iter().map(|d| d.0.clone()).collect())] {
        for key in added {
            if paper_data::synced::SYNCED_REGISTRIES.iter().any(|(r, e)| *r == registry && e.contains(&key.as_str())) {
                bail!("{registry} already has an entry {key}");
            }
        }
    }
    let mut retired = Vec::new();
    let enchantments: Vec<(String, Json)> = order
        .iter()
        .map(|key| {
            let data = enchantments.iter().find(|(k, _)| k == key).map(|(_, d)| d.clone()).unwrap_or_else(|| {
                retired.push(key.clone());
                placeholder(key)
            });
            (key.clone(), data)
        })
        .collect();
    if order != known {
        if let Some(path) = file(server) {
            let temp = path.with_extension("json.tmp");
            std::fs::write(&temp, serde_json::to_vec_pretty(&json!({ "enchantment": order }))?)?;
            std::fs::rename(&temp, &path).with_context(|| format!("writing {}", path.display()))?;
        }
    }
    let mut installed = Installed { entries: BTreeMap::new(), retired };
    installed.entries.insert(ENCHANTMENT, enchantments);
    installed.entries.insert(DIALOG, dialogs);

    let names: Vec<(String, String)> = installed.entries.iter().flat_map(|(registry, e)| e.iter().map(|(key, _)| ((*registry).to_owned(), key.clone()))).collect();
    paper_data::synced::extend(&names, &[]);
    let tags: Vec<(String, String, Vec<i32>)> = tags
        .into_iter()
        .map(|(registry, tag, keys)| {
            let ids = keys.iter().filter_map(|key| paper_data::synced::id(&registry, key)).collect();
            (registry, tag, ids)
        })
        .collect();
    paper_data::synced::extend(&names, &tags);

    let mut data = BTreeMap::new();
    for (registry, entries) in &installed.entries {
        let mut out = Vec::new();
        for (key, json) in entries {
            let mut tag: Tag = paper_protocol::text::json_to_nbt(json);
            super::dialogs::expand_snbt(&mut tag)?;
            out.push((key.clone(), tag));
        }
        data.insert(*registry, out);
    }
    if !names.is_empty() || !tags.is_empty() {
        let _ = server.shared.plugin_config_packets.set(ConfigPackets::build_with(&data, &tags));
    }
    server.loot.set_custom_enchantments(installed.entries[ENCHANTMENT].clone());
    server.custom_registries = Some(installed);
    Ok(())
}
