//! Copper chests: their stages of oxidation and wax, oxidising by random ticks
//! (`WeatheringCopper`, `ChangeOverTimeBlock`), and the two halves of a double chest staying
//! the same (`CopperChestBlock.updateShape`).

use super::state::{prop, with};
use super::{flags, Change, Dir, Level};
use paper_data::blocks;
use paper_protocol::codec::BlockPos;

const STAGES: [&str; 4] = ["", "exposed_", "weathered_", "oxidized_"];

/// A copper chest's stage (0 unaffected to 3 oxidized) and whether it is waxed.
pub fn chest_stage(name: &str) -> Option<(usize, bool)> {
    let path = name.strip_prefix("minecraft:")?;
    let (waxed, path) = path.strip_prefix("waxed_").map_or((false, path), |p| (true, p));
    let kind = path.strip_suffix("copper_chest")?;
    Some((STAGES.iter().position(|s| *s == kind)?, waxed))
}

pub fn is_copper_chest(state: u32) -> bool {
    chest_stage(blocks::block_of_state(state).name).is_some()
}

/// The copper chest of a stage, facing and joined as `state` is.
pub fn chest_of(state: u32, stage: usize, waxed: bool) -> u32 {
    let name = format!("minecraft:{}{}copper_chest", if waxed { "waxed_" } else { "" }, STAGES[stage.min(3)]);
    let Some(mut out) = blocks::default_state(&name) else { return state };
    for property in ["facing", "type", "waterlogged"] {
        if let Some(s) = blocks::property(state, property).and_then(|v| blocks::with_property(out, property, v)) {
            out = s;
        }
    }
    out
}

/// What a chest joined from a new one and the one there becomes
/// (`getLeastOxidizedChestOfConnectedBlocks`): the less oxidized stage, and wax only if both
/// have it.
pub fn joined_stage(new: u32, there: u32) -> Option<(usize, bool)> {
    let (a, aw) = chest_stage(blocks::block_of_state(new).name)?;
    let (b, bw) = chest_stage(blocks::block_of_state(there).name)?;
    Some((a.min(b), aw && bw))
}

/// A half of a double chest takes the other half's block when that changes.
pub fn update_shape(state: u32, dir: Dir, neighbor_state: u32) -> u32 {
    let (Some(facing), Some(half)) = (super::state::get_dir(state, "facing"), prop(state, "type")) else { return state };
    let connected = match half {
        "left" => facing.clockwise(),
        "right" => facing.counter_clockwise(),
        _ => return state,
    };
    let other = if half == "left" { "right" } else { "left" };
    if dir != connected || prop(neighbor_state, "type") != Some(other) || super::state::get_dir(neighbor_state, "facing") != Some(facing) {
        return state;
    }
    match chest_stage(blocks::block_of_state(neighbor_state).name) {
        Some((stage, waxed)) => chest_of(state, stage, waxed),
        None => state,
    }
}

/// The oxidation stage of a copper block that still oxidizes on its own.
fn weathering_stage(state: u32) -> Option<usize> {
    let path = blocks::block_of_state(state).name.strip_prefix("minecraft:")?;
    if path.starts_with("waxed_") {
        return None;
    }
    let (stage, rest) = (1..4).find_map(|i| path.strip_prefix(STAGES[i]).map(|r| (i, r))).unwrap_or((0, path));
    matches!(
        rest,
        "copper" | "copper_block" | "cut_copper" | "cut_copper_stairs" | "cut_copper_slab" | "chiseled_copper" | "copper_door" | "copper_trapdoor" | "copper_grate" | "copper_bulb" | "copper_bars" | "copper_chain" | "copper_lantern" | "copper_chest" | "copper_golem_statue" | "lightning_rod"
    )
    .then_some(stage)
}

/// A copper chest's random tick: it may oxidize a stage, less readily among copper that is
/// less oxidized (which holds it back altogether) or as yet untouched. Not while a player
/// has it open, and a double chest by its left half only. False for other blocks.
pub(super) fn random_tick(level: &mut Level, state: u32, pos: BlockPos) -> bool {
    let Some((stage, waxed)) = chest_stage(blocks::block_of_state(state).name) else { return false };
    if waxed || stage >= 3 || prop(state, "type") == Some("right") {
        return true;
    }
    if level.world.updates.open_containers.contains(&pos) || level.random_float() >= 0.056_888_89 {
        return true;
    }
    let (mut same, mut further) = (0, 0);
    for dx in -4i32..=4 {
        for dy in -4i32..=4 {
            for dz in -4i32..=4 {
                let distance = dx.abs() + dy.abs() + dz.abs();
                if distance == 0 || distance > 4 {
                    continue;
                }
                match weathering_stage(level.state(pos.offset(dx, dy, dz))) {
                    Some(other) if other < stage => return true,
                    Some(other) if other > stage => further += 1,
                    Some(_) => same += 1,
                    None => {}
                }
            }
        }
    }
    let ratio = (further + 1) as f32 / (further + same + 1) as f32;
    let chance = ratio * ratio * if stage == 0 { 0.75 } else { 1.0 };
    if level.random_float() < chance {
        let next = chest_of(state, stage + 1, false);
        // (Its waterlogging and the rest stay as they are.)
        let next = prop(state, "waterlogged").map_or(next, |v| with(next, "waterlogged", v));
        level.change_block(Change::Form, pos, next, flags::ALL, false, None);
    }
    true
}
