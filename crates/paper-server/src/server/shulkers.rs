//! Shulker boxes: opening them (refused when the lid has no room), what their items keep
//! when the block goes, and what spills out of a box or bundle item that is destroyed.
//!
//! A box's slots are its block entity's `Items`, like any container's; a box item holds them
//! in its `minecraft:container` component (placing it puts them back, see `dispensing`).

use super::containers::ContainerBlock;
use super::playerdata::item_from_nbt;
use super::Server;
use crate::plugins::nested_items::{read_container, write_container};
use crate::world::entity::{Aabb, EntityKind, Vec3};
use paper_data::{blocks, items};
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::BlockPos;
use paper_protocol::types::{ItemStack, Slot};
use rand::Rng;

pub fn is_shulker_box(state: u32) -> bool {
    blocks::block_of_state(state).name.ends_with("shulker_box")
}

/// Whether the item is a shulker box, which goes into no shulker box and no bundle
/// (`canFitInsideContainerItems`).
pub fn is_shulker_item(stack: &ItemStack) -> bool {
    items::get(stack.item as u32).is_some_and(|i| i.name.ends_with("shulker_box"))
}

fn component_id(name: &str) -> Option<i32> {
    paper_data::registries::id("minecraft:data_component_type", name).map(|i| i as i32)
}

fn set_component(stack: &mut ItemStack, name: &str, data: Vec<u8>) {
    if let Some(ty) = component_id(name) {
        stack.added.retain(|(t, _)| *t != ty);
        stack.removed.retain(|t| *t != ty);
        stack.added.push((ty, data));
    }
}

fn network(tag: &Tag) -> Vec<u8> {
    let mut data = Vec::new();
    paper_nbt::write_network(&mut data, tag);
    data
}

/// The items of a block entity's `Items`, by slot, up to the last one that is there.
fn entity_slots(nbt: &Compound) -> Vec<Slot> {
    let mut slots = Vec::new();
    for entry in nbt.list("Items").unwrap_or(&[]) {
        let Some(c) = entry.as_compound() else { continue };
        let Some(i) = c.i32("Slot").filter(|i| (0..27).contains(i)) else { continue };
        let item = item_from_nbt(c);
        if item.is_empty() {
            continue;
        }
        if slots.len() <= i as usize {
            slots.resize(i as usize + 1, Slot::EMPTY);
        }
        slots[i as usize] = item;
    }
    slots
}

/// Gives `stack`, the block's own item, what its loot table copies from the block entity: the
/// custom name, and a shulker box's contents (or the loot it has not rolled yet).
fn copy_components(stack: &mut ItemStack, state: u32, nbt: &Compound) {
    if let Some(name) = nbt.get("CustomName") {
        set_component(stack, "minecraft:custom_name", network(name));
    }
    if !is_shulker_box(state) {
        return;
    }
    let slots = entity_slots(nbt);
    if !slots.is_empty() {
        set_component(stack, "minecraft:container", write_container(&slots));
    }
    if let Some(table) = nbt.string("LootTable") {
        let loot = Compound::new().with("loot_table", Tag::String(table.to_owned())).with("seed", Tag::Long(nbt.i64("LootTableSeed").unwrap_or(0)));
        set_component(stack, "minecraft:container_loot", network(&Tag::Compound(loot)));
    }
}

/// The items inside an item that fall out when it is destroyed (`Item.onDestroyed`): a
/// shulker box's or a bundle's. None for other items, or contents that cannot be read.
pub fn spilled_contents(stack: &ItemStack) -> Vec<Slot> {
    let data = |name: &str| {
        let ty = component_id(name)?;
        stack.added.iter().find(|(t, _)| *t == ty).map(|(_, d)| d.as_slice())
    };
    if is_shulker_item(stack) {
        data("minecraft:container").and_then(|d| read_container(d).ok()).unwrap_or_default().into_iter().filter(|s| !s.is_empty()).collect()
    } else if super::bundles::is_bundle(stack) {
        super::bundles::contents(stack).unwrap_or_default().into_iter().map(|s| Slot(Some(s))).collect()
    } else {
        Vec::new()
    }
}

impl Server {
    /// Adds what the block entity gives the block's own item to the drops of the block at
    /// `state`.
    pub(crate) fn copy_block_entity_to_drops(&self, state: u32, block_entity: Option<&Compound>, drops: &mut [Slot]) {
        let (Some(nbt), Some(kind)) = (block_entity, super::containers::container_block(state)) else { return };
        if matches!(kind, ContainerBlock::EnderChest) {
            return;
        }
        let name = blocks::block_of_state(state).name;
        for stack in drops.iter_mut().filter_map(|s| s.0.as_mut()) {
            if items::get(stack.item as u32).is_some_and(|i| i.name == name) {
                copy_components(stack, state, nbt);
            }
        }
    }

    /// `ShulkerBoxBlock.playerWillDestroy`: a box with something in it drops itself for a
    /// creative player too.
    pub(super) fn creative_broke_shulker(&mut self, world: usize, pos: BlockPos, state: u32, block_entity: Option<&Compound>) {
        let Some(nbt) = block_entity else { return };
        if !is_shulker_box(state) || entity_slots(nbt).is_empty() && nbt.string("LootTable").is_none() {
            return;
        }
        let Some(item) = items::id(blocks::block_of_state(state).name) else { return };
        let mut drop = [Slot::of(item as i32, 1)];
        self.copy_block_entity_to_drops(state, Some(nbt), &mut drop);
        let [drop] = drop;
        self.pop_resource(world, pos, drop);
    }

    /// Spawns what was inside a destroyed item where it was.
    pub(super) fn spill_item(&mut self, world: usize, at: Vec3, stack: &ItemStack) {
        for item in spilled_contents(stack) {
            let mut rng = rand::thread_rng();
            let vel = Vec3::new(rng.gen_range(-0.1..0.1), 0.2, rng.gen_range(-0.1..0.1));
            self.spawn_item(world, at, item, vel, 10);
        }
    }

    /// `ShulkerBoxBlock.canOpen`: the half block the lid rises into is free (or the box is
    /// open already).
    pub(super) fn shulker_lid_free(&self, world: usize, pos: BlockPos, state: u32) -> bool {
        if self.players.values().any(|p| self.menu_shows(p.open_menu.as_ref(), world, pos)) {
            return true;
        }
        let (dx, dy, dz) = blocks::property(state, "facing").and_then(super::machines::Face::parse).unwrap_or(super::machines::Face::Up).offset();
        let range = |d: i32, at: i32| {
            let at = at as f64;
            match d {
                1 => (at + 1.0 + 1.0e-6, at + 1.5 - 1.0e-6),
                -1 => (at - 0.5 + 1.0e-6, at - 1.0e-6),
                _ => (at + 1.0e-6, at + 1.0 - 1.0e-6),
            }
        };
        let (x, y, z) = (range(dx, pos.x), range(dy, pos.y), range(dz, pos.z));
        let lid = Aabb::new(Vec3::new(x.0, y.0, z.0), Vec3::new(x.1, y.1, z.1));
        let w = &self.worlds[world];
        !crate::world::entity::collides(w, &lid)
            && !w.entities_in(&lid).into_iter().filter_map(|id| w.entities.get(&id)).any(|e| !e.removed && matches!(e.kind, EntityKind::Boat { .. }) && e.bounding_box().intersects(&lid))
    }
}
