//! What a block item holds (container slots, name, block entity data: what plugins give with
//! `BlockStateMeta`) is in the block once it is placed.

mod common;

use common::*;
use paper_data::{blocks, items};
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::{BlockPos, VarInt, WriteExt};
use paper_protocol::packets::play;
use paper_protocol::types::{ItemStack, Slot};
use std::time::Duration;

const QUIET: Duration = Duration::from_millis(300);

fn component(name: &str) -> i32 {
    paper_data::registries::id("minecraft:data_component_type", name).unwrap() as i32
}

/// A chest with three stones in its second slot and a block entity tag.
fn filled(name: &str, entity: &str) -> ItemStack {
    let mut stack = ItemStack::new(items::id(name).unwrap() as i32, 1);
    let mut slots = Vec::new();
    slots.put_varint(2);
    slots.put_bool(false);
    slots.put_bool(true);
    Slot::of(items::id("minecraft:stone").unwrap() as i32, 3).0.unwrap().encode_template(&mut slots);
    stack.added.push((component("minecraft:container"), slots));
    let mut data = Vec::new();
    data.put_varint(paper_data::registries::id("minecraft:block_entity_type", entity).unwrap() as i32);
    paper_nbt::write_network(&mut data, &Tag::Compound(Compound::new().with("marker", Tag::Int(7))));
    stack.added.push((component("minecraft:block_entity_data"), data));
    stack.added.sort();
    stack
}

/// Has a player place `stack` and says what is there: the state, the items, the marker tag.
fn placed(stack: ItemStack) -> (u32, Vec<Slot>, Option<i32>) {
    let server = start_server(|c| c.properties.gamemode = paper_server::config::GameMode::Survival);
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    alice.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
    alice.drain(QUIET);
    let id = alice.entity_id;
    server
        .handle
        .run(move |s| {
            s.players.get_mut(&id).unwrap().inventory[36] = Slot(Some(stack));
            s.resync_inventory(id);
        })
        .unwrap();
    alice.drain(QUIET);
    let at = BlockPos::new(8, -60, 10);
    alice.send(&play::UseItemOn {
        hand: VarInt(0),
        pos: at.offset(0, -1, 0),
        face: VarInt(1),
        cursor_x: 0.5,
        cursor_y: 0.5,
        cursor_z: 0.5,
        inside_block: false,
        world_border_hit: false,
        sequence: VarInt(1),
    });
    alice.drain(QUIET);
    server
        .handle
        .run(move |s| {
            let state = s.worlds[0].block_at(at.x, at.y, at.z).unwrap();
            (state, s.container_items(0, at), s.block_entity_data(0, at).and_then(|e| e.i32("marker")))
        })
        .unwrap()
}

#[test]
fn placed_containers_keep_what_their_items_held() {
    let (state, slots, marker) = placed(filled("minecraft:chest", "minecraft:chest"));
    assert_eq!(blocks::block_of_state(state).name, "minecraft:chest");
    assert_eq!(slots[1], Slot::of(items::id("minecraft:stone").unwrap() as i32, 3));
    assert!(slots[0].0.is_none());
    assert_eq!(marker, Some(7));
}

/// Neither data only operators may set, nor the same passed off as another block's.
#[test]
fn spawners_take_no_data_from_items() {
    for entity in ["minecraft:mob_spawner", "minecraft:chest"] {
        let (state, _, marker) = placed(filled("minecraft:spawner", entity));
        assert_eq!(blocks::block_of_state(state).name, "minecraft:spawner");
        assert_eq!(marker, None, "data of {entity}");
    }
}
