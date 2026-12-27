//! Minecarts: put on rails, ridden, rolling along slopes, curves, powered, detector and
//! activator rails, pushed, broken into their item; chest, hopper, furnace and TNT
//! minecarts; and what they keep over a restart.

mod common;

use common::*;
use paper_data::{blocks, items};
use paper_protocol::codec::{BlockPos, VarInt};
use paper_protocol::packets::play;
use paper_protocol::types::{HashedSlot, LpVec3, Slot};
use paper_server::config::GameMode;
use paper_server::server::mobs::SpawnReason;
use paper_server::world::entity::{EntityKind, Vec3};
use paper_server::RunningServer;
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(300);
/// The blocks of the flat world's floor level.
const Y: i32 = -60;

fn item(name: &str) -> i32 {
    items::id(name).unwrap() as i32
}

/// Waits while reading what the server sends, so keep-alives are answered.
fn wait_reading(client: &mut Client, what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        client.drain(Duration::from_millis(50));
        client.clear_backlog();
    }
}

/// Mobs that spawn by themselves would get in the carts, or in their way.
fn start_quiet(tweak: impl FnOnce(&mut paper_server::config::Config)) -> RunningServer {
    let server = start_server(tweak);
    server.handle.run(|s| s.set_game_rule(0, "spawn_mobs", paper_data::game_rules::Value::Bool(false))).unwrap();
    server
}

fn join(server: &RunningServer) -> (Client, i32) {
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    alice.drain(QUIET);
    alice.clear_backlog();
    let id = alice.entity_id;
    (alice, id)
}

fn state(name: &str, properties: &[(&str, &str)]) -> u32 {
    properties.iter().fold(blocks::default_state(name).unwrap(), |s, (k, v)| blocks::with_property(s, k, v).unwrap())
}

fn set(server: &RunningServer, x: i32, y: i32, z: i32, block: u32) {
    server.handle.run(move |s| s.set_block_and_update(0, BlockPos::new(x, y, z), block)).unwrap();
}

fn block(server: &RunningServer, x: i32, y: i32, z: i32) -> u32 {
    server.handle.run(move |s| s.worlds[0].block_at(x, y, z).unwrap()).unwrap()
}

fn rail(shape: &str) -> u32 {
    state("minecraft:rail", &[("shape", shape)])
}

/// A rail going east from `x0` to `x1` at z.
fn track(server: &RunningServer, x0: i32, x1: i32, z: i32) {
    for x in x0..=x1 {
        set(server, x, Y, z, rail("east_west"));
    }
}

fn spawn(server: &RunningServer, name: &'static str, x: f64, z: f64) -> i32 {
    server.handle.run(move |s| s.spawn_mob(0, name, Vec3::new(x, Y as f64 + 0.0625, z), SpawnReason::Command).unwrap()).unwrap()
}

fn position(server: &RunningServer, id: i32) -> Option<Vec3> {
    server.handle.run(move |s| s.worlds[0].entities.get(&id).filter(|e| !e.removed).map(|e| e.pos)).unwrap()
}

fn push(server: &RunningServer, id: i32, x: f64, z: f64) {
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&id).unwrap().vel = Vec3::new(x, 0.0, z)).unwrap();
}

/// The only minecart of a type.
fn find(server: &RunningServer, name: &'static str) -> Option<i32> {
    server.handle.run(move |s| s.worlds[0].entities.values().find(|e| !e.removed && e.info.name == name).map(|e| e.id)).unwrap()
}

fn lying(server: &RunningServer, what: i32) -> i32 {
    server
        .handle
        .run(move |s| {
            s.worlds[0]
                .entities
                .values()
                .filter(|e| !e.removed)
                .filter_map(|e| match &e.kind {
                    EntityKind::Item { stack, .. } => stack.0.as_ref().filter(|i| i.item == what).map(|i| i.count),
                    _ => None,
                })
                .sum()
        })
        .unwrap()
}

fn chest(server: &RunningServer, id: i32) -> Vec<Slot> {
    server.handle.run(move |s| s.worlds[0].entities[&id].chest().unwrap().items.clone()).unwrap()
}

fn click(client: &mut Client, id: i32, sneaking: bool) {
    client.send(&play::Interact { entity_id: VarInt(id), hand: VarInt(0), target: LpVec3(0.0, 0.3, 0.0), sneaking });
}

#[test]
fn minecarts_are_placed_ridden_and_broken() {
    let server = start_quiet(|c| c.properties.gamemode = GameMode::Survival);
    let (mut alice, id) = join(&server);
    track(&server, 9, 24, 9);
    let minecart = item("minecraft:minecart");
    server.handle.run(move |s| s.set_inventory_slot(id, 36, Slot::of(minecart, 2))).unwrap();
    let use_on = |pos: BlockPos, sequence: i32| play::UseItemOn { hand: VarInt(0), pos, face: VarInt(1), cursor_x: 0.5, cursor_y: 0.1, cursor_z: 0.5, inside_block: false, world_border_hit: false, sequence: VarInt(sequence) };
    alice.send(&use_on(BlockPos::new(10, Y, 9), 1));
    wait_reading(&mut alice, "a minecart", || find(&server, "minecraft:minecart").is_some());
    let cart = find(&server, "minecraft:minecart").unwrap();
    wait_reading(&mut alice, "it on the rail", || position(&server, cart).is_some_and(|p| (p.x - 10.5).abs() < 0.01 && (p.y - (Y as f64 + 0.0625)).abs() < 0.01));
    assert_eq!(server.handle.run(move |s| s.players[&id].inventory[36].clone()).unwrap(), Slot::of(minecart, 1));

    // Alice gets in and pushes it along with her forward key, looking east.
    click(&mut alice, cart, false);
    wait_reading(&mut alice, "Alice in the cart", || server.handle.run(move |s| s.players[&id].vehicle).unwrap() == Some(cart));
    alice.send(&play::MovePlayerRot { yaw: -90.0, pitch: 0.0, flags: 0 });
    alice.send(&play::PlayerInput { flags: play::input_flags::FORWARD });
    wait_reading(&mut alice, "the cart to start", || position(&server, cart).is_some_and(|p| p.x > 10.52));
    push(&server, cart, 0.3, 0.0);
    wait_reading(&mut alice, "the cart to roll", || position(&server, cart).is_some_and(|p| p.x > 13.0));
    let at = server.handle.run(move |s| (s.players[&id].loc.x, s.players[&id].loc.y)).unwrap();
    assert!(at.0 > 12.0 && at.1 < Y as f64, "Alice rides along, seated low: {at:?}");

    // Sneaking gets out; a good blow breaks the cart into its item.
    alice.send(&play::PlayerInput { flags: play::input_flags::SNEAK });
    wait_reading(&mut alice, "Alice out", || server.handle.run(move |s| s.players[&id].vehicle).unwrap().is_none());
    alice.send(&play::PlayerInput { flags: 0 });
    push(&server, cart, 0.0, 0.0);
    let p = position(&server, cart).unwrap();
    server.handle.run(move |s| s.teleport(id, paper_server::server::player::Location { x: p.x, y: Y as f64, z: p.z + 1.5, yaw: 180.0, pitch: 30.0 })).unwrap();
    server.handle.run(move |s| s.set_inventory_slot(id, 36, Slot::of(item("minecraft:iron_sword"), 1))).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    alice.send(&play::Attack { entity_id: VarInt(cart) });
    wait_reading(&mut alice, "the cart broken", || position(&server, cart).is_none());
    let held = server.handle.run(move |s| s.players[&id].inventory.iter().filter_map(|s| s.0.as_ref()).filter(|i| i.item == minecart).map(|i| i.count).sum::<i32>()).unwrap();
    assert_eq!(lying(&server, minecart) + held, 1, "the minecart item drops");
    server.stop();
}

#[test]
fn creative_players_break_minecarts_without_a_drop() {
    let server = start_quiet(|c| c.properties.gamemode = GameMode::Creative);
    let (mut alice, _) = join(&server);
    track(&server, 9, 11, 9);
    let cart = spawn(&server, "minecraft:minecart", 9.5, 9.5);
    std::thread::sleep(Duration::from_millis(200));
    alice.send(&play::Attack { entity_id: VarInt(cart) });
    wait_reading(&mut alice, "the cart gone", || position(&server, cart).is_none());
    assert_eq!(lying(&server, item("minecraft:minecart")), 0);
    server.stop();
}

#[test]
fn minecarts_follow_slopes_curves_and_powered_rails() {
    let server = start_quiet(|c| c.properties.gamemode = GameMode::Creative);
    let (mut alice, _) = join(&server);
    let stone = blocks::default_state("minecraft:stone").unwrap();
    // Down a slope: it speeds up on its own, rolls on and leaves the end of the track.
    set(&server, 10, Y, 12, stone);
    set(&server, 11, Y, 12, rail("ascending_west"));
    track(&server, 12, 12, 12);
    set(&server, 10, Y + 1, 12, rail("east_west"));
    let down = server.handle.run(|s| s.spawn_mob(0, "minecraft:minecart", Vec3::new(11.3, Y as f64 + 0.8, 12.5), SpawnReason::Command).unwrap()).unwrap();
    wait_reading(&mut alice, "the cart down the slope and off the track", || position(&server, down).is_some_and(|p| p.x > 13.0 && p.y < Y as f64 + 0.1));

    // Round a corner: east, then south.
    track(&server, 9, 11, 15);
    set(&server, 12, Y, 15, rail("south_west"));
    for z in 16..=20 {
        set(&server, 12, Y, z, rail("north_south"));
    }
    let turner = spawn(&server, "minecraft:minecart", 9.5, 15.5);
    push(&server, turner, 0.4, 0.0);
    wait_reading(&mut alice, "the cart round the corner", || position(&server, turner).is_some_and(|p| (p.x - 12.5).abs() < 0.01 && p.z > 17.0));

    // The next track crosses this one, so this cart must not be in the way.
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&turner).unwrap().removed = true).unwrap();

    // An unpowered powered rail stops it; a powered one sends it off from a wall.
    set(&server, 9, Y, 18, stone);
    track(&server, 11, 14, 18);
    set(&server, 10, Y, 18, state("minecraft:powered_rail", &[("shape", "east_west")]));
    let waiting = spawn(&server, "minecraft:minecart", 11.5, 18.5);
    push(&server, waiting, -0.2, 0.0);
    wait_reading(&mut alice, "the brake", || position(&server, waiting).is_some_and(|p| p.x < 11.0) && server.handle.run(move |s| s.worlds[0].entities[&waiting].vel.x).unwrap() == 0.0);
    set(&server, 10, Y - 1, 18, blocks::default_state("minecraft:redstone_block").unwrap());
    set(&server, 10, Y, 17, stone);
    wait_reading(&mut alice, "the rail powered", || blocks::property(block(&server, 10, Y, 18), "powered") == Some("true"));
    wait_reading(&mut alice, "the cart sent off", || position(&server, waiting).is_some_and(|p| p.x > 13.0));
    server.stop();
}

#[test]
fn detector_and_activator_rails_work() {
    let server = start_quiet(|c| c.properties.gamemode = GameMode::Creative);
    let (mut alice, id) = join(&server);
    let detector = state("minecraft:detector_rail", &[("shape", "east_west")]);
    track(&server, 9, 9, 12);
    set(&server, 10, Y, 12, detector);
    let cart = spawn(&server, "minecraft:minecart", 10.5, 12.5);
    wait_reading(&mut alice, "the detector pressed", || blocks::property(block(&server, 10, Y, 12), "powered") == Some("true"));
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&cart).unwrap().removed = true).unwrap();
    wait_reading(&mut alice, "the detector released", || blocks::property(block(&server, 10, Y, 12), "powered") == Some("false"));

    // An activator rail with power throws the rider out.
    let activator = state("minecraft:activator_rail", &[("shape", "east_west")]);
    set(&server, 10, Y, 14, activator);
    let ridden = spawn(&server, "minecraft:minecart", 10.5, 14.5);
    click(&mut alice, ridden, false);
    wait_reading(&mut alice, "Alice in", || server.handle.run(move |s| s.players[&id].vehicle).unwrap() == Some(ridden));
    set(&server, 10, Y - 1, 14, blocks::default_state("minecraft:redstone_block").unwrap());
    wait_reading(&mut alice, "Alice thrown out", || server.handle.run(move |s| s.players[&id].vehicle).unwrap().is_none());

    // And it lights a TNT minecart, which blows up.
    let tnt = spawn(&server, "minecraft:tnt_minecart", 10.5, 14.5);
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&ridden).unwrap().removed = true).unwrap();
    wait_reading(&mut alice, "the TNT lit", || server.handle.run(move |s| matches!(&s.worlds[0].entities.get(&tnt).map(|e| &e.kind), Some(EntityKind::Minecart(m)) if m.fuse > 0)).unwrap());
    wait_reading(&mut alice, "the blast", || position(&server, tnt).is_none());
    wait_reading(&mut alice, "a crater", || block(&server, 10, Y - 1, 14) == blocks::AIR || block(&server, 10, Y, 14) == blocks::AIR);
    server.stop();
}

#[test]
fn walking_players_and_other_carts_push_minecarts() {
    let server = start_quiet(|c| c.properties.gamemode = GameMode::Creative);
    let (mut alice, id) = join(&server);
    track(&server, 6, 24, 9);
    let first = spawn(&server, "minecraft:minecart", 10.5, 9.5);
    server.handle.run(move |s| s.teleport(id, paper_server::server::player::Location { x: 10.0, y: Y as f64, z: 9.5, yaw: -90.0, pitch: 0.0 })).unwrap();
    wait_reading(&mut alice, "the cart pushed away", || position(&server, first).is_some_and(|p| p.x > 11.0));
    let second = spawn(&server, "minecraft:minecart", 18.5, 9.5);
    push(&server, first, 0.4, 0.0);
    wait_reading(&mut alice, "the second cart knocked on", || position(&server, second).is_some_and(|p| p.x > 19.0));
    // A moving empty cart takes a mob along.
    track(&server, 6, 16, 12);
    let pig = server.handle.run(|s| s.spawn_mob(0, "minecraft:pig", Vec3::new(10.5, Y as f64, 12.5), SpawnReason::Command).unwrap()).unwrap();
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&pig).unwrap().flags.no_ai = true).unwrap();
    let carrier = spawn(&server, "minecraft:minecart", 8.5, 12.5);
    push(&server, carrier, 0.4, 0.0);
    wait_reading(&mut alice, "the pig aboard", || server.handle.run(move |s| s.worlds[0].entities[&pig].vehicle).unwrap() == Some(carrier));
    server.stop();
}

#[test]
fn chest_and_hopper_minecarts_keep_items_and_furnace_minecarts_drive() {
    let server = start_quiet(|c| c.properties.gamemode = GameMode::Survival);
    let (mut alice, id) = join(&server);
    let diamond = item("minecraft:diamond");
    track(&server, 9, 11, 9);
    let chest_cart = spawn(&server, "minecraft:chest_minecart", 9.5, 9.5);
    server.handle.run(move |s| s.set_inventory_slot(id, 36, Slot::of(diamond, 5))).unwrap();
    click(&mut alice, chest_cart, false);
    let open: play::OpenScreen = alice.expect();
    let window = open.window_id.0;
    let content: play::ContainerSetContent = alice.find(TIMEOUT, |c: &play::ContainerSetContent| c.window_id == window).expect("window content");
    assert_eq!(content.slots.len(), 27 + 36);
    alice.send(&play::ContainerClick { window_id: window, state_id: 0, slot: 54, button: 0, mode: 1, changed_slots: Vec::new(), carried: HashedSlot(None) });
    wait_reading(&mut alice, "the diamonds in the cart", || chest(&server, chest_cart)[0] == Slot::of(diamond, 5));
    alice.send(&play::ServerboundContainerClose { window_id: VarInt(window) });

    // A hopper minecart picks up what lies on its track, and has a hopper's window.
    track(&server, 9, 11, 12);
    let hopper_cart = spawn(&server, "minecraft:hopper_minecart", 10.5, 12.5);
    let emerald = item("minecraft:emerald");
    server.handle.run(move |s| s.spawn_item(0, Vec3::new(10.5, Y as f64 + 0.1, 12.5), Slot::of(emerald, 3), Vec3::ZERO, 40)).unwrap();
    wait_reading(&mut alice, "the emeralds collected", || chest(&server, hopper_cart)[0] == Slot::of(emerald, 3));
    assert_eq!(chest(&server, hopper_cart).len(), 5);
    // A hopper below takes them out again through the rail.
    set(&server, 10, Y - 1, 12, blocks::default_state("minecraft:hopper").unwrap());
    wait_reading(&mut alice, "the emeralds in the block hopper", || server.handle.run(move |s| s.container_items(0, BlockPos::new(10, Y - 1, 12)).iter().filter_map(|s| s.0.as_ref()).map(|i| i.count).sum::<i32>()).unwrap() == 3);

    // Coal drives a furnace minecart away from whoever puts it in.
    track(&server, 9, 24, 15);
    let furnace = spawn(&server, "minecraft:furnace_minecart", 11.5, 15.5);
    server
        .handle
        .run(move |s| {
            s.teleport(id, paper_server::server::player::Location { x: 9.5, y: Y as f64, z: 15.5, yaw: -90.0, pitch: 30.0 });
            s.set_inventory_slot(id, 36, Slot::of(item("minecraft:coal"), 2));
        })
        .unwrap();
    click(&mut alice, furnace, false);
    wait_reading(&mut alice, "the furnace cart driving", || position(&server, furnace).is_some_and(|p| p.x > 14.0));
    assert_eq!(server.handle.run(move |s| s.players[&id].inventory[36].clone()).unwrap(), Slot::of(item("minecraft:coal"), 1));

    // Broken, the chest minecart drops itself and spills its chest.
    server.handle.run(move |s| s.teleport(id, paper_server::server::player::Location { x: 9.5, y: Y as f64, z: 7.0, yaw: 0.0, pitch: 30.0 })).unwrap();
    server.handle.run(move |s| s.set_inventory_slot(id, 36, Slot::of(item("minecraft:iron_sword"), 1))).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    alice.send(&play::Attack { entity_id: VarInt(chest_cart) });
    wait_reading(&mut alice, "the chest cart broken", || position(&server, chest_cart).is_none());
    let have = |what: i32| lying(&server, what) + server.handle.run(move |s| s.players[&id].inventory.iter().filter_map(|s| s.0.as_ref()).filter(|i| i.item == what).map(|i| i.count).sum::<i32>()).unwrap();
    assert_eq!(have(diamond), 5, "the diamonds spill");
    assert_eq!(have(item("minecraft:chest_minecart")), 1);
    server.stop();
}

#[test]
fn minecarts_and_their_contents_survive_a_restart() {
    let root = std::env::temp_dir().join(format!("paper-rs-minecarts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let diamond = item("minecraft:diamond");
    let server = start_quiet(|c| c.root = root.clone());
    let (mut alice, _) = join(&server);
    track(&server, 9, 16, 9);
    let ids = ["minecraft:chest_minecart", "minecraft:hopper_minecart", "minecraft:furnace_minecart"];
    let carts: Vec<i32> = ids.iter().enumerate().map(|(i, name)| spawn(&server, name, 9.5 + 2.0 * i as f64, 9.5)).collect();
    let (c, h, f) = (carts[0], carts[1], carts[2]);
    server
        .handle
        .run(move |s| {
            s.worlds[0].entities.get_mut(&c).unwrap().chest_mut().unwrap().items[26] = Slot::of(diamond, 7);
            s.worlds[0].entities.get_mut(&h).unwrap().chest_mut().unwrap().items[4] = Slot::of(diamond, 2);
            if let EntityKind::Minecart(m) = &mut s.worlds[0].entities.get_mut(&f).unwrap().kind {
                m.fuel = 20_000;
            }
        })
        .unwrap();
    wait_reading(&mut alice, "a moment", || true);
    server.stop();

    let server = start_quiet(|c| c.root = root.clone());
    let (mut alice, _) = join(&server);
    wait_reading(&mut alice, "the carts back", || ids.iter().all(|name| find(&server, name).is_some()));
    assert_eq!(chest(&server, find(&server, ids[0]).unwrap())[26], Slot::of(diamond, 7));
    assert_eq!(chest(&server, find(&server, ids[1]).unwrap())[4], Slot::of(diamond, 2));
    let f = find(&server, ids[2]).unwrap();
    let fuel = server.handle.run(move |s| match &s.worlds[0].entities[&f].kind {
        EntityKind::Minecart(m) => m.fuel,
        _ => 0,
    });
    assert!(fuel.unwrap() > 15_000);
    server.stop();
    let _ = std::fs::remove_dir_all(&root);
}
