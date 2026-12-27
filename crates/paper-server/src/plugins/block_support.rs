//! `BlockData#isSupported` for plugins: vanilla's `canSurvive`, for the blocks whose rule the
//! server has as vanilla does.

use crate::server::Server;
use crate::world::block_updates::state::{kind, Kind};
use crate::world::block_updates::Level;
use crate::world::chunk::ChunkPos;
use anyhow::{anyhow, Result};
use paper_bridge::Value;
use paper_data::blocks;
use paper_protocol::codec::BlockPos;

/// Whether the server's rule for this state is vanilla's: these were compared with the 26.3
/// server for every state of theirs beside every state. They only look at one neighbour.
fn known(state: u32) -> bool {
    use Kind::*;
    match kind(state) {
        Torch | WallTorch | RedstoneTorch | RedstoneWallTorch | Ladder | PressurePlate { .. } | Rail | PoweredRail | DetectorRail | Repeater | Comparator | RedstoneWire | Door { .. }
        | Lever | Button { .. } | TripwireHook => true,
        // Pale moss carpets have rules of their own.
        Carpet => blocks::block_of_state(state).name != "minecraft:pale_moss_carpet",
        _ => false,
    }
}

/// Whether `state` may stand at a position, or null if the server cannot tell.
pub(super) fn can_survive(server: &mut Server, world: usize, (x, y, z): (i32, i32, i32), state: &str) -> Result<Value> {
    let state = blocks::parse_state(state).ok_or_else(|| anyhow!("unknown block state {state}"))?;
    if !known(state) {
        return Ok(Value::Null);
    }
    // The block looked at may be across a chunk border from the position.
    for (dx, dz) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
        let chunk = ChunkPos::of_block(x + dx, z + dz);
        if !server.worlds[world].chunks.contains_key(&chunk) {
            server.load_chunk_now(world, chunk);
        }
    }
    Ok(Level::new(&mut server.worlds[world]).can_survive(state, BlockPos::new(x, y, z)).into())
}
