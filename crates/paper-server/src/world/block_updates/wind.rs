//! What a wind charge's burst does to the blocks it reaches (their `onExplosionHit` with
//! `canTriggerBlocks`): doors, trapdoors and fence gates swing unless redstone holds them
//! (iron ones never), levers are thrown, buttons pressed and candles blown out. Bells are rung
//! by the server, which asks plugins first.

use super::state::{cycle, get_bool};
use super::{doors, flags, redstone, sound_source, Kind, Level};
use paper_data::blocks;
use paper_protocol::codec::BlockPos;

pub fn burst(level: &mut Level, state: u32, pos: BlockPos) {
    let held = get_bool(state, "powered");
    match super::kind(state) {
        // The lower half of a door answers for both.
        Kind::Door { by_hand: true } if !held && blocks::property(state, "half") == Some("lower") => doors::swing(level, cycle(state, "open"), pos),
        Kind::Trapdoor { by_hand: true } | Kind::FenceGate if !held => doors::swing(level, cycle(state, "open"), pos),
        Kind::Lever => {
            redstone::lever_use(level, state, pos);
        }
        Kind::Button { .. } if !held => redstone::button_press(level, state, pos, None),
        _ => {
            let name = blocks::block_of_state(state).name;
            if (name.ends_with("candle") || name.ends_with("candle_cake")) && blocks::property(state, "lit") == Some("true") {
                if let Some(out) = blocks::with_property(state, "lit", "false") {
                    level.set_block(pos, out, flags::ALL);
                    level.play_sound(None, pos, "minecraft:block.candle.extinguish", sound_source::BLOCKS, 1.0, 1.0);
                }
            }
        }
    }
}
