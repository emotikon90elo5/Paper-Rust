//! Furnaces, spawners, brewing stands and hoppers have a turn every tick, found through an
//! index each chunk keeps (`world::block_entities`). Whatever changes such blocks - the
//! server, commands, plugins, loading and unloading chunks - the index has to say what a look
//! through all block entities would.

mod common;

use common::*;
use paper_bridge::{bmap, Value};
use paper_data::{blocks, items};
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::BlockPos;
use paper_protocol::types::Slot;
use paper_server::plugins::api;
use paper_server::server::commands::CommandSource;
use paper_server::server::Server;
use paper_server::world::block_entities::Ticking;
use paper_server::world::chunk::ChunkPos;
use std::time::{Duration, Instant};

const KINDS: [(Ticking, &[&str]); 4] = [
    (Ticking::Furnace, &["minecraft:furnace", "minecraft:smoker", "minecraft:blast_furnace"]),
    (Ticking::Spawner, &["minecraft:mob_spawner"]),
    (Ticking::BrewingStand, &["minecraft:brewing_stand"]),
    (Ticking::Hopper, &["minecraft:hopper"]),
];

/// How many of each kind there are; checks that the index gives what a look through every
/// block entity does, in the same order.
fn ticking(s: &mut Server) -> [usize; 4] {
    KINDS.map(|(kind, ids)| {
        let mut looked_up = Vec::new();
        for (pos, chunk) in &s.worlds[0].chunks {
            for ((y, z, x), nbt) in &chunk.block_entities {
                if nbt.string("id").is_some_and(|id| ids.contains(&id)) {
                    looked_up.push(BlockPos::new(pos.x * 16 + *x as i32, *y, pos.z * 16 + *z as i32));
                }
            }
        }
        assert_eq!(s.worlds[0].ticking_block_entities(kind, false), looked_up, "{kind:?}");
        looked_up.len()
    })
}

fn state(name: &str) -> u32 {
    blocks::default_state(name).unwrap()
}

fn item(name: &str) -> i32 {
    items::id(name).unwrap() as i32
}

fn wait_for(server: &paper_server::RunningServer, what: &str, f: impl Fn(&mut Server) -> bool + Send + Copy + 'static) {
    let deadline = Instant::now() + TIMEOUT;
    while server.handle.run(f) != Some(true) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn blocks_placed_replaced_and_broken_are_found() {
    let server = start_server(|_| {});
    server
        .handle
        .run(|s| {
            assert!(s.load_chunk_now(0, ChunkPos::new(0, 0)) && s.load_chunk_now(0, ChunkPos::new(1, 0)));
            assert_eq!(ticking(s), [0; 4]);
            // Placed, in two chunks and not in the order of their positions.
            for (name, x) in [("furnace", 17), ("smoker", 5), ("blast_furnace", 3), ("spawner", 6), ("brewing_stand", 7), ("hopper", 9), ("hopper", 8), ("hopper", 18), ("chest", 10)] {
                assert!(s.set_block_and_update(0, BlockPos::new(x, -50, 4), state(&format!("minecraft:{name}"))));
            }
            assert_eq!(ticking(s), [3, 1, 1, 3]);
            // Another state of the same block, another block of the same kind, of another kind,
            // one that never ticks, one without a block entity.
            let set = |s: &mut Server, x: i32, state: u32| assert!(s.set_block_and_update(0, BlockPos::new(x, -50, 4), state));
            set(s, 17, blocks::with_property(state("minecraft:furnace"), "lit", "true").unwrap());
            assert_eq!(ticking(s), [3, 1, 1, 3]);
            set(s, 5, state("minecraft:furnace"));
            assert_eq!(ticking(s), [3, 1, 1, 3]);
            set(s, 3, state("minecraft:hopper"));
            assert_eq!(ticking(s), [2, 1, 1, 4]);
            set(s, 9, state("minecraft:chest"));
            set(s, 6, state("minecraft:stone"));
            assert_eq!(ticking(s), [2, 0, 1, 3]);
            // Broken, and placed again between two looks.
            set(s, 7, state("minecraft:air"));
            set(s, 8, state("minecraft:air"));
            set(s, 8, state("minecraft:hopper"));
            assert_eq!(ticking(s), [2, 0, 0, 3]);
            // The whole build gone.
            for x in 0..20 {
                s.set_block_and_update(0, BlockPos::new(x, -50, 4), state("minecraft:air"));
            }
            assert_eq!(ticking(s), [0; 4]);
        })
        .unwrap();
    server.stop();
}

#[test]
fn blocks_changed_by_commands_and_plugins_are_found() {
    let server = start_server(|_| {});
    server
        .handle
        .run(|s| {
            assert!(s.load_chunk_now(0, ChunkPos::new(0, 0)));
            let command = |s: &mut Server, line: &str| s.dispatch_command(&CommandSource::Console, line);
            command(s, "setblock 1 -50 1 minecraft:hopper");
            command(s, "setblock 2 -50 1 minecraft:furnace");
            assert_eq!(ticking(s), [1, 0, 0, 1]);
            command(s, "setblock 1 -50 1 minecraft:brewing_stand");
            command(s, "setblock 2 -50 1 minecraft:air");
            assert_eq!(ticking(s), [0, 0, 1, 0]);

            // Plugins set blocks...
            let set_block = |s: &mut Server, x: i32, block: &str, physics: bool| api::handle(s, "world.set_block", &bmap! { "x" => x, "y" => -50, "z" => 3, "state" => block, "physics" => physics }).unwrap();
            set_block(s, 1, "minecraft:furnace", true);
            set_block(s, 2, "minecraft:hopper", false);
            set_block(s, 3, "minecraft:chest", true);
            assert_eq!(ticking(s), [1, 0, 1, 1]);
            // ...many at once (WorldEdit)...
            let edits: Vec<u8> = [(4, "minecraft:hopper"), (5, "minecraft:spawner"), (1, "minecraft:stone")]
                .iter()
                .flat_map(|(x, block)| [0, *x, -50, 3, state(block) as i32, 0, 0])
                .flat_map(i32::to_le_bytes)
                .collect();
            api::handle(s, "world.edit_batch", &bmap! { "edits" => Value::Bytes(edits) }).unwrap();
            assert_eq!(ticking(s), [0, 1, 1, 2]);
            // ...and a block entity's whole data, its kind included.
            let set_data = |s: &mut Server, x: i32, nbt: Compound| {
                let mut bytes = Vec::new();
                paper_nbt::write_named(&mut bytes, "", &nbt);
                assert_eq!(api::handle(s, "world.set_block_entity", &bmap! { "x" => x, "y" => -50, "z" => 3, "nbt" => Value::Bytes(bytes) }).unwrap(), Value::Bool(true));
            };
            set_data(s, 2, Compound::new().with("TransferCooldown", Tag::Int(5)));
            assert_eq!(ticking(s), [0, 1, 1, 2]);
            set_data(s, 3, Compound::new().with("id", Tag::String("minecraft:smoker".into())));
            assert_eq!(ticking(s), [1, 1, 1, 2]);
            set_data(s, 3, Compound::new().with("id", Tag::String("minecraft:chest".into())));
            assert_eq!(ticking(s), [0, 1, 1, 2]);

            // Data changed in place, where it lies.
            let chunk = s.worlds[0].chunks.get_mut(&ChunkPos::new(0, 0)).unwrap();
            chunk.block_entities.get_mut(&(-50, 3, 3)).unwrap().insert("id", Tag::String("minecraft:brewing_stand".into()));
            assert_eq!(ticking(s), [0, 1, 2, 2]);
        })
        .unwrap();
    server.stop();
}

#[test]
fn blocks_are_found_again_after_unloading_and_a_restart() {
    let root = std::env::temp_dir().join(format!("paper-rs-ticking-blocks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (hopper, chest, furnace) = (BlockPos::new(165, -50, 165), BlockPos::new(165, -51, 165), BlockPos::new(166, -50, 165));
    let far = ChunkPos::of_block(165, 165);

    let server = start_server(|c| c.root = root.clone());
    server
        .handle
        .run(move |s| {
            assert!(s.load_chunk_now(0, far));
            for (pos, block) in [(chest, "chest"), (hopper, "hopper"), (furnace, "furnace"), (BlockPos::new(167, -50, 165), "spawner"), (BlockPos::new(168, -50, 165), "brewing_stand")] {
                assert!(s.set_block_and_update(0, pos, state(&format!("minecraft:{block}"))));
            }
            s.set_container_items(0, hopper, &[Slot::of(item("minecraft:diamond"), 64), Slot::EMPTY, Slot::EMPTY, Slot::EMPTY, Slot::EMPTY]);
            s.set_container_items(0, furnace, &[Slot::of(item("minecraft:raw_iron"), 9), Slot::of(item("minecraft:coal"), 9), Slot::EMPTY]);
            assert_eq!(ticking(s), [1, 1, 1, 1]);
            // Unloaded: none left. Loaded from the disk: all there.
            s.worlds[0].unload_unused();
            assert!(!s.worlds[0].chunks.contains_key(&far));
            assert_eq!(ticking(s), [0; 4]);
            assert!(s.load_chunk_now(0, far));
            assert_eq!(ticking(s), [1, 1, 1, 1]);
            // Saving leaves them as they are.
            s.save_all(false);
            assert_eq!(ticking(s), [1, 1, 1, 1]);
        })
        .unwrap();
    server.stop();

    let server = start_server(|c| c.root = root.clone());
    let before = server
        .handle
        .run(move |s| {
            assert!(s.load_chunk_now(0, far));
            s.worlds[0].add_ticket(far);
            assert_eq!(ticking(s), [1, 1, 1, 1]);
            s.container_items(0, hopper)[0].0.as_ref().map_or(0, |i| i.count)
        })
        .unwrap();
    // They do their work again: the hopper empties into the chest, the furnace burns.
    wait_for(&server, "the hopper", move |s| s.container_items(0, hopper)[0].0.as_ref().map_or(0, |i| i.count) < before);
    if paper_server::vanilla::test_jar().is_some() {
        wait_for(&server, "the furnace", move |s| blocks::property(s.worlds[0].block_at(furnace.x, furnace.y, furnace.z).unwrap(), "lit") == Some("true"));
    }
    server.handle.run(|s| assert_eq!(ticking(s), [1, 1, 1, 1])).unwrap();
    server.stop();
    let _ = std::fs::remove_dir_all(&root);
}
