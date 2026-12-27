//! No items made or lost: what is on the cursor, in the 2x2 grid and in a workstation when a
//! player quits or dies, and plugins that change things, kick players or take blocks away in
//! the middle of a drop, a pickup, a trade or a hopper's move.

mod common;

use common::*;
use paper_data::{blocks, items};
use paper_plugin::{bmap, Event, Info, Plugin, Value};
use paper_protocol::codec::BlockPos;
use paper_protocol::packets::play;
use paper_protocol::text::Component;
use paper_protocol::types::{HashedSlot, ItemStack, Slot};
use paper_server::config::{Config, Difficulty, GameMode};
use paper_server::server::containers::MenuKind;
use paper_server::server::mobs::SpawnReason;
use paper_server::server::Server;
use paper_server::world::entity::{EntityKind, Vec3};
use paper_server::world::merchant::{ItemCost, Offer};
use paper_server::RunningServer;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(200);

/// A plugin of one event.
macro_rules! plugin {
    ($name:ident, $event:literal, $handler:expr) => {
        #[derive(Default)]
        struct $name;

        impl Plugin for $name {
            fn info(&self) -> Info {
                Info::new(stringify!($name), "1").listen($event)
            }

            fn event(&mut self, server: &mut paper_plugin::Server, event: &mut Event) {
                let handler: fn(&mut paper_plugin::Server, &mut Event) = $handler;
                handler(server, event);
            }
        }
    };
}

fn uuid(event: &Event) -> String {
    event.player().expect("a player").uuid
}

plugin!(KicksOnClose, "InventoryCloseEvent", |server, event| {
    server.call("player.kick", bmap! { "uuid" => uuid(event) }).unwrap();
});
plugin!(KicksOnDrop, "PlayerDropItemEvent", |server, event| {
    // (Refused while the player is leaving already.)
    let _ = server.call("player.kick", bmap! { "uuid" => uuid(event) });
    event.cancel();
});
plugin!(TakesPickups, "EntityPickupItemEvent", |server, event| {
    let id = event.get("item_entity").as_i64().unwrap();
    server.call("entity.remove", bmap! { "id" => id }).unwrap();
});
plugin!(TakesHopperPickups, "InventoryPickupItemEvent", |server, event| {
    let id = event.get("entity").i64("entity").unwrap();
    server.call("entity.remove", bmap! { "id" => id }).unwrap();
});
plugin!(TakesPayment, "PlayerPurchaseEvent", |server, event| {
    let inventory = bmap! { "kind" => "crafting", "uuid" => uuid(event) };
    let nothing = Value::List(vec![Value::List(vec![0i64.into(), Value::Null])]);
    server.call("inventory.set", bmap! { "inventory" => inventory, "slots" => nothing }).unwrap();
});
plugin!(ClosesOnTrade, "PlayerPurchaseEvent", |server, event| {
    server.call("player.close_inventory", bmap! { "uuid" => uuid(event) }).unwrap();
});
plugin!(BreaksTheFurnace, "InventoryMoveItemEvent", |server, _| {
    server.set_block("world", FURNACE.x, FURNACE.y, FURNACE.z, "minecraft:air").unwrap();
});

const FURNACE: BlockPos = BlockPos { x: 4, y: -60, z: 4 };

fn survival(c: &mut Config) {
    c.properties.gamemode = GameMode::Survival;
    c.properties.difficulty = Difficulty::Peaceful;
}

fn item(name: &str) -> i32 {
    items::id(name).unwrap() as i32
}

fn join(server: &RunningServer, name: &str) -> Client {
    let mut client = Client::join(server.port(), name);
    client.expect::<play::PlayerPosition>();
    client.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
    client.drain(QUIET);
    client.clear_backlog();
    client
}

fn wait_until(server: &RunningServer, what: &str, f: impl Fn(&mut Server) -> bool + Send + Copy + 'static) {
    let deadline = Instant::now() + TIMEOUT;
    while server.handle.run(f) != Some(true) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How many of an item lie on the ground.
fn on_ground(s: &Server, item: i32) -> i32 {
    s.worlds[0].entities.values().filter(|e| !e.removed).filter_map(|e| if let EntityKind::Item { stack: Slot(Some(s)), .. } = &e.kind { Some(s) } else { None }).filter(|s| s.item == item).map(|s| s.count).sum()
}

/// How many of an item a player has in the inventory, the 2x2 grid included.
fn in_inventory(s: &Server, player: i32, item: i32) -> i32 {
    s.players[&player].inventory.iter().filter_map(|s| s.0.as_ref()).filter(|s| s.item == item).map(|s| s.count).sum()
}

/// Seven stone in a stonecutter, three logs in the 2x2 grid and five diamonds on the cursor;
/// `full`: with dirt in every other slot.
fn hold_things(s: &mut Server, player: i32, full: bool) {
    let kind = MenuKind::Stonecutter { world: 0, pos: BlockPos::new(8, -60, 8) };
    assert!(s.open_menu(player, kind, "minecraft:stonecutter", Component::text("")));
    let p = s.players.get_mut(&player).unwrap();
    p.open_menu.as_mut().unwrap().craft_grid[0] = Slot::of(item("minecraft:stone"), 7);
    p.inventory[1] = Slot::of(item("minecraft:oak_log"), 3);
    p.carried = Slot::of(item("minecraft:diamond"), 5);
    if full {
        p.inventory[9..45].fill(Slot::of(item("minecraft:dirt"), 64));
    }
}

fn held_things() -> [(i32, i32); 3] {
    [(item("minecraft:stone"), 7), (item("minecraft:oak_log"), 3), (item("minecraft:diamond"), 5)]
}

fn temp_root(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paper-rs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn quitting_keeps_what_the_player_was_holding() {
    let root = temp_root("quitting");
    let server = start_server(|c| {
        survival(c);
        c.root = root.clone();
    });
    let alice = join(&server, "Alice");
    let id = alice.entity_id;
    server.handle.run(move |s| hold_things(s, id, false)).unwrap();
    drop(alice);
    wait_until(&server, "Alice to leave", |s| s.players.is_empty());
    let alice = join(&server, "Alice");
    let id = alice.entity_id;
    for (item, count) in held_things() {
        assert_eq!(server.handle.run(move |s| (in_inventory(s, id, item), on_ground(s, item))).unwrap(), (count, 0));
    }
    // With no room left, they fall.
    server.handle.run(move |s| hold_things(s, id, true)).unwrap();
    drop(alice);
    wait_until(&server, "Alice to leave again", |s| s.players.is_empty());
    for (item, count) in held_things() {
        assert_eq!(server.handle.run(move |s| on_ground(s, item)).unwrap(), count);
    }
    server.stop();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dying_drops_or_keeps_what_the_player_was_holding() {
    let server = start_server(survival);
    let mut alice = join(&server, "Alice");
    let id = alice.entity_id;
    // Kept, with the rest of the inventory.
    server
        .handle
        .run(move |s| {
            s.set_game_rule(0, "keep_inventory", paper_data::game_rules::Value::Bool(true));
            hold_things(s, id, false);
        })
        .unwrap();
    server.handle.console_command("kill Alice");
    alice.expect::<play::PlayerCombatKill>();
    for (item, count) in held_things() {
        assert_eq!(server.handle.run(move |s| (in_inventory(s, id, item), on_ground(s, item))).unwrap(), (count, 0));
    }
    alice.send(&play::ClientCommand { action: paper_protocol::codec::VarInt(0) });
    wait_until(&server, "the respawn", |s| s.players.values().all(|p| !p.dead));
    // Dropped once each.
    server
        .handle
        .run(move |s| {
            s.set_game_rule(0, "keep_inventory", paper_data::game_rules::Value::Bool(false));
            s.players.get_mut(&id).unwrap().inventory.fill(Slot::EMPTY);
            hold_things(s, id, true);
        })
        .unwrap();
    server.handle.console_command("kill Alice");
    wait_until(&server, "the death", |s| s.players.values().all(|p| p.dead));
    for (item, count) in held_things() {
        assert_eq!(server.handle.run(move |s| (in_inventory(s, id, item), on_ground(s, item))).unwrap(), (0, count));
    }
    assert_eq!(server.handle.run(move |s| on_ground(s, item("minecraft:dirt"))).unwrap(), 36 * 64);
    server.stop();
}

/// Closes Alice's window with a plugin that kicks her in the middle of it: what she held is
/// in her saved inventory or on the ground, once.
fn kicked_while_closing(name: &str, plugin: paper_plugin::Entry, full: bool) {
    let root = temp_root(name);
    let config = |c: &mut Config| {
        survival(c);
        c.root = root.clone();
    };
    let server = start_server_with_natives(config, vec![plugin]);
    let alice = join(&server, "Alice");
    let id = alice.entity_id;
    server
        .handle
        .run(move |s| {
            hold_things(s, id, full);
            s.close_menu(id, true);
        })
        .unwrap();
    // She leaves once what the plugin ran for is done.
    let ground = server
        .handle
        .run(move |s| {
            assert!(!s.players.contains_key(&id), "kicked");
            held_things().map(|(item, _)| on_ground(s, item))
        })
        .unwrap();
    drop(alice);
    let alice = join(&server, "Alice");
    let id = alice.entity_id;
    let saved = server.handle.run(move |s| held_things().map(|(item, _)| in_inventory(s, id, item))).unwrap();
    for (i, (_, count)) in held_things().into_iter().enumerate() {
        assert_eq!(ground[i] + saved[i], count, "on the ground {ground:?}, saved {saved:?}");
    }
    server.stop();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_plugin_kicking_as_the_window_closes_neither_loses_nor_doubles_items() {
    kicked_while_closing("kick-close", paper_plugin::entry::<KicksOnClose>(), false);
    kicked_while_closing("kick-close-full", paper_plugin::entry::<KicksOnClose>(), true);
}

#[test]
fn a_plugin_kicking_as_items_drop_neither_loses_nor_doubles_items() {
    kicked_while_closing("kick-drop", paper_plugin::entry::<KicksOnDrop>(), true);
}

#[test]
fn items_a_plugin_takes_during_the_pickup_are_not_picked_up() {
    let server = start_server_with_natives(survival, vec![paper_plugin::entry::<TakesPickups>()]);
    let alice = join(&server, "Alice");
    let id = alice.entity_id;
    let diamond = item("minecraft:diamond");
    server
        .handle
        .run(move |s| {
            let at = s.players[&id].loc;
            s.spawn_item(0, Vec3::new(at.x, at.y, at.z), Slot::of(diamond, 3), Vec3::new(0.0, 0.0, 0.0), 0).unwrap();
        })
        .unwrap();
    wait_until(&server, "the item to go", move |s| on_ground(s, diamond) == 0);
    assert_eq!(server.handle.run(move |s| in_inventory(s, id, diamond)).unwrap(), 0);
    server.stop();
}

fn put(s: &mut Server, pos: BlockPos, block: &str) {
    s.set_block_and_update(0, pos, blocks::default_state(block).unwrap());
}

#[test]
fn items_a_plugin_takes_from_a_hopper_are_not_picked_up() {
    let server = start_server_with_natives(survival, vec![paper_plugin::entry::<TakesHopperPickups>()]);
    let _alice = join(&server, "Alice");
    let diamond = item("minecraft:diamond");
    let hopper = BlockPos::new(3, -60, 3);
    server
        .handle
        .run(move |s| {
            put(s, hopper, "minecraft:hopper");
            s.spawn_item(0, Vec3::new(3.5, -59.0, 3.5), Slot::of(diamond, 3), Vec3::new(0.0, 0.0, 0.0), 40).unwrap();
        })
        .unwrap();
    wait_until(&server, "the item to go", move |s| on_ground(s, diamond) == 0);
    assert!(server.handle.run(move |s| s.container_items(0, hopper)).unwrap().iter().all(Slot::is_empty));
    server.stop();
}

/// Alice trades eight wheat for an emerald with a listener in between; returns the wheat and
/// emeralds she has afterwards, with the window closed.
fn trade_with(plugin: paper_plugin::Entry, mode: i32) -> (i32, i32) {
    let server = start_server_with_natives(survival, vec![plugin]);
    let alice = join(&server, "Alice");
    let id = alice.entity_id;
    let (wheat, emerald) = (item("minecraft:wheat"), item("minecraft:emerald"));
    let counts = server
        .handle
        .run(move |s| {
            let villager = s.spawn_mob(0, "minecraft:villager", Vec3::new(3.5, -60.0, 3.5), SpawnReason::Command).unwrap();
            let offers = vec![Offer::new(ItemCost::new(wheat, 4), None, ItemStack::new(emerald, 1), 16, 2, 0.05)];
            s.worlds[0].entities.get_mut(&villager).unwrap().mob_mut().unwrap().merchant.as_deref_mut().unwrap().offers = Some(offers);
            assert!(s.start_trading(id, 0, villager));
            let menu = s.players.get_mut(&id).unwrap().open_menu.as_mut().unwrap();
            let window_id = menu.window_id;
            let click = |slot, mode| play::ContainerClick { window_id, state_id: 0, slot, button: 0, mode, changed_slots: Vec::new(), carried: HashedSlot(None) };
            // The wheat goes from the cursor into the payment slot, then the result is taken.
            s.players.get_mut(&id).unwrap().carried = Slot::of(wheat, 8);
            s.handle_container_click(id, click(0, 0));
            assert_eq!(s.players[&id].open_menu.as_ref().unwrap().craft_grid[2], Slot::of(emerald, 1));
            s.handle_container_click(id, click(2, mode));
            s.close_menu(id, true);
            (in_inventory(s, id, wheat) + on_ground(s, wheat), in_inventory(s, id, emerald) + on_ground(s, emerald))
        })
        .unwrap();
    server.stop();
    counts
}

#[test]
fn trades_go_by_what_a_plugin_left_of_the_payment() {
    for mode in [0, 1, 4] {
        assert_eq!(trade_with(paper_plugin::entry::<TakesPayment>(), mode), (0, 0), "mode {mode}: no payment, no emerald");
        assert_eq!(trade_with(paper_plugin::entry::<ClosesOnTrade>(), mode), (8, 0), "mode {mode}: the payment came back when the window closed");
    }
}

#[test]
fn a_plugin_breaking_what_a_hopper_fills_does_not_bring_the_server_down() {
    let server = start_server_with_natives(survival, vec![paper_plugin::entry::<BreaksTheFurnace>()]);
    let _alice = join(&server, "Alice");
    let coal = item("minecraft:coal");
    let hopper = FURNACE.offset(0, 1, 0);
    server
        .handle
        .run(move |s| {
            put(s, FURNACE, "minecraft:furnace");
            put(s, hopper, "minecraft:hopper");
            s.set_container_items(0, hopper, &[Slot::of(coal, 2), Slot::EMPTY, Slot::EMPTY, Slot::EMPTY, Slot::EMPTY]);
        })
        .unwrap();
    wait_until(&server, "the furnace to go", |s| s.worlds[0].block_at(FURNACE.x, FURNACE.y, FURNACE.z) == Some(blocks::AIR));
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(server.handle.run(move |s| s.container_items(0, hopper)[0].clone()), Some(Slot::of(coal, 2)), "the coal stays in the hopper");
    server.stop();
}

#[test]
fn blocked_hoppers_go_on_at_their_pace_once_there_is_room() {
    let server = start_server(survival);
    let _alice = join(&server, "Alice");
    let stick = item("minecraft:stick");
    let (hopper, barrel) = (BlockPos::new(3, -60, 3), BlockPos::new(3, -61, 3));
    let full = || vec![Slot::of(item("minecraft:dirt"), 64); 27];
    server
        .handle
        .run(move |s| {
            put(s, barrel, "minecraft:barrel");
            put(s, hopper, "minecraft:hopper");
            s.set_container_items(0, barrel, &full());
            s.set_container_items(0, hopper, &[Slot::of(stick, 4), Slot::EMPTY, Slot::EMPTY, Slot::EMPTY, Slot::EMPTY]);
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(600));
    // Blocked: nothing moved. Then room for the sticks.
    let freed = server
        .handle
        .run(move |s| {
            assert_eq!(s.container_items(0, hopper)[0], Slot::of(stick, 4));
            let mut items = full();
            items[13] = Slot::EMPTY;
            s.set_container_items(0, barrel, &items);
            s.tick
        })
        .unwrap();
    // The tick each stick was first seen in the barrel.
    let mut seen: Vec<u64> = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    while seen.len() < 4 && Instant::now() < deadline {
        let (tick, count) = server.handle.run(move |s| (s.tick, s.container_items(0, barrel)[13].0.as_ref().map_or(0, |s| s.count))).unwrap();
        seen.resize(count as usize, tick);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(seen[0] <= freed + 2, "it goes on at once: freed at {freed}, {seen:?}");
    // Eight ticks of waiting, then the next one. (Seen a tick late now and then on a busy machine.)
    assert!((26..=28).contains(&(seen[3] - seen[0])), "nine ticks apart: {seen:?}");
    server.stop();
}
