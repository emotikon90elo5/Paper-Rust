//! The copper golem: it carries items from copper chests to chests, oxidises, is waxed and
//! scraped, and sets into a statue; what it carries is never lost or doubled.

mod common;

use common::*;
use paper_data::{blocks, items};
use paper_protocol::codec::{BlockPos, VarInt};
use paper_protocol::packets::play;
use paper_protocol::types::Slot;
use paper_server::config::{Difficulty, GameMode};
use paper_server::server::mobs::SpawnReason;
use paper_server::server::player::Location;
use paper_server::server::survival::Damage;
use paper_server::world::entity::{EntityKind, Vec3};
use paper_server::RunningServer;
use std::time::{Duration, Instant};

fn set_up(server: &RunningServer) {
    server
        .handle
        .run(|s| {
            use paper_data::game_rules::Value;
            s.set_game_rule(0, "respawn_radius", Value::Int(0));
            s.set_game_rule(0, "spawn_mobs", Value::Bool(false));
            s.set_game_rule(0, "spawn_wandering_traders", Value::Bool(false));
        })
        .unwrap();
}

fn server() -> RunningServer {
    let server = start_server(|c| {
        c.properties.gamemode = GameMode::Survival;
        c.properties.difficulty = Difficulty::Normal;
    });
    set_up(&server);
    server
}

fn join(server: &RunningServer) -> Client {
    let mut client = Client::join(server.port(), "Alice");
    client.expect::<play::PlayerPosition>();
    client.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
    client.drain(Duration::from_millis(300));
    client.clear_backlog();
    server.handle.run(|s| s.worlds[0].entities.values_mut().for_each(|e| e.removed = true)).unwrap();
    client
}

fn wait_reading(client: &mut Client, what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        client.drain(Duration::from_millis(50));
        client.clear_backlog();
    }
}

fn set(server: &RunningServer, pos: BlockPos, block: &'static str) {
    server.handle.run(move |s| s.set_block_and_update(0, pos, blocks::default_state(block).unwrap())).unwrap();
}

fn block(server: &RunningServer, pos: BlockPos) -> &'static str {
    server.handle.run(move |s| blocks::block_of_state(s.worlds[0].block_at(pos.x, pos.y, pos.z).unwrap()).name).unwrap()
}

fn item(name: &str) -> i32 {
    items::id(name).unwrap() as i32
}

fn fill(server: &RunningServer, pos: BlockPos, stacks: Vec<(usize, Slot)>) {
    server
        .handle
        .run(move |s| {
            let mut slots = s.container_items(0, pos);
            for (i, stack) in stacks {
                slots[i] = stack;
            }
            s.set_container_items(0, pos, &slots);
        })
        .unwrap();
}

/// How many of an item a container holds.
fn count(server: &RunningServer, pos: BlockPos, name: &'static str) -> i32 {
    let id = item(name);
    server.handle.run(move |s| s.container_items(0, pos).iter().filter_map(|s| s.0.as_ref()).filter(|s| s.item == id).map(|s| s.count).sum()).unwrap()
}

fn golem(server: &RunningServer, at: Vec3) -> i32 {
    server.handle.run(move |s| s.spawn_mob(0, "minecraft:copper_golem", at, SpawnReason::Command).unwrap()).unwrap()
}

fn held(server: &RunningServer, id: i32) -> Option<(i32, i32)> {
    server.handle.run(move |s| s.worlds[0].entities.get(&id).and_then(|e| e.mob()).and_then(|m| m.equipment[0].0.as_ref().map(|s| (s.item, s.count)))).unwrap()
}

/// All of an item lying about.
fn lying(server: &RunningServer, name: &'static str) -> i32 {
    let id = item(name);
    server
        .handle
        .run(move |s| {
            s.worlds[0].entities.values().filter_map(|e| match &e.kind {
                EntityKind::Item { stack, .. } if !e.removed => stack.0.as_ref().filter(|s| s.item == id).map(|s| s.count),
                _ => None,
            }).sum()
        })
        .unwrap()
}

fn hold(server: &RunningServer, id: i32, stack: Slot) {
    server.handle.run(move |s| s.set_inventory_slot(id, 36, stack)).unwrap();
}

fn move_player(server: &RunningServer, id: i32, x: f64, z: f64) {
    server.handle.run(move |s| s.teleport(id, Location { x, y: -60.0, z, yaw: 0.0, pitch: 0.0 })).unwrap();
}

#[test]
fn a_copper_golem_carries_from_copper_chests_to_chests() {
    let server = server();
    let mut alice = join(&server);
    let source = BlockPos::new(3, -60, 6);
    let other = BlockPos::new(8, -60, 6);
    let full = BlockPos::new(3, -60, 10);
    let goal = BlockPos::new(8, -60, 10);
    set(&server, source, "minecraft:copper_chest");
    set(&server, full, "minecraft:chest");
    set(&server, goal, "minecraft:chest");
    set(&server, other, "minecraft:barrel");
    fill(&server, source, vec![(0, Slot::of(item("minecraft:stone"), 40))]);
    // A chest of other things is left alone, and so is a barrel.
    fill(&server, full, vec![(0, Slot::of(item("minecraft:dirt"), 1))]);
    let id = golem(&server, Vec3::new(5.5, -60.0, 8.5));
    wait_reading(&mut alice, "it to take sixteen", || held(&server, id) == Some((item("minecraft:stone"), 16)));
    assert_eq!(count(&server, source, "minecraft:stone"), 24);
    wait_reading(&mut alice, "all of it moved", || count(&server, goal, "minecraft:stone") == 40);
    assert_eq!(count(&server, source, "minecraft:stone"), 0);
    assert_eq!(held(&server, id), None);
    assert_eq!(count(&server, full, "minecraft:stone"), 0);
    assert_eq!(count(&server, other, "minecraft:stone"), 0);
    server.stop();
}

#[test]
fn what_a_copper_golem_holds_is_saved_and_dropped_never_lost_or_doubled() {
    let root = std::env::temp_dir().join(format!("paper-rs-copper-golem-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let start = || {
        let root = root.clone();
        let server = start_server(move |c| {
            c.root = root;
            c.properties.gamemode = GameMode::Creative;
        });
        set_up(&server);
        server
    };
    let server_ = start();
    let _alice = join(&server_);
    let id = golem(&server_, Vec3::new(5.5, -60.0, 8.5));
    let diamond = item("minecraft:diamond");
    server_.handle.run(move |s| s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().equipment[0] = Slot::of(diamond, 7)).unwrap();
    server_.stop();

    let server = start();
    let mut alice = join_keeping(&server);
    let mut found = None;
    wait_reading(&mut alice, "the golem back", || {
        found = server.handle.run(|s| s.worlds[0].entities.values().find(|e| e.info.name == "minecraft:copper_golem").map(|e| e.id)).unwrap();
        found.is_some()
    });
    let id = found.unwrap();
    assert_eq!(held(&server, id), Some((diamond, 7)));
    assert_eq!(lying(&server, "minecraft:diamond"), 0);
    // Without mob drops it still lets go of what it carries.
    server
        .handle
        .run(move |s| {
            s.set_game_rule(0, "mob_drops", paper_data::game_rules::Value::Bool(false));
            s.hurt_entity(0, id, Damage::new("minecraft:generic_kill"), 1000.0);
        })
        .unwrap();
    assert_eq!(lying(&server, "minecraft:diamond"), 7);
    assert_eq!(held(&server, id), None);
    server.stop();
}

/// Joins without clearing the world's entities.
fn join_keeping(server: &RunningServer) -> Client {
    let mut client = Client::join(server.port(), "Alice");
    client.expect::<play::PlayerPosition>();
    client.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
    client
}

#[test]
fn copper_golems_are_waxed_scraped_and_set_into_statues() {
    let server = server();
    let mut alice = join(&server);
    let player = alice.entity_id;
    move_player(&server, player, 5.5, 6.5);
    let id = golem(&server, Vec3::new(5.5, -60.0, 8.5));
    let weather = |server: &RunningServer| server.handle.run(move |s| s.worlds[0].entities[&id].mob().map(|m| (m.variant, m.copper.as_ref().unwrap().next_weathering)).unwrap()).unwrap();
    let click = |alice: &mut Client| {
        // It strolls about: back within reach first.
        server
            .handle
            .run(move |s| {
                s.worlds[0].entities.get_mut(&id).unwrap().pos = Vec3::new(5.5, -60.0, 8.5);
                s.worlds[0].reindex_entity(id);
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        alice.send(&play::Interact { entity_id: VarInt(id), hand: VarInt(0), target: paper_protocol::types::LpVec3(0.0, 0.5, 0.0), sneaking: false });
    };
    // A stage is due: it oxidises.
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().copper.as_mut().unwrap().next_weathering = 0).unwrap();
    wait_reading(&mut alice, "a stage", || weather(&server).0 == 1);
    // Honeycomb waxes it, an axe takes the wax off and then a stage.
    hold(&server, player, Slot::of(item("minecraft:honeycomb"), 2));
    click(&mut alice);
    wait_reading(&mut alice, "the wax", || weather(&server).1 == -2);
    hold(&server, player, Slot::of(item("minecraft:iron_axe"), 1));
    click(&mut alice);
    wait_reading(&mut alice, "the wax off", || weather(&server).1 != -2);
    assert_eq!(weather(&server).0, 1);
    click(&mut alice);
    wait_reading(&mut alice, "scraped", || weather(&server).0 == 0);
    // An empty hand takes what it carries.
    let diamond = item("minecraft:diamond");
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().equipment[0] = Slot::of(diamond, 3)).unwrap();
    hold(&server, player, Slot::EMPTY);
    click(&mut alice);
    wait_reading(&mut alice, "the diamonds", || held(&server, id).is_none());

    // Fully oxidised, it sets into a statue, and what it held falls.
    server
        .handle
        .run(move |s| {
            let e = s.worlds[0].entities.get_mut(&id).unwrap();
            let m = e.mob_mut().unwrap();
            m.variant = 3;
            m.equipment[0] = Slot::of(diamond, 2);
            m.copper.as_mut().unwrap().next_weathering = 0;
            m.copper.as_mut().unwrap().cooldown = 100_000;
        })
        .unwrap();
    let before: i32 = server.handle.run(move |s| s.players[&player].inventory.iter().filter_map(|s| s.0.as_ref()).filter(|s| s.item == diamond).map(|s| s.count).sum::<i32>()).unwrap() + lying(&server, "minecraft:diamond");
    let mut at = None;
    wait_reading(&mut alice, "the statue", || {
        at = (-20..21).flat_map(|dx| (-20..21).map(move |dz| BlockPos::new(5 + dx, -60, 8 + dz))).find(|p| block(&server, *p) == "minecraft:oxidized_copper_golem_statue");
        at.is_some()
    });
    let after: i32 = server.handle.run(move |s| s.players[&player].inventory.iter().filter_map(|s| s.0.as_ref()).filter(|s| s.item == diamond).map(|s| s.count).sum::<i32>()).unwrap() + lying(&server, "minecraft:diamond");
    assert_eq!(after, before + 2);

    // An axe scrapes the statue clean, stage by stage, and then wakes it.
    let at = at.unwrap();
    move_player(&server, player, at.x as f64 + 0.5, at.z as f64 - 1.5);
    hold(&server, player, Slot::of(item("minecraft:iron_axe"), 1));
    for (n, stage) in ["minecraft:weathered_copper_golem_statue", "minecraft:exposed_copper_golem_statue", "minecraft:copper_golem_statue", "minecraft:air"].into_iter().enumerate() {
        alice.send(&play::UseItemOn { hand: VarInt(0), pos: at, face: VarInt(1), cursor_x: 0.5, cursor_y: 0.5, cursor_z: 0.5, inside_block: false, world_border_hit: false, sequence: VarInt(n as i32 + 1) });
        wait_reading(&mut alice, stage, || block(&server, at) == stage);
    }
    let back = server.handle.run(|s| s.worlds[0].entities.values().filter(|e| e.info.name == "minecraft:copper_golem" && !e.removed).count()).unwrap();
    assert_eq!(back, 1);
    server.stop();
}

#[test]
fn a_broken_copper_chest_gives_back_what_it_held() {
    let server = server();
    let _alice = join(&server);
    let at = BlockPos::new(4, -60, 4);
    set(&server, at, "minecraft:copper_chest");
    fill(&server, at, vec![(0, Slot::of(item("minecraft:diamond"), 7)), (26, Slot::of(item("minecraft:diamond"), 3))]);
    set(&server, at, "minecraft:air");
    assert_eq!(lying(&server, "minecraft:diamond"), 10);
    server.stop();
}
