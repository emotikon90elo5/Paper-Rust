//! Maps as plugins see them (`MapView`, `Player#sendMap`, `MapInitializeEvent`), and asking
//! their renderers what to show. The host is only asked about maps that have renderers of
//! plugins, when a player looks at one.

use crate::server::maps::data::{decoration_type, PluginDrawing, PIXELS};
use crate::server::Server;
use anyhow::{anyhow, bail, Result};
use paper_bridge::{bmap, Value};
use paper_protocol::packets::play::MapDecoration;

/// What plugins changed about how a map looks.
#[derive(Clone, Copy, Debug)]
pub struct PluginMap {
    /// The vanilla renderer is still there: the server's picture and markers show.
    pub vanilla: bool,
}

fn map_id(args: &Value) -> Result<i32> {
    args.i32("id").ok_or_else(|| anyhow!("missing map id"))
}

/// Executes a `map.*` call.
pub fn handle(server: &mut Server, method: &str, args: &Value) -> Result<Value> {
    match method {
        "map.create" => {
            let name = args.str("world").ok_or_else(|| anyhow!("missing world"))?;
            let world = server.worlds.iter().position(|w| w.name == name).ok_or_else(|| anyhow!("unknown world {name}"))?;
            // `CraftServer#createMap`: around the spawn, at scale 3, not tracking.
            let spawn = server.worlds[world].spawn;
            let id = server.create_map(world, spawn.x, spawn.z, 3, false, false);
            Ok(bmap! { "id" => id })
        }
        "map.info" => {
            let id = map_id(args)?;
            let Some(map) = server.maps.get_mut(id) else { return Ok(Value::Null) };
            let (x, z, scale, tracking, unlimited, locked, dimension) =
                (map.center_x, map.center_z, map.scale, map.tracking_position, map.unlimited_tracking, map.locked, map.dimension.clone());
            let world = server.worlds.iter().find(|w| w.key == dimension).map_or(Value::Null, |w| Value::Str(w.name.clone()));
            Ok(bmap! { "x" => x, "z" => z, "scale" => i32::from(scale), "tracking" => tracking, "unlimited" => unlimited, "locked" => locked, "world" => world })
        }
        "map.set" => {
            let id = map_id(args)?;
            let dimension = match args.str("world") {
                Some(name) => Some(server.worlds.iter().find(|w| w.name == name).ok_or_else(|| anyhow!("unknown world {name}"))?.key.clone()),
                None => None,
            };
            let Some(map) = server.maps.get_mut(id) else { bail!("there is no map {id}") };
            if let Some(x) = args.i32("x") {
                map.center_x = x;
            }
            if let Some(z) = args.i32("z") {
                map.center_z = z;
            }
            if let Some(scale) = args.i32("scale") {
                map.scale = scale.clamp(0, 4) as u8;
            }
            if let Some(dimension) = dimension {
                map.dimension = dimension;
            }
            map.tracking_position = args.bool("tracking").unwrap_or(map.tracking_position);
            map.unlimited_tracking = args.bool("unlimited").unwrap_or(map.unlimited_tracking);
            map.locked = args.bool("locked").unwrap_or(map.locked);
            map.dirty = true;
            let widest = map.scale >= 4;
            if widest {
                server.maps.widest.write().insert(id);
            } else {
                server.maps.widest.write().remove(&id);
            }
            Ok(Value::Null)
        }
        "map.colors" => {
            let id = map_id(args)?;
            Ok(Value::Bytes(server.maps.get_mut(id).map_or_else(|| vec![0; PIXELS], |m| m.colors.to_vec())))
        }
        "map.renderers" => {
            let id = map_id(args)?;
            let vanilla = args.bool("vanilla").unwrap_or(true);
            if args.bool("plugins") == Some(true) || !vanilla {
                server.maps.plugin.insert(id, PluginMap { vanilla });
            } else {
                server.maps.plugin.remove(&id);
            }
            // Everyone looking is sent the whole map again.
            if let Some(map) = server.maps.get_mut(id) {
                map.send_all_again();
            }
            Ok(Value::Null)
        }
        "map.send" => {
            let id = map_id(args)?;
            let uuid: uuid::Uuid = args.str("uuid").ok_or_else(|| anyhow!("missing uuid"))?.parse()?;
            let player = server.by_uuid.get(&uuid).copied().ok_or_else(|| anyhow!("player {uuid} is not online"))?;
            server.send_whole_map(player, id);
            Ok(Value::Null)
        }
        other => Err(anyhow!("unknown plugin API method {other}")),
    }
}

/// Asks a map's plugin renderers what a player is to see; `None` if nothing changed (or no
/// plugin answered). With `full`, the answer comes even when unchanged.
pub(crate) fn render(server: &mut Server, player: i32, id: i32, full: bool) -> Option<PluginDrawing> {
    let uuid = server.players.get(&player)?.uuid();
    let args = bmap! { "id" => id, "uuid" => uuid.to_string(), "full" => full };
    let answer = super::events::fire(server, "", "event.map_render", args)?;
    let pixels = answer.get("pixels").as_bytes().filter(|p| p.len() == PIXELS)?.to_vec();
    let cursors = answer
        .list("cursors")
        .unwrap_or(&[])
        .iter()
        .map(|c| MapDecoration {
            kind: c.str("type").map_or(0, decoration_type),
            x: c.i32("x").unwrap_or(0) as i8,
            y: c.i32("y").unwrap_or(0) as i8,
            rot: (c.i32("rot").unwrap_or(0) & 15) as i8,
            name: super::component_from(c.get("name")).map(|n| n.to_nbt()),
        })
        .collect();
    Some(PluginDrawing { pixels, cursors })
}

/// `MapInitializeEvent`: a map was made, or read for the first time.
pub(crate) fn on_initialize(server: &mut Server, id: i32) {
    if super::events::listens(server, "MapInitializeEvent") {
        super::events::fire(server, "MapInitializeEvent", "event.map_init", bmap! { "id" => id });
    }
}

/// The plugins are gone (`/reload`, a crashed host): their renderers with them.
pub fn clear(server: &mut Server) {
    for id in std::mem::take(&mut server.maps.plugin).into_keys() {
        if let Some(map) = server.maps.get_mut(id) {
            map.send_all_again();
        }
    }
}
