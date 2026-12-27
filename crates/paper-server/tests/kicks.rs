//! Plugins that kick a player from the middle of an event about that player: whatever fired
//! the event finishes first, then the player leaves, once, and the server runs on.

mod common;

use common::*;
use paper_data::items;
use paper_plugin::{bmap, Event, Info, Plugin, Server};
use paper_protocol::codec::VarInt;
use paper_protocol::packets::play;
use paper_protocol::types::Slot;
use paper_server::config::GameMode;
use paper_server::server::survival::Damage;
use std::sync::Mutex;
use std::time::Duration;

/// The event to kick the player in (a Bukkit name), and the players who quit since.
static KICK_IN: Mutex<&str> = Mutex::new("");
static QUITS: Mutex<Vec<String>> = Mutex::new(Vec::new());

const EVENTS: [&str; 6] = ["EntityDamageEvent", "PlayerItemDamageEvent", "FoodLevelChangeEvent", "EntityCombustEvent", "EntityRegainHealthEvent", "EntityPotionEffectEvent"];

/// Kicks everyone in the event of [`KICK_IN`], and keeps duplicate logins from kicking.
#[derive(Default)]
struct Kicker;

impl Plugin for Kicker {
    fn info(&self) -> Info {
        EVENTS.iter().fold(Info::new("Kicker", "0.1").listen("event.quit").listen("PlayerKickEvent"), |info, event| info.listen(event))
    }

    fn event(&mut self, server: &mut Server, event: &mut Event) {
        if event.is("PlayerQuitEvent") {
            QUITS.lock().unwrap().push(event.get("uuid").as_str().unwrap_or("").to_owned());
        } else if event.is("PlayerKickEvent") {
            if event.get("cause").as_str() == Some("DUPLICATE_LOGIN") {
                event.cancel();
            }
        } else if event.is(*KICK_IN.lock().unwrap()) {
            for player in server.players() {
                // Twice, as careless plugins do.
                player.kick(server, "Out");
                player.kick(server, "Out");
                // Still there until the event is over.
                assert!(server.call("player.state", bmap! { "uuid" => player.uuid.clone() }).is_ok());
            }
        }
    }
}

fn wait_for_none(server: &paper_server::RunningServer, what: &str) {
    for _ in 0..200 {
        let left = server.handle.run(|s| s.players.len()).unwrap_or_else(|| panic!("the server stopped: {what}"));
        if left == 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the player is still there: {what}");
}

#[test]
fn a_player_kicked_in_any_event_leaves_after_it() {
    let server = start_server_with_natives(|c| c.properties.gamemode = GameMode::Survival, vec![paper_plugin::entry::<Kicker>()]);
    server
        .handle
        .run(|s| {
            s.set_game_rule(0, "respawn_radius", paper_data::game_rules::Value::Int(0));
            s.set_game_rule(0, "spawn_monsters", paper_data::game_rules::Value::Bool(false));
        })
        .unwrap();
    let item = |name: &str| Slot::of(items::id(name).unwrap() as i32, 1);

    let cases = ["EntityDamageEvent", "helmet", "armour", "attack", "FoodLevelChangeEvent", "EntityCombustEvent", "EntityRegainHealthEvent", "EntityPotionEffectEvent"];
    for case in cases {
        *KICK_IN.lock().unwrap() = "";
        QUITS.lock().unwrap().clear();
        let mut alice = Client::join(server.port(), "Alice");
        alice.expect::<play::PlayerPosition>();
        alice.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
        alice.drain(Duration::from_millis(200));
        let id = alice.entity_id;
        // What she wears and holds, and whom she attacks.
        let (sword, helmet, bread) = (item("minecraft:diamond_sword"), item("minecraft:iron_helmet"), item("minecraft:bread"));
        let cow = server
            .handle
            .run(move |s| {
                s.set_inventory_slot(id, 5, helmet);
                s.set_inventory_slot(id, 36, if case == "FoodLevelChangeEvent" { bread } else { sword });
                let p = s.players.get_mut(&id).unwrap();
                (p.health, p.food) = (10.0, 10);
                p.invulnerable_time = 0;
                let at = paper_server::world::entity::Vec3::new(p.loc.x + 1.0, p.loc.y, p.loc.z);
                s.spawn_mob(0, "minecraft:cow", at, paper_server::server::mobs::SpawnReason::Command).expect("a cow")
            })
            .unwrap();
        *KICK_IN.lock().unwrap() = if EVENTS.contains(&case) { case } else { "PlayerItemDamageEvent" };
        match case {
            "attack" => alice.send(&play::Attack { entity_id: VarInt(cow) }),
            "FoodLevelChangeEvent" => alice.send(&play::UseItem { hand: VarInt(0), sequence: VarInt(1), yaw: 0.0, pitch: 0.0 }),
            _ => {
                let _ = server.handle.run(move |s| match case {
                    "helmet" => drop(s.hurt_player(id, Damage::new("minecraft:falling_anvil"), 4.0)),
                    "EntityCombustEvent" => s.set_on_fire(0, id, 100, paper_server::plugins::events::Combuster::Nothing),
                    "EntityRegainHealthEvent" => s.heal_entity(0, id, 1.0, "MAGIC"),
                    "EntityPotionEffectEvent" => {
                        s.add_effect(0, id, paper_server::server::effects::ActiveEffect::new("minecraft:speed", 100, 0).unwrap(), "PLUGIN");
                    }
                    _ => drop(s.hurt_player(id, Damage::new("minecraft:cactus"), 4.0)),
                });
            }
        }
        wait_for_none(&server, case);
        assert_eq!(QUITS.lock().unwrap().len(), 1, "one quit: {case}");
        let kicked: play::Disconnect = alice.find(TIMEOUT, |_: &play::Disconnect| true).expect("the reason arrives");
        assert_eq!(kicked.reason.to_plain(), "Out");
        assert!(alice.wait_closed(TIMEOUT));
    }

    // A login from elsewhere replaces the player even if a plugin cancels the kick.
    *KICK_IN.lock().unwrap() = "";
    let mut first = Client::join(server.port(), "Alice");
    first.expect::<play::PlayerPosition>();
    let mut second = Client::join(server.port(), "Alice");
    second.expect::<play::PlayerPosition>();
    let (ids, by_uuid) = server.handle.run(|s| (s.players.keys().copied().collect::<Vec<_>>(), s.by_uuid.values().copied().collect::<Vec<_>>())).unwrap();
    assert_eq!((ids, by_uuid), (vec![second.entity_id], vec![second.entity_id]), "one Alice, the second");
    first.find(TIMEOUT, |_: &play::Disconnect| true).expect("the first is told why");
    server.stop();
}
