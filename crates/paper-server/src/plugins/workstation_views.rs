//! Anvil and enchanting table windows for plugins: `PrepareAnvilEvent`,
//! `PrepareItemEnchantEvent`, `EnchantItemEvent`, and what `AnvilView` and `EnchantmentView`
//! read and change (the `anvil.*` and `enchanting.*` calls).

use super::api::{item_value, slot_from};
use super::events::{fire, listens};
use crate::server::containers::MenuKind;
use crate::server::Server;
use anyhow::{anyhow, bail, Result};
use paper_bridge::{bmap, Value};
use paper_protocol::codec::BlockPos;
use paper_protocol::types::Slot;
use uuid::Uuid;

/// The three offers of an enchanting table: cost, the enchantment shown (-1: none), its level.
pub type Offers = [(i32, i32, i32); 3];

fn uuid_of(server: &Server, player: i32) -> Option<String> {
    server.players.get(&player).map(|p| p.uuid().to_string())
}

fn offers_value(offers: &Offers) -> Value {
    Value::List(offers.iter().map(|(cost, id, level)| bmap! { "cost" => *cost, "enchantment" => *id, "level" => *level }).collect())
}

fn offers_from(value: &Value) -> Option<Offers> {
    let list = value.as_list()?;
    let mut out = [(0, -1, -1); 3];
    for (offer, value) in out.iter_mut().zip(list) {
        if !value.is_null() {
            *offer = (value.i32("cost")?, value.i32("enchantment")?, value.i32("level")?);
        }
    }
    Some(out)
}

fn block_value(server: &Server, world: usize, pos: BlockPos) -> Value {
    bmap! { "world" => server.worlds[world].name.clone(), "x" => pos.x, "y" => pos.y, "z" => pos.z }
}

/// The player's open enchanting table: its window id and place.
fn table(server: &Server, player: i32) -> Option<(i32, usize, BlockPos)> {
    let menu = server.players.get(&player)?.open_menu.as_ref()?;
    match menu.kind {
        MenuKind::Enchanting { world, pos } => Some((menu.window_id, world, pos)),
        _ => None,
    }
}

/// `PrepareAnvilEvent`, after the anvil worked out its result and cost. Listeners may change
/// the result (through the event) and the costs (through the view).
pub fn on_prepare_anvil(server: &mut Server, player: i32) {
    if !listens(server, "PrepareAnvilEvent") {
        return;
    }
    let (Some(uuid), Some(menu)) = (uuid_of(server, player), server.players.get(&player).and_then(|p| p.open_menu.as_ref())) else { return };
    let window = menu.window_id;
    let args = bmap! { "uuid" => uuid, "result" => item_value(&menu.craft_grid[2]) };
    let Some(answer) = fire(server, "PrepareAnvilEvent", "event.prepare_anvil", args) else { return };
    let Ok(result) = slot_from(answer.get("result")) else { return };
    // The window may be gone, or another one.
    if let Some(menu) = server.players.get_mut(&player).and_then(|p| p.open_menu.as_mut()).filter(|m| m.window_id == window) {
        menu.craft_grid[2] = result;
    }
}

/// `PrepareItemEnchantEvent`, when an enchanting table worked out its offers. Returns the
/// offers as listeners left them (none if cancelled).
pub fn on_prepare_enchant(server: &mut Server, player: i32, item: &Slot, offers: Offers, bonus: i32) -> Offers {
    if !listens(server, "PrepareItemEnchantEvent") || item.is_empty() {
        return offers;
    }
    let (Some(uuid), Some((_, world, pos))) = (uuid_of(server, player), table(server, player)) else { return offers };
    let args = bmap! {
        "uuid" => uuid,
        "block" => block_value(server, world, pos),
        "item" => item_value(item),
        "offers" => offers_value(&offers),
        "bonus" => bonus,
        "cancelled" => offers.iter().all(|o| o.0 <= 0),
    };
    let Some(answer) = fire(server, "PrepareItemEnchantEvent", "event.prepare_enchant", args) else { return offers };
    if answer.bool("cancelled") == Some(true) {
        return [(0, -1, -1); 3];
    }
    offers_from(answer.get("offers")).unwrap_or(offers)
}

/// What a click on an offer is about to do.
pub struct Enchant {
    /// The experience level needed.
    pub cost: i32,
    pub enchantments: Vec<(i32, i32)>,
    pub item: Slot,
}

/// `EnchantItemEvent`. `None` if cancelled.
pub fn on_enchant(server: &mut Server, player: i32, button: i32, hint: (i32, i32), enchant: Enchant) -> Option<Enchant> {
    if !listens(server, "EnchantItemEvent") {
        return Some(enchant);
    }
    let (Some(uuid), Some((_, world, pos))) = (uuid_of(server, player), table(server, player)) else { return Some(enchant) };
    let pairs = |list: &[(i32, i32)]| Value::List(list.iter().map(|(id, level)| Value::List(vec![(*id).into(), (*level).into()])).collect());
    let args = bmap! {
        "uuid" => uuid,
        "block" => block_value(server, world, pos),
        "item" => item_value(&enchant.item),
        "cost" => enchant.cost,
        "button" => button,
        "enchantments" => pairs(&enchant.enchantments),
        "hint" => hint.0,
        "hint_level" => hint.1,
    };
    let Some(answer) = fire(server, "EnchantItemEvent", "event.enchant", args) else { return Some(enchant) };
    if answer.bool("cancelled") == Some(true) {
        return None;
    }
    Some(Enchant {
        cost: answer.i32("cost").unwrap_or(enchant.cost),
        enchantments: match answer.list("enchantments") {
            Some(list) => list.iter().filter_map(|p| Some((p.at(0).as_i32()?, p.at(1).as_i32()?))).collect(),
            None => enchant.enchantments,
        },
        item: slot_from(answer.get("item")).unwrap_or(enchant.item),
    })
}

fn player_of(server: &Server, args: &Value) -> Result<i32> {
    let uuid: Uuid = args.str("uuid").ok_or_else(|| anyhow!("missing uuid"))?.parse()?;
    server.by_uuid.get(&uuid).copied().ok_or_else(|| anyhow!("player {uuid} is not online"))
}

pub(super) fn handle(server: &mut Server, method: &str, args: &Value) -> Result<Value> {
    let id = player_of(server, args)?;
    let Some(menu) = server.players.get_mut(&id).and_then(|p| p.open_menu.as_mut()) else { return Ok(Value::Null) };
    let window = menu.window_id;
    let is_anvil = matches!(menu.kind, MenuKind::Anvil { .. });
    Ok(match method {
        "anvil.get" if is_anvil => bmap! {
            "name" => menu.anvil.name.clone(),
            "cost" => menu.anvil.cost,
            "repair_count" => menu.anvil.repair_count,
            "max_cost" => menu.anvil.max_cost(),
            "bypass_level" => menu.anvil.bypass_level,
        },
        "anvil.set" if is_anvil => {
            if let Some(cost) = args.i32("repair_count") {
                menu.anvil.repair_count = cost;
            }
            if let Some(max) = args.i32("max_cost") {
                menu.anvil.max_cost = Some(max);
            }
            if let Some(bypass) = args.bool("bypass_level") {
                menu.anvil.bypass_level = bypass;
            }
            if let Some(cost) = args.i32("cost") {
                menu.anvil.cost = cost;
                server.window_property(id, 0, cost);
            }
            Value::Null
        }
        "enchanting.get" | "enchanting.set" if table(server, id).is_some() => {
            let seed = server.players[&id].enchantment_seed;
            match method {
                "enchanting.get" => {
                    let offers = server.plugin_data.enchant_offers.get(&id).filter(|(w, _)| *w == window).map(|(_, o)| *o);
                    bmap! { "seed" => seed, "offers" => offers.map(|o| offers_value(&o)) }
                }
                _ => {
                    if let Some(seed) = args.i32("seed") {
                        if let Some(p) = server.players.get_mut(&id) {
                            p.enchantment_seed = seed;
                        }
                        server.update_enchanting_table(id);
                    }
                    if !args.get("offers").is_null() {
                        let offers = offers_from(args.get("offers")).ok_or_else(|| anyhow!("malformed offers"))?;
                        server.show_offers(id, window, offers);
                    }
                    Value::Null
                }
            }
        }
        "anvil.get" | "anvil.set" | "enchanting.get" | "enchanting.set" => Value::Null,
        other => bail!("unknown method {other}"),
    })
}
