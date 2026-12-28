//! Shulker boxes, bundles and copper chests: nothing put into them is lost or doubled.

mod common;

use common::*;
use paper_compat::components::{read_templates, write_templates};
use paper_data::{blocks, items};
use paper_protocol::codec::{BlockPos, Reader, VarInt};
use paper_protocol::packets::play;
use paper_protocol::types::{HashedSlot, ItemStack, Slot};
use paper_server::server::Server;
use paper_server::world::entity::{EntityKind, Vec3};
use std::time::Duration;

const QUIET: Duration = Duration::from_millis(300);

fn item(name: &str) -> i32 {
    items::id(name).unwrap() as i32
}

fn stack(name: &str, count: i32) -> Slot {
    Slot::of(item(name), count)
}

fn component(name: &str) -> i32 {
    paper_data::registries::id("minecraft:data_component_type", name).unwrap() as i32
}

/// The items inside a stack (a box's or a bundle's), all the way down.
fn inside(stack: &ItemStack) -> Vec<ItemStack> {
    let mut out = Vec::new();
    for (ty, data) in &stack.added {
        if *ty == component("minecraft:bundle_contents") {
            out.extend(read_templates(data).unwrap());
        } else if *ty == component("minecraft:container") {
            let mut r = Reader::new(data);
            for _ in 0..r.varint().unwrap() {
                if r.bool().unwrap() {
                    out.push(paper_compat::components::read_template(&mut r).unwrap());
                }
            }
        }
    }
    out
}

fn count_in(slot: &Slot, id: i32) -> i32 {
    let Some(s) = &slot.0 else { return 0 };
    let own = if s.item == id { s.count } else { 0 };
    own + inside(s).iter().map(|i| count_in(&Slot(Some(i.clone())), id)).sum::<i32>()
}

/// Every one of an item there is: carried by players, lying about, and in the blocks at
/// `boxes`.
fn total(s: &mut Server, id: i32, boxes: &[BlockPos]) -> i32 {
    let mut n = 0;
    for p in s.players.values() {
        n += p.inventory.iter().chain(&p.ender_items).chain([&p.carried]).map(|x| count_in(x, id)).sum::<i32>();
    }
    for e in s.worlds[0].entities.values() {
        if let EntityKind::Item { stack, .. } = &e.kind {
            if !e.removed {
                n += count_in(stack, id);
            }
        }
    }
    for pos in boxes {
        n += s.container_items(0, *pos).iter().map(|x| count_in(x, id)).sum::<i32>();
    }
    n
}

fn click(window_id: i32, slot: i16, button: i8, mode: i32) -> play::ContainerClick {
    play::ContainerClick { window_id, state_id: 12345, slot, button, mode, changed_slots: Vec::new(), carried: HashedSlot(None) }
}

fn use_on(pos: BlockPos, face: i32) -> play::UseItemOn {
    play::UseItemOn { hand: VarInt(0), pos, face: VarInt(face), cursor_x: 0.5, cursor_y: 0.5, cursor_z: 0.5, inside_block: false, world_border_hit: false, sequence: VarInt(1) }
}

fn dig(client: &mut Client, pos: BlockPos) {
    client.send(&play::PlayerAction { status: VarInt(play::player_action::START_DESTROY_BLOCK), pos, face: 1, sequence: VarInt(2) });
    client.send(&play::PlayerAction { status: VarInt(play::player_action::STOP_DESTROY_BLOCK), pos, face: 1, sequence: VarInt(3) });
    client.drain(QUIET);
}

/// [`dig`] in survival, where it takes a while.
fn mine(server: &paper_server::RunningServer, client: &mut Client, pos: BlockPos) {
    // Standing on the ground, or digging takes five times as long.
    let (x, y, z) = client.position;
    client.move_to(x, y, z);
    dig(client, pos);
    let deadline = std::time::Instant::now() + TIMEOUT;
    while server.handle.run(move |s| block_name(s, pos) != "minecraft:air").unwrap() {
        assert!(std::time::Instant::now() < deadline, "the block does not break");
        std::thread::sleep(Duration::from_millis(50));
    }
    client.drain(QUIET);
}

fn join(server: &paper_server::RunningServer, name: &str) -> Client {
    let mut client = Client::join(server.port(), name);
    client.expect::<play::PlayerPosition>();
    client.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
    client.drain(QUIET);
    client.clear_backlog();
    client
}

fn survival() -> paper_server::RunningServer {
    start_server(|c| c.properties.gamemode = paper_server::config::GameMode::Survival)
}

fn set_block(s: &mut Server, pos: BlockPos, name: &str, facing: &str) {
    let mut state = blocks::default_state(name).unwrap();
    state = blocks::with_property(state, "facing", facing).unwrap_or(state);
    s.set_block_and_update(0, pos, state);
}

fn block_name(s: &Server, pos: BlockPos) -> &'static str {
    blocks::block_of_state(s.worlds[0].block_at(pos.x, pos.y, pos.z).unwrap()).name
}

fn give(server: &paper_server::RunningServer, client: &mut Client, slots: Vec<(usize, Slot)>) {
    let id = client.entity_id;
    server
        .handle
        .run(move |s| {
            for (i, x) in slots {
                s.players.get_mut(&id).unwrap().inventory[i] = x;
            }
            s.resync_inventory(id);
        })
        .unwrap();
    client.drain(QUIET);
    client.clear_backlog();
}

fn open(client: &mut Client, pos: BlockPos) -> i32 {
    client.send(&use_on(pos, 1));
    let open: play::OpenScreen = client.expect();
    client.drain(QUIET);
    open.window_id.0
}

/// The box items lying about.
fn dropped(s: &Server, name: &str) -> Vec<ItemStack> {
    s.worlds[0]
        .entities
        .values()
        .filter_map(|e| match &e.kind {
            EntityKind::Item { stack: Slot(Some(x)), .. } if !e.removed && x.item == item(name) => Some(x.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn shulker_boxes_hold_items_but_no_boxes() {
    let server = survival();
    let mut alice = join(&server, "Alice");
    let id = alice.entity_id;
    let at = BlockPos::new(10, -60, 8);
    let hopper = at.offset(0, 1, 0);
    give(&server, &mut alice, vec![(36, stack("minecraft:diamond", 5)), (37, stack("minecraft:red_shulker_box", 1))]);
    server.handle.run(move |s| set_block(s, at, "minecraft:shulker_box", "up")).unwrap();
    alice.send(&use_on(at, 1));
    let screen: play::OpenScreen = alice.expect();
    assert_eq!(screen.menu_type.0, paper_data::registries::id("minecraft:menu", "minecraft:shulker_box").unwrap() as i32);
    let lid: play::BlockEvent = alice.expect();
    assert_eq!((lid.pos, lid.action, lid.param), (at, 1, 1));
    let window = screen.window_id.0;
    let stat = server.handle.run(move |s| s.players[&id].stats.get(paper_server::server::stats::CUSTOM, "minecraft:open_shulker_box")).unwrap();
    assert_eq!(stat, 1);

    // Diamonds go in; the box goes in by none of the ways: left and right click, shift-click,
    // number key, drag.
    alice.send(&click(window, 54, 0, 1));
    alice.send(&click(window, 55, 0, 1));
    alice.send(&click(window, 55, 0, 0));
    alice.send(&click(window, 3, 0, 0));
    alice.send(&click(window, 3, 1, 0));
    alice.send(&click(window, -999, 0, 5));
    alice.send(&click(window, 4, 1, 5));
    alice.send(&click(window, -999, 2, 5));
    alice.send(&click(window, 55, 0, 0));
    alice.send(&click(window, 3, 1, 2));
    // Slots that are not there, and keys that are not.
    alice.send(&click(window, 500, 0, 0));
    alice.send(&click(window, -7, 0, 0));
    alice.send(&click(window, 0, 99, 2));
    alice.send(&click(window + 1, 0, 0, 1));
    alice.drain(QUIET);
    server
        .handle
        .run(move |s| {
            let items = s.container_items(0, at);
            assert!(items.iter().all(|x| x.0.as_ref().is_none_or(|x| x.item == item("minecraft:diamond"))), "{items:?}");
            assert_eq!(total(s, item("minecraft:diamond"), &[at]), 5);
            assert_eq!(total(s, item("minecraft:red_shulker_box"), &[at]), 1);
        })
        .unwrap();
    alice.send(&play::ServerboundContainerClose { window_id: VarInt(window) });
    alice.drain(QUIET);

    // Nor by a hopper, which moves the dirt it holds instead.
    server
        .handle
        .run(move |s| {
            set_block(s, hopper, "minecraft:hopper", "down");
            let mut held = vec![Slot::EMPTY; 5];
            held[0] = stack("minecraft:red_shulker_box", 1);
            held[1] = stack("minecraft:dirt", 1);
            s.set_container_items(0, hopper, &held);
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    server
        .handle
        .run(move |s| {
            assert_eq!(s.container_items(0, hopper)[0], stack("minecraft:red_shulker_box", 1));
            assert!(s.container_items(0, hopper)[1].is_empty(), "the dirt went in");
            assert_eq!(total(s, item("minecraft:dirt"), &[at, hopper]), 1);
        })
        .unwrap();

    // With a block over it the lid cannot rise.
    server.handle.run(move |s| set_block(s, hopper, "minecraft:stone", "up")).unwrap();
    alice.clear_backlog();
    alice.send(&use_on(at, 4));
    assert!(alice.try_expect::<play::OpenScreen>(QUIET).is_none());
    server.stop();
}

#[test]
fn a_broken_box_keeps_its_items_and_gives_them_back_when_placed() {
    let server = survival();
    let mut alice = join(&server, "Alice");
    let mut bob = join(&server, "Bob");
    let (id, at) = (alice.entity_id, BlockPos::new(10, -60, 9));
    let diamond = item("minecraft:diamond");
    server
        .handle
        .run(move |s| {
            set_block(s, at, "minecraft:lime_shulker_box", "up");
            let mut held = vec![Slot::EMPTY; 27];
            held[4] = stack("minecraft:diamond", 9);
            s.set_container_items(0, at, &held);
        })
        .unwrap();
    // Both look in; Bob takes the diamonds onto his cursor, then Alice breaks the box.
    let window = open(&mut bob, at);
    let _ = open(&mut alice, at);
    bob.send(&click(window, 4, 1, 0));
    bob.drain(QUIET);
    mine(&server, &mut alice, at);
    // A click that was on its way when the box went.
    bob.send(&click(window, 4, 0, 0));
    bob.send(&click(window, 5, 0, 0));
    bob.drain(QUIET);
    let boxed = server
        .handle
        .run(move |s| {
            assert_eq!(total(s, diamond, &[]), 9);
            let mut boxes = dropped(s, "minecraft:lime_shulker_box");
            for p in s.players.values() {
                boxes.extend(p.inventory.iter().filter_map(|x| x.0.clone()).filter(|x| x.item == item("minecraft:lime_shulker_box")));
            }
            assert_eq!(boxes.len(), 1, "{boxes:?}");
            boxes.remove(0)
        })
        .unwrap();
    // Bob has five on his cursor or in his inventory, the box the other four.
    assert_eq!(count_in(&Slot(Some(boxed.clone())), diamond), 4);

    // Placed again, the four are in it.
    server
        .handle
        .run(move |s| {
            let ids: Vec<i32> = s.worlds[0].entities.values().filter(|e| matches!(e.kind, EntityKind::Item { .. })).map(|e| e.id).collect();
            for i in ids {
                s.worlds[0].remove_entity(i);
            }
            for p in s.players.values_mut() {
                p.inventory.iter_mut().filter(|x| x.0.as_ref().is_some_and(|x| x.item == item("minecraft:lime_shulker_box"))).for_each(|x| *x = Slot::EMPTY);
            }
        })
        .unwrap();
    give(&server, &mut alice, vec![(36, Slot(Some(boxed)))]);
    alice.send(&use_on(at.offset(0, -1, 0), 1));
    alice.drain(QUIET);
    server
        .handle
        .run(move |s| {
            assert_eq!(block_name(s, at), "minecraft:lime_shulker_box");
            assert_eq!(s.container_items(0, at)[4], stack("minecraft:diamond", 4));
            assert!(s.players[&id].inventory[36].is_empty());
        })
        .unwrap();
    server.stop();
}

#[test]
fn boxes_broken_by_others_drop_themselves_full() {
    let server = start_server(|c| c.properties.gamemode = paper_server::config::GameMode::Creative);
    let mut alice = join(&server, "Alice");
    let (creative, piston, blown, block) = (BlockPos::new(10, -60, 9), BlockPos::new(14, -60, 14), BlockPos::new(2, -60, 2), BlockPos::new(14, -60, 2));
    let diamond = item("minecraft:diamond");
    server
        .handle
        .run(move |s| {
            for pos in [creative, piston, blown, block] {
                set_block(s, pos, "minecraft:shulker_box", "up");
                let mut held = vec![Slot::EMPTY; 27];
                held[0] = stack("minecraft:diamond", 2);
                s.set_container_items(0, pos, &held);
            }
        })
        .unwrap();
    dig(&mut alice, creative);
    server
        .handle
        .run(move |s| {
            set_block(s, piston.offset(-1, 0, 0), "minecraft:piston", "east");
            set_block(s, piston.offset(-2, 0, 0), "minecraft:redstone_block", "up");
            s.explode(0, Vec3::new(blown.x as f64 + 0.5, blown.y as f64 + 1.5, blown.z as f64 + 0.5), 3.0, true, None);
        })
        .unwrap();
    alice.drain(Duration::from_millis(600));
    server
        .handle
        .run(move |s| {
            assert_eq!(block_name(s, creative), "minecraft:air");
            assert_ne!(block_name(s, piston), "minecraft:shulker_box", "the piston broke it");
            assert_eq!(block_name(s, blown), "minecraft:air");
            let boxes = dropped(s, "minecraft:shulker_box");
            assert_eq!(boxes.len(), 3, "{boxes:?}");
            assert_eq!(total(s, diamond, &[block]), 8);
            // Set over (no drops): as in vanilla the box and its items are gone, not spilled.
            set_block(s, block, "minecraft:stone", "up");
        })
        .unwrap();
    alice.drain(QUIET);
    server.handle.run(move |s| assert_eq!(total(s, diamond, &[]), 6)).unwrap();

    // Destroying the items spills what they held, once.
    server
        .handle
        .run(move |s| {
            let ids: Vec<i32> = s.worlds[0].entities.values().filter(|e| matches!(e.kind, EntityKind::Item { .. })).map(|e| e.id).collect();
            for i in ids {
                for _ in 0..2 {
                    s.hurt_entity(0, i, paper_server::server::survival::Damage::new("minecraft:cactus"), 1.0);
                }
            }
            assert_eq!(dropped(s, "minecraft:shulker_box").len(), 0);
            assert_eq!(total(s, diamond, &[]), 6);
            assert_eq!(dropped(s, "minecraft:diamond").iter().map(|x| x.count).sum::<i32>(), 6);
        })
        .unwrap();
    server.stop();
}

#[test]
fn bundles_fill_and_empty_by_clicks_and_use() {
    let server = survival();
    let mut alice = join(&server, "Alice");
    let id = alice.entity_id;
    let (stone, pearl, diamond) = (item("minecraft:stone"), item("minecraft:ender_pearl"), item("minecraft:diamond"));
    give(&server, &mut alice, vec![(36, stack("minecraft:bundle", 1)), (37, stack("minecraft:stone", 40)), (38, stack("minecraft:ender_pearl", 16)), (39, stack("minecraft:diamond", 3))]);
    let slot = move |server: &paper_server::RunningServer, i: usize| server.handle.run(move |s| s.players[&id].inventory[i].clone()).unwrap();

    // Carried bundle, left click on the stone: all 40 go in.
    alice.send(&click(0, 36, 0, 0));
    alice.send(&click(0, 37, 0, 0));
    // On the pearls: only six fit (each weighs four stones).
    alice.send(&click(0, 38, 0, 0));
    // No room for diamonds.
    alice.send(&click(0, 39, 0, 0));
    alice.send(&click(0, 36, 0, 0));
    alice.drain(QUIET);
    assert!(slot(&server, 37).is_empty());
    assert_eq!(slot(&server, 38), stack("minecraft:ender_pearl", 10));
    assert_eq!(slot(&server, 39), stack("minecraft:diamond", 3));
    let bundle = slot(&server, 36);
    assert_eq!((count_in(&bundle, stone), count_in(&bundle, pearl)), (40, 6));

    // Picks out of range do nothing; picking the second (the stone) takes it out.
    for (s, i) in [(36, 2), (36, 1000), (36, -5), (900, 0), (-3, 0), (37, 0)] {
        alice.send(&play::SelectBundleItem { slot_id: VarInt(s), selected_item_index: VarInt(i) });
    }
    alice.send(&play::SelectBundleItem { slot_id: VarInt(36), selected_item_index: VarInt(1) });
    alice.send(&click(0, 36, 1, 0));
    alice.send(&click(0, 20, 0, 0));
    alice.drain(QUIET);
    assert_eq!(slot(&server, 20), stack("minecraft:stone", 40));
    assert_eq!(count_in(&slot(&server, 36), pearl), 6);

    // Carried stone on the bundle (left click) goes in; carried bundle on an empty slot (right
    // click) puts the last thing in out.
    alice.send(&click(0, 20, 0, 0));
    alice.send(&click(0, 36, 0, 0));
    alice.send(&click(0, 36, 0, 0));
    alice.send(&click(0, 21, 1, 0));
    alice.send(&click(0, 36, 0, 0));
    alice.drain(QUIET);
    assert_eq!(slot(&server, 21), stack("minecraft:stone", 40));
    let n = server.handle.run(move |s| (total(s, stone, &[]), total(s, pearl, &[]), total(s, diamond, &[]), total(s, item("minecraft:bundle"), &[]))).unwrap();
    assert_eq!(n, (40, 16, 3, 1));

    // Using it throws out what it holds.
    alice.send(&play::SetCarriedItem { slot: 0 });
    alice.send(&play::UseItem { hand: VarInt(0), sequence: VarInt(9), yaw: 0.0, pitch: 0.0 });
    std::thread::sleep(Duration::from_millis(900));
    alice.drain(QUIET);
    server
        .handle
        .run(move |s| {
            assert_eq!(count_in(&s.players[&id].inventory[36], pearl), 0);
            assert_eq!(total(s, pearl, &[]), 16);
            assert!(s.players[&id].stats.get("minecraft:used", "minecraft:bundle") >= 1);
        })
        .unwrap();
    server.stop();
}

#[test]
fn nothing_is_lost_quitting_dying_and_restarting_with_full_boxes_and_bundles() {
    let root = std::env::temp_dir().join(format!("paper-rs-boxes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let at = BlockPos::new(10, -60, 9);
    let (diamond, emerald) = (item("minecraft:diamond"), item("minecraft:emerald"));
    let mut bundle = ItemStack::new(item("minecraft:red_bundle"), 1);
    bundle.added.push((component("minecraft:bundle_contents"), write_templates(&[stack("minecraft:emerald", 7).0.unwrap()])));

    let r = root.clone();
    let server = start_server(move |c| {
        c.root = r;
        c.properties.gamemode = paper_server::config::GameMode::Survival;
    });
    let mut alice = join(&server, "Alice");
    let held = bundle.clone();
    server
        .handle
        .run(move |s| {
            set_block(s, at, "minecraft:shulker_box", "up");
            let mut items = vec![Slot::EMPTY; 27];
            items[0] = stack("minecraft:diamond", 64);
            items[1] = Slot(Some(held));
            s.set_container_items(0, at, &items);
        })
        .unwrap();
    let window = open(&mut alice, at);
    // Quit with diamonds on the cursor and the window open.
    alice.send(&click(window, 0, 0, 0));
    alice.drain(QUIET);
    drop(alice);
    std::thread::sleep(Duration::from_millis(500));
    server.stop();

    let r = root.clone();
    let server = start_server(move |c| {
        c.root = r;
        c.properties.gamemode = paper_server::config::GameMode::Survival;
    });
    let mut alice = join(&server, "Alice");
    let id = alice.entity_id;
    server
        .handle
        .run(move |s| {
            assert_eq!(total(s, diamond, &[at]), 64);
            assert_eq!(total(s, emerald, &[at]), 7);
            assert_eq!(s.container_items(0, at)[1], Slot(Some(bundle)));
        })
        .unwrap();
    // Dying drops what she carries: the bundle item keeps its contents.
    let window = open(&mut alice, at);
    alice.send(&click(window, 1, 0, 0));
    alice.drain(QUIET);
    server.handle.run(move |s| s.hurt_player(id, paper_server::server::survival::Damage::new("minecraft:generic_kill"), 1000.0)).unwrap();
    alice.drain(QUIET);
    server
        .handle
        .run(move |s| {
            assert_eq!(total(s, diamond, &[at]), 64);
            assert_eq!(total(s, emerald, &[at]), 7);
            assert_eq!(total(s, item("minecraft:red_bundle"), &[at]), 1);
        })
        .unwrap();
    server.stop();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn copper_chests_join_wax_scrape_and_oxidize_with_their_items() {
    let server = survival();
    let mut alice = join(&server, "Alice");
    let id = alice.entity_id;
    let (a, b) = (BlockPos::new(8, -60, 10), BlockPos::new(9, -60, 10));
    let stick = item("minecraft:stick");
    give(&server, &mut alice, vec![(36, stack("minecraft:copper_chest", 1)), (37, stack("minecraft:honeycomb", 1)), (38, stack("minecraft:iron_axe", 1))]);
    // An oxidized chest, and a fresh one placed beside it: both become fresh.
    alice.send(&use_on(a.offset(0, -1, 0), 1));
    alice.drain(QUIET);
    server
        .handle
        .run(move |s| {
            let state = s.worlds[0].block_at(a.x, a.y, a.z).unwrap();
            let facing = blocks::property(state, "facing").unwrap().to_owned();
            set_block(s, a, "minecraft:oxidized_copper_chest", &facing);
            let mut held = vec![Slot::EMPTY; 27];
            held[0] = stack("minecraft:stick", 3);
            s.set_container_items(0, a, &held);
            s.players.get_mut(&id).unwrap().inventory[36] = stack("minecraft:exposed_copper_chest", 1);
        })
        .unwrap();
    alice.send(&use_on(b.offset(0, -1, 0), 1));
    alice.drain(QUIET);
    let check = move |server: &paper_server::RunningServer, name: &'static str| {
        server
            .handle
            .run(move |s| {
                assert_eq!((block_name(s, a), block_name(s, b)), (name, name));
                assert_eq!(total(s, stick, &[a, b]), 3);
            })
            .unwrap()
    };
    check(&server, "minecraft:exposed_copper_chest");

    // Open, then changed while open: the window stays.
    let window = open(&mut alice, a);
    server.handle.run(move |s| assert_eq!(s.players[&id].open_menu.as_ref().map(|m| m.window_id), Some(window))).unwrap();
    alice.send(&play::ServerboundContainerClose { window_id: VarInt(window) });

    // Waxing and scraping take both halves (sneaking, or the chest opens).
    alice.send(&play::PlayerInput { flags: 0x20 });
    alice.send(&play::SetCarriedItem { slot: 1 });
    alice.send(&use_on(a, 1));
    alice.drain(QUIET);
    check(&server, "minecraft:waxed_exposed_copper_chest");
    alice.send(&play::SetCarriedItem { slot: 2 });
    alice.send(&use_on(b, 1));
    alice.drain(QUIET);
    check(&server, "minecraft:exposed_copper_chest");
    alice.send(&use_on(b, 1));
    alice.drain(QUIET);
    check(&server, "minecraft:copper_chest");

    // Random ticks oxidize them, together.
    server.handle.run(|s| s.set_game_rule(0, "random_tick_speed", paper_data::game_rules::Value::Int(4096))).unwrap();
    let deadline = std::time::Instant::now() + TIMEOUT;
    while server.handle.run(move |s| block_name(s, a) != "minecraft:oxidized_copper_chest" || block_name(s, b) != "minecraft:oxidized_copper_chest").unwrap() {
        assert!(std::time::Instant::now() < deadline, "{:?}", server.handle.run(move |s| (block_name(s, a), block_name(s, b))));
        std::thread::sleep(Duration::from_millis(100));
    }
    check(&server, "minecraft:oxidized_copper_chest");

    // Breaking a half drops its items; the other stays.
    give(&server, &mut alice, vec![(38, stack("minecraft:iron_pickaxe", 1))]);
    mine(&server, &mut alice, a);
    server.handle.run(move |s| assert_eq!(total(s, stick, &[b]), 3)).unwrap();
    server.stop();
}

#[test]
fn dyeing_keeps_what_boxes_and_bundles_hold() {
    let server = survival();
    if server.handle.run(|s| s.recipes.is_none()).unwrap() {
        eprintln!("skipping: no vanilla data for recipes");
        server.stop();
        return;
    }
    server
        .handle
        .run(|s| {
            let recipes = s.recipes.clone().unwrap();
            for (from, to) in [("minecraft:shulker_box", "minecraft:red_shulker_box"), ("minecraft:blue_bundle", "minecraft:red_bundle")] {
                let mut x = stack(from, 1).0.unwrap();
                let name = if from.ends_with("bundle") { "minecraft:bundle_contents" } else { "minecraft:container" };
                let inner = write_templates(&[stack("minecraft:diamond", 2).0.unwrap()]);
                x.added.push((component(name), inner));
                let grid = [Slot(Some(x.clone())), stack("minecraft:red_dye", 1), Slot::EMPTY, Slot::EMPTY];
                let (_, out) = recipes.craft(&grid, 2).expect("dyes");
                assert_eq!((out.item, &out.added), (item(to), &x.added));
                let grid = [Slot(Some(out)), stack("minecraft:red_dye", 1), Slot::EMPTY, Slot::EMPTY];
                assert!(recipes.craft(&grid, 2).is_none(), "red already");
            }
        })
        .unwrap();
    server.stop();
}
