//! Waxing and scraping copper chests, and the sounds their stages make. (Oxidising is a
//! random tick: see `world::block_updates::copper`.)

use super::survival::category;
use super::Server;
use crate::config::GameMode;
use crate::world::block_updates::copper::{chest_of, chest_stage};
use crate::world::entity::Vec3;
use paper_data::blocks;
use paper_protocol::codec::BlockPos;
use paper_protocol::packets::play;

/// The sound of a chest's lid; copper chests have their own by stage.
pub fn chest_sound(state: u32, opened: bool) -> &'static str {
    match (chest_stage(blocks::block_of_state(state).name).map(|(stage, _)| stage), opened) {
        (None, true) => "minecraft:block.chest.open",
        (None, false) => "minecraft:block.chest.close",
        (Some(0 | 1), true) => "minecraft:block.copper_chest.open",
        (Some(0 | 1), false) => "minecraft:block.copper_chest.close",
        (Some(2), true) => "minecraft:block.copper_chest_weathered.open",
        (Some(2), false) => "minecraft:block.copper_chest_weathered.close",
        (Some(_), true) => "minecraft:block.copper_chest_oxidized.open",
        (Some(_), false) => "minecraft:block.copper_chest_oxidized.close",
    }
}

impl Server {
    /// Honeycomb (`HoneycombItem.useOn`) or an axe (`AxeItem.useOn`) on a copper chest: the
    /// other half of a double chest follows. False if there is nothing to do.
    pub(super) fn wax_or_scrape(&mut self, id: i32, slot: usize, world: usize, pos: BlockPos, state: u32, honeycomb: bool) -> bool {
        let Some((stage, waxed)) = chest_stage(blocks::block_of_state(state).name) else { return false };
        // The new block, its sound and level event.
        let (new, sound, event) = match (honeycomb, waxed) {
            (true, false) => (chest_of(state, stage, true), "minecraft:item.honeycomb.wax_on", 3003),
            (false, true) => (chest_of(state, stage, false), "minecraft:item.axe.wax_off", 3004),
            (false, false) if stage > 0 => (chest_of(state, stage - 1, false), "minecraft:item.axe.scrape", 3005),
            _ => return false,
        };
        if !crate::plugins::events::on_entity_change_block(self, world, id, pos, new, false) {
            return true;
        }
        let Some(p) = self.players.get(&id) else { return true };
        let creative = p.game_mode == GameMode::Creative;
        let other = self.double_chest_partner(world, pos, state);
        self.set_block_and_update(world, pos, new);
        if !honeycomb {
            self.play_sound(world, Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5), sound, category::BLOCKS, 1.0, 1.0, None);
        }
        for at in std::iter::once(pos).chain(other) {
            self.send_near(world, at, 64.0, None, &play::LevelEvent { event, pos: at, data: 0, global: false });
        }
        if !creative {
            if honeycomb {
                self.consume_held(id, slot);
            } else {
                self.wear_player_item(id, slot, 1, false);
                if let Some(tool) = self.players.get(&id).map(|p| p.inventory[slot].clone()) {
                    self.set_inventory_slot(id, slot, tool);
                }
            }
        }
        true
    }
}
