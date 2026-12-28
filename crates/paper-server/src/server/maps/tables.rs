//! Widening, copying and locking maps (`CartographyTableMenu`, and crafting's
//! `map_post_processing`).
//!
//! What is to happen to a map is written on it when it is made (`map_post_processing`); the
//! new map and its number are made once a player has taken it.

use super::{component, component_data, map_in, set_map_id, Server};
use paper_protocol::codec::{Encode, Reader, VarInt};
use paper_protocol::packets::play;
use paper_protocol::types::{ItemStack, Slot};

/// `MapPostProcessing` ids.
const LOCK: i32 = 0;
const SCALE: i32 = 1;

const POST_PROCESSING: &str = "minecraft:map_post_processing";

fn post_processed(stack: &ItemStack, how: i32) -> ItemStack {
    let mut data = Vec::new();
    VarInt(how).encode(&mut data);
    let mut out = stack.with_count(1);
    crate::server::enchanting::set_component(&mut out, POST_PROCESSING, data);
    out
}

/// The map that widening `stack` by crafting gives, its new scale still to be made.
pub(crate) fn to_be_scaled(stack: &ItemStack) -> ItemStack {
    post_processed(stack, SCALE)
}

pub(super) fn needs_processing(slot: &Slot) -> bool {
    slot.0.as_ref().is_some_and(|s| component_data(s, POST_PROCESSING).is_some())
}

impl Server {
    /// What the cartography table makes of a map and what is put with it.
    pub(crate) fn cartography_result(&self, map: &Slot, extra: &Slot) -> Slot {
        let (Some(stack), Some(with), Some(id)) = (map.0.as_ref(), extra.0.as_ref(), map_in(map)) else { return Slot::EMPTY };
        let Some(data) = self.maps.peek(id) else { return Slot::EMPTY };
        let Some(name) = paper_data::items::get(with.item as u32).map(|i| i.name) else { return Slot::EMPTY };
        match name {
            "minecraft:paper" if !data.locked && data.scale < 4 => Slot(Some(post_processed(stack, SCALE))),
            "minecraft:glass_pane" if !data.locked => Slot(Some(post_processed(stack, LOCK))),
            "minecraft:map" => Slot(Some(stack.with_count(2))),
            _ => Slot::EMPTY,
        }
    }

    /// Makes what a newly taken map item still needs (`MapItem.onCraftedPostProcess`): the
    /// locked copy or the wider map, under a new number.
    pub(crate) fn finish_map_item(&mut self, stack: &mut ItemStack) -> bool {
        let Some(how) = component_data(stack, POST_PROCESSING).and_then(|d| Reader::new(d).varint().ok()) else { return false };
        if let Some(ty) = component(POST_PROCESSING) {
            stack.added.retain(|(t, _)| *t != ty);
        }
        let Some(id) = super::map_id(stack) else { return true };
        let Some(data) = self.maps.get_mut(id) else { return true };
        let new = match how {
            LOCK => data.locked_copy(),
            SCALE => data.scaled_copy(),
            _ => return true,
        };
        let new = self.add_map(new);
        set_map_id(stack, new);
        true
    }

    /// Finishes the maps in a player's inventory and on their cursor.
    pub(crate) fn process_new_maps(&mut self, id: i32) {
        let Some(p) = self.players.get(&id) else { return };
        let slots: Vec<usize> = (0..p.inventory.len()).filter(|&i| needs_processing(&p.inventory[i])).collect();
        let carried = needs_processing(&p.carried);
        for slot in slots {
            let Some(mut stack) = self.players.get(&id).and_then(|p| p.inventory[slot].0.clone()) else { continue };
            if self.finish_map_item(&mut stack) {
                self.set_inventory_slot(id, slot, Slot(Some(stack)));
            }
        }
        if carried {
            let Some(mut stack) = self.players.get(&id).and_then(|p| p.carried.0.clone()) else { return };
            self.finish_map_item(&mut stack);
            if let Some(p) = self.players.get_mut(&id) {
                p.carried = Slot(Some(stack));
                p.conn.send(&play::SetCursorItem { item: p.carried.clone() });
            }
        }
        // An open window shows the same inventory.
        if self.players.get(&id).is_some_and(|p| p.open_menu.is_some()) {
            self.send_menu_contents(id);
        }
    }
}
