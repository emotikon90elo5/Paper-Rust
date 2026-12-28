//! Maps through the plugin API, with the Bukkit test plugin's `/maptest`: a map it creates
//! with its own renderer shows what that draws, is only drawn while looked at, and shows
//! the world again once the renderer is taken away.

mod common;

use common::*;
use paper_protocol::packets::play;
use paper_protocol::types::Slot;
use paper_server::server::maps::map_id;
use std::time::{Duration, Instant};

/// The next system message that starts with `prefix`.
fn line(client: &mut Client, prefix: &str) -> String {
    client.find(TIMEOUT, |m: &play::SystemChat| m.content.to_plain().starts_with(prefix)).map(|m| m.content.to_plain()).unwrap_or_else(|| panic!("no line starting {prefix:?}"))
}

fn renders(client: &mut Client) -> u32 {
    client.command("maptest renders");
    line(client, "renders ").split(' ').nth(1).unwrap().parse().unwrap()
}

#[test]
fn plugins_draw_on_their_maps() {
    let Some(setup) = setup() else { return };
    let dir = std::env::temp_dir().join(format!("paper-rs-java-maps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plugins_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    for jar in &setup.plugins {
        std::fs::copy(jar, plugins_dir.join(jar.file_name().unwrap())).unwrap();
    }
    let server = start_server_with_host(
        |c| {
            c.root = dir.clone();
            c.paper.plugins.java = setup.java.clone();
            c.paper.plugins.host_dir = setup.host_dir.display().to_string();
            c.paper.plugins.plugins_dir = plugins_dir.display().to_string();
            c.paper.plugins.jvm_args = vec!["-Xmx512M".into()];
            c.paper.plugins.startup_timeout_seconds = 120;
        },
        paper_server::plugins::java_launcher(),
    );
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    let id = alice.entity_id;
    alice.drain(Duration::from_millis(500));
    alice.clear_backlog();

    alice.command("maptest make");
    let made = line(&mut alice, "made ");
    let number = server.handle.run(move |s| map_id(s.players[&id].inventory[36].0.as_ref().unwrap()).unwrap()).unwrap();
    assert_eq!(made, format!("made {number} true CLOSE true 1 true"));

    // Its pixels and its cursor, and nothing of the world.
    let mut colors = vec![255u8; 128 * 128];
    let mut cursors = Vec::new();
    let take = |p: play::MapItemData, colors: &mut Vec<u8>, cursors: &mut Vec<play::MapDecoration>| {
        if p.map_id != number {
            return;
        }
        if let Some(d) = p.decorations {
            *cursors = d;
        }
        if let Some(patch) = p.patch {
            for y in 0..patch.height as usize {
                let row = (patch.y as usize + y) * 128 + patch.x as usize;
                colors[row..row + patch.width as usize].copy_from_slice(&patch.colors[y * patch.width as usize..][..patch.width as usize]);
            }
        }
    };
    let deadline = Instant::now() + TIMEOUT;
    while colors[5 * 128 + 5] == 255 || cursors.is_empty() {
        assert!(Instant::now() < deadline, "the plugin's drawing");
        if let Some(p) = alice.try_expect::<play::MapItemData>(Duration::from_millis(100)) {
            take(p, &mut colors, &mut cursors);
        }
    }
    // Red is palette colour 4 at full brightness.
    assert_eq!(colors[5 * 128 + 5], 4 * 4 + 2);
    assert_eq!(colors[0], 0, "without the vanilla renderer the rest is empty");
    assert!((20..28).any(|y| (20..32).any(|x| colors[y * 128 + x] != 0)), "the text is drawn");
    let red_x = paper_data::registries::id("minecraft:map_decoration_type", "minecraft:red_x").unwrap() as i32;
    assert_eq!(cursors.iter().map(|c| (c.kind, c.x, c.y, c.rot)).collect::<Vec<_>>(), vec![(red_x, 10, -10, 4)]);
    assert!(cursors[0].name.is_some());

    // Drawn only while looked at.
    let before = renders(&mut alice);
    alice.drain(Duration::from_millis(500));
    assert!(renders(&mut alice) > before, "drawn while held");
    let item = server.handle.run(move |s| s.players[&id].inventory[36].clone()).unwrap();
    server.handle.run(move |s| { s.set_inventory_slot(id, 36, Slot::EMPTY); s.set_inventory_slot(id, 9, item) }).unwrap();
    alice.drain(Duration::from_millis(300));
    let before = renders(&mut alice);
    alice.drain(Duration::from_millis(500));
    assert_eq!(renders(&mut alice), before, "not drawn while put away");
    // `sendMap` draws it all the same.
    alice.command("maptest send");
    assert_eq!(renders(&mut alice), before + 1);

    // Without any renderer the map is blank.
    server.handle.run(move |s| { let item = s.players[&id].inventory[9].clone(); s.set_inventory_slot(id, 36, item); s.set_inventory_slot(id, 9, Slot::EMPTY) }).unwrap();
    alice.command("maptest default");
    let deadline = Instant::now() + TIMEOUT;
    while colors[5 * 128 + 5] != 0 || !cursors.is_empty() {
        assert!(Instant::now() < deadline, "the renderer's drawing gone");
        if let Some(p) = alice.try_expect::<play::MapItemData>(Duration::from_millis(100)) {
            take(p, &mut colors, &mut cursors);
        }
    }
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
