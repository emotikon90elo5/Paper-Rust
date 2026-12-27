//! Golems built from blocks: a pumpkin on two snow blocks, or on a T of iron blocks, in any
//! orientation, placed by anyone (a dispenser too).

mod common;

use common::*;
use paper_data::blocks;
use paper_protocol::codec::BlockPos;
use paper_protocol::packets::play;
use paper_protocol::types::Slot;
use std::time::{Duration, Instant};

fn set(server: &paper_server::RunningServer, pos: BlockPos, block: &'static str) {
    let state = blocks::default_state(block).unwrap();
    server.handle.run(move |s| s.set_block_and_update(0, pos, state)).unwrap();
}

fn block(server: &paper_server::RunningServer, pos: BlockPos) -> &'static str {
    server.handle.run(move |s| blocks::block_of_state(s.worlds[0].block_at(pos.x, pos.y, pos.z).unwrap()).name).unwrap()
}

/// Waits for a mob of the kind near a block, and answers where it stands.
fn wait_for(server: &paper_server::RunningServer, kind: &'static str, near: BlockPos) -> (f64, f64, f64) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let found = server
            .handle
            .run(move |s| s.worlds[0].entities.values().find(|e| e.info.name == kind && (e.pos.x - near.x as f64 - 0.5).abs() < 1.5 && (e.pos.z - near.z as f64 - 0.5).abs() < 1.5).map(|e| (e.pos.x, e.pos.y, e.pos.z)))
            .unwrap();
        if let Some(at) = found {
            return at;
        }
        assert!(Instant::now() < deadline, "no {kind} near {near:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A player near the spawn, so the chunks there are loaded (and stay so).
fn join(server: &paper_server::RunningServer) -> Client {
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    for x in [0, 1] {
        alice.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == x && c.z == 0).expect("the chunks near the spawn");
    }
    alice
}

fn count(server: &paper_server::RunningServer, kind: &'static str) -> usize {
    server.handle.run(move |s| s.worlds[0].entities.values().filter(|e| e.info.name == kind && !e.removed).count()).unwrap()
}

#[test]
fn pumpkins_on_snow_or_iron_make_golems() {
    let server = start_server(|_| {});
    let _alice = join(&server);
    // A snow golem: the blocks turn into it.
    set(&server, BlockPos::new(10, -60, 8), "minecraft:snow_block");
    set(&server, BlockPos::new(10, -59, 8), "minecraft:snow_block");
    set(&server, BlockPos::new(10, -58, 8), "minecraft:carved_pumpkin");
    let (_, y, _) = wait_for(&server, "minecraft:snow_golem", BlockPos::new(10, -60, 8));
    assert!((y + 59.95).abs() < 0.1, "standing where the lowest block was: {y}");
    // (Where it stands, it may already have left some snow.)
    assert!(matches!(block(&server, BlockPos::new(10, -60, 8)), "minecraft:air" | "minecraft:snow"));
    for y in -59..=-58 {
        assert_eq!(block(&server, BlockPos::new(10, y, 8)), "minecraft:air");
    }

    // An iron golem from a T along the z axis, finished with a jack o'lantern.
    for at in [(14, -60, 8), (14, -59, 7), (14, -59, 8), (14, -59, 9)] {
        set(&server, BlockPos::new(at.0, at.1, at.2), "minecraft:iron_block");
    }
    set(&server, BlockPos::new(14, -58, 8), "minecraft:jack_o_lantern");
    wait_for(&server, "minecraft:iron_golem", BlockPos::new(14, -60, 8));
    assert_eq!(block(&server, BlockPos::new(14, -59, 7)), "minecraft:air", "its arm is gone");

    // Lying on its side works too: a snow golem along the x axis, head first.
    set(&server, BlockPos::new(19, -60, 12), "minecraft:snow_block");
    set(&server, BlockPos::new(20, -60, 12), "minecraft:snow_block");
    set(&server, BlockPos::new(18, -60, 12), "minecraft:carved_pumpkin");
    wait_for(&server, "minecraft:snow_golem", BlockPos::new(20, -60, 12));

    // Something beside the leg spoils an iron golem.
    for at in [(24, -60, 8), (24, -59, 7), (24, -59, 8), (24, -59, 9), (24, -60, 9)] {
        set(&server, BlockPos::new(at.0, at.1, at.2), "minecraft:iron_block");
    }
    let before = count(&server, "minecraft:iron_golem");
    set(&server, BlockPos::new(24, -58, 8), "minecraft:carved_pumpkin");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(count(&server, "minecraft:iron_golem"), before);
    assert_eq!(block(&server, BlockPos::new(24, -59, 8)), "minecraft:iron_block");
    server.stop();
}

#[test]
fn dispensers_finish_golems() {
    let server = start_server(|_| {});
    let _alice = join(&server);
    // Snow blocks under a dispenser facing down, three blocks up.
    set(&server, BlockPos::new(10, -60, 2), "minecraft:snow_block");
    set(&server, BlockPos::new(10, -59, 2), "minecraft:snow_block");
    let dispenser = BlockPos::new(10, -57, 2);
    let state = blocks::with_property(blocks::default_state("minecraft:dispenser").unwrap(), "facing", "down").unwrap();
    let pumpkin = paper_data::items::id("minecraft:carved_pumpkin").unwrap() as i32;
    server
        .handle
        .run(move |s| {
            s.set_block_and_update(0, dispenser, state);
            let mut slots = s.container_items(0, dispenser);
            slots[0] = Slot::of(pumpkin, 1);
            s.set_container_items(0, dispenser, &slots);
        })
        .unwrap();
    set(&server, BlockPos::new(10, -56, 2), "minecraft:redstone_block");
    wait_for(&server, "minecraft:snow_golem", BlockPos::new(10, -60, 2));
    let left = server.handle.run(move |s| s.container_items(0, dispenser)[0].clone()).unwrap();
    assert!(left.is_empty(), "the pumpkin was used");
    server.stop();
}

#[test]
fn snow_golems_leave_snow_melt_in_rain_and_throw_snowballs() {
    use paper_server::server::mobs::SpawnReason;
    use paper_server::world::entity::Vec3;
    let server = start_server(|c| c.properties.difficulty = paper_server::config::Difficulty::Normal);
    let _alice = join(&server);
    // Where it stands it leaves snow (with mob griefing), however the snow golem came to be.
    let golem = server.handle.run(|s| s.spawn_mob(0, "minecraft:snow_golem", Vec3::new(12.5, -60.0, 14.5), SpawnReason::Command).unwrap()).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while block(&server, BlockPos::new(12, -60, 14)) != "minecraft:snow" {
        assert!(Instant::now() < deadline, "no snow under the golem");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Without mob griefing, none.
    server
        .handle
        .run(move |s| {
            s.set_game_rule(0, "mob_griefing", paper_data::game_rules::Value::Bool(false));
            let e = s.worlds[0].entities.get_mut(&golem).unwrap();
            e.pos = Vec3::new(16.5, -60.0, 14.5);
            e.mob_mut().unwrap().brain.idle_ticks = 1_000_000;
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(block(&server, BlockPos::new(16, -60, 14)), "minecraft:air");

    // A monster in sight gets snowballs thrown at it.
    let zombie = server
        .handle
        .run(|s| {
            let zombie = s.spawn_mob(0, "minecraft:zombie", Vec3::new(22.5, -60.0, 14.5), SpawnReason::Command).unwrap();
            let e = s.worlds[0].entities.get_mut(&zombie).unwrap();
            e.flags.no_ai = true;
            zombie
        })
        .unwrap();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let thrown = server
            .handle
            .run(move |s| {
                s.worlds[0].entities.values().any(|e| e.info.name == "minecraft:snowball" && matches!(e.kind, paper_server::world::entity::EntityKind::Thrown { owner: Some(o), .. } if o == golem))
                    || s.worlds[0].entities.get(&golem).and_then(|e| e.mob()).is_some_and(|m| m.brain.target == Some(zombie) && m.brain.attack_cooldown > 0)
            })
            .unwrap();
        if thrown {
            break;
        }
        assert!(Instant::now() < deadline, "no snowball at the zombie");
        std::thread::sleep(Duration::from_millis(20));
    }

    // Rain hurts it.
    let health = server.handle.run(move |s| s.worlds[0].entities[&golem].mob().unwrap().living.health).unwrap();
    server.handle.console_command("weather rain");
    let deadline = Instant::now() + TIMEOUT;
    while server.handle.run(move |s| s.worlds[0].entities.get(&golem).and_then(|e| e.mob()).map_or(0.0, |m| m.living.health)).unwrap() >= health {
        assert!(Instant::now() < deadline, "the rain does not hurt the golem");
        std::thread::sleep(Duration::from_millis(50));
    }
    server.stop();
}

/// A wither's blocks without its skulls: the T of soul sand and soul soil at `foot`, the
/// skulls' places two blocks above it, the arms reaching along `side`.
fn soul_t(server: &paper_server::RunningServer, foot: BlockPos, up: (i32, i32, i32), side: (i32, i32, i32)) -> [BlockPos; 3] {
    let at = |u: i32, s: i32| BlockPos::new(foot.x + up.0 * u + side.0 * s, foot.y + up.1 * u + side.1 * s, foot.z + up.2 * u + side.2 * s);
    set(server, at(0, 0), "minecraft:soul_sand");
    set(server, at(1, 0), "minecraft:soul_soil");
    set(server, at(1, -1), "minecraft:soul_sand");
    set(server, at(1, 1), "minecraft:soul_sand");
    [at(2, -1), at(2, 0), at(2, 1)]
}

fn withers(server: &paper_server::RunningServer) -> Vec<(f64, f64, f64, i32, f32, i32)> {
    server.handle.run(|s| s.worlds[0].entities.iter().filter(|(_, e)| e.info.name == "minecraft:wither" && !e.removed).map(|(id, e)| (e.pos.x, e.pos.y, e.pos.z, e.mob().map_or(0, |m| m.spawn_charge), e.mob().map_or(0.0, |m| m.living.health), *id)).collect()).unwrap()
}

fn give(server: &paper_server::RunningServer, stack: Slot) {
    server
        .handle
        .run(move |s| {
            let id = *s.players.keys().next().unwrap();
            let held = 36 + s.players[&id].held_slot as usize;
            s.set_inventory_slot(id, held, stack);
        })
        .unwrap();
}

#[test]
fn skulls_on_soul_blocks_make_a_wither() {
    let server = start_server(|c| {
        c.properties.difficulty = paper_server::config::Difficulty::Easy;
        c.properties.gamemode = paper_server::config::GameMode::Creative;
    });
    server.handle.run(|s| s.set_game_rule(0, "spawn_mobs", paper_data::game_rules::Value::Bool(false))).unwrap();
    let mut alice = join(&server);
    // The player places the last skull, clicking on top of the block below it.
    let foot = BlockPos::new(10, -60, 8);
    let skulls = soul_t(&server, foot, (0, 1, 0), (0, 0, 1));
    set(&server, skulls[0], "minecraft:wither_skeleton_skull");
    set(&server, skulls[1], "minecraft:wither_skeleton_skull");
    assert!(withers(&server).is_empty());
    alice.move_to(8.5, -60.0, 8.5);
    give(&server, Slot::of(paper_data::items::id("minecraft:wither_skeleton_skull").unwrap() as i32, 1));
    let below = BlockPos::new(skulls[2].x, skulls[2].y - 1, skulls[2].z);
    alice.send(&play::UseItemOn { hand: paper_protocol::codec::VarInt(0), pos: below, face: paper_protocol::codec::VarInt(1), cursor_x: 0.5, cursor_y: 1.0, cursor_z: 0.5, inside_block: false, world_border_hit: false, sequence: paper_protocol::codec::VarInt(1) });
    wait_for(&server, "minecraft:wither", foot);
    for p in skulls.into_iter().chain([foot, below]) {
        assert_eq!(block(&server, p), "minecraft:air", "{p:?}");
    }
    // It charges up: a third of its health at first, healing, and no harm reaches it.
    let (_, y, _, charge, health, id) = withers(&server)[0];
    assert!((y + 59.45).abs() < 0.01, "{y}");
    assert!(charge > 100 && health < 200.0, "{charge} {health}");
    let hurt = server.handle.run(move |s| s.hurt_entity(0, id, paper_server::server::survival::Damage::new("minecraft:generic"), 50.0)).unwrap();
    assert!(!hurt);
    // At the end it blows up, breaking the blocks around.
    set(&server, BlockPos::new(12, -59, 8), "minecraft:dirt");
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().spawn_charge = 3).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while block(&server, BlockPos::new(12, -59, 8)) != "minecraft:air" {
        assert!(Instant::now() < deadline, "no blast");
        std::thread::sleep(Duration::from_millis(50));
    }
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&id).unwrap().removed = true).unwrap();

    // Any orientation counts: upside down, and lying flat.
    for (foot, up, side) in [(BlockPos::new(24, -55, 8), (0, -1, 0), (1, 0, 0)), (BlockPos::new(20, -58, 14), (1, 0, 0), (0, 0, 1))] {
        let skulls = soul_t(&server, foot, up, side);
        for p in skulls {
            set(&server, p, "minecraft:wither_skeleton_skull");
        }
        // (Set as blocks, nothing happens until one is placed by someone.)
        let id = skulls[1];
        server.handle.run(move |s| s.set_block_and_update(0, id, blocks::AIR)).unwrap();
        give(&server, Slot::of(paper_data::items::id("minecraft:wither_skeleton_skull").unwrap() as i32, 1));
        // (In two steps: the first place is further away than a player may move at once.)
        alice.move_to(16.0, -60.0, 10.0);
        alice.move_to(id.x as f64 - 1.5, -60.0, id.z as f64 + 0.5);
        let against = BlockPos::new(id.x - up.0, id.y - up.1, id.z - up.2);
        let face = match up {
            (0, -1, 0) => 0,
            _ => 5,
        };
        alice.send(&play::UseItemOn { hand: paper_protocol::codec::VarInt(0), pos: against, face: paper_protocol::codec::VarInt(face), cursor_x: 0.5, cursor_y: 0.5, cursor_z: 0.5, inside_block: false, world_border_hit: false, sequence: paper_protocol::codec::VarInt(2) });
        wait_for(&server, "minecraft:wither", foot);
        assert_eq!(block(&server, foot), "minecraft:air");
        server.handle.run(|s| s.worlds[0].entities.values_mut().filter(|e| e.info.name == "minecraft:wither").for_each(|e| e.removed = true)).unwrap();
    }
    server.stop();
}

#[test]
fn dispensers_place_the_skulls_of_a_wither() {
    let server = start_server(|c| c.properties.difficulty = paper_server::config::Difficulty::Easy);
    server.handle.run(|s| s.set_game_rule(0, "spawn_mobs", paper_data::game_rules::Value::Bool(false))).unwrap();
    let _alice = join(&server);
    let foot = BlockPos::new(10, -60, 3);
    let skulls = soul_t(&server, foot, (0, 1, 0), (1, 0, 0));
    set(&server, skulls[0], "minecraft:wither_skeleton_skull");
    set(&server, skulls[2], "minecraft:wither_skeleton_skull");
    // A dispenser beside the middle place, facing it.
    let dispenser = BlockPos::new(10, -58, 2);
    let state = blocks::with_property(blocks::default_state("minecraft:dispenser").unwrap(), "facing", "south").unwrap();
    let skull = paper_data::items::id("minecraft:wither_skeleton_skull").unwrap() as i32;
    server
        .handle
        .run(move |s| {
            s.set_block_and_update(0, dispenser, state);
            let mut slots = s.container_items(0, dispenser);
            slots[0] = Slot::of(skull, 2);
            s.set_container_items(0, dispenser, &slots);
        })
        .unwrap();
    set(&server, BlockPos::new(10, -57, 2), "minecraft:redstone_block");
    wait_for(&server, "minecraft:wither", foot);
    assert_eq!(block(&server, skulls[1]), "minecraft:air");
    let left = server.handle.run(move |s| s.container_items(0, dispenser)[0].clone()).unwrap();
    assert_eq!(left, Slot::of(skull, 1), "one skull used");
    server.stop();
}

#[test]
fn pumpkins_on_copper_make_copper_golems() {
    let server = start_server(|_| {});
    let _alice = join(&server);
    for (x, copper, chest, age) in [(10, "minecraft:copper_block", "minecraft:copper_chest", 0), (14, "minecraft:exposed_copper", "minecraft:exposed_copper_chest", 1), (18, "minecraft:waxed_oxidized_copper", "minecraft:waxed_oxidized_copper_chest", 3)] {
        let body = BlockPos::new(x, -60, 8);
        set(&server, body, copper);
        let pumpkin = blocks::with_property(blocks::default_state("minecraft:carved_pumpkin").unwrap(), "facing", "east").unwrap();
        server.handle.run(move |s| s.set_block_and_update(0, BlockPos::new(x, -59, 8), pumpkin)).unwrap();
        wait_for(&server, "minecraft:copper_golem", body);
        assert_eq!(block(&server, body), chest);
        assert_eq!(block(&server, BlockPos::new(x, -59, 8)), "minecraft:air");
        let (facing, state) = server
            .handle
            .run(move |s| {
                let chest = s.worlds[0].block_at(body.x, body.y, body.z).unwrap();
                let golem = s.worlds[0].entities.values().find(|e| e.info.name == "minecraft:copper_golem" && (e.pos.x - x as f64 - 0.5).abs() < 1.5).unwrap();
                (blocks::property(chest, "facing"), golem.mob().unwrap().variant)
            })
            .unwrap();
        assert_eq!((facing, state), (Some("east"), age));
    }
    server.stop();
}
