//! Cauldrons (vanilla's `CauldronInteraction`, `LayeredCauldronBlock`, `LavaCauldronBlock`):
//! water, lava and powder snow by bucket and bottle, washing dyed armour, banners and
//! shulker boxes, rain and snow filling them, and what stands in them. Every change of the
//! content asks plugins (`CauldronLevelChangeEvent`).
//!
//! Not here: dripstone dripping into them.

use super::stats::CUSTOM;
use super::survival::{category, Damage};
use super::usables::{center, item_name};
use super::Server;
use crate::config::GameMode;
use crate::plugins::events;
use crate::world::entity::Aabb;
use paper_data::{blocks, items};
use paper_protocol::codec::BlockPos;
use paper_protocol::types::{ItemStack, Slot};
use rand::Rng;

/// What a cauldron holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Content {
    Empty,
    Water,
    Lava,
    PowderSnow,
}

/// A cauldron's content and level (lava is always full).
fn content(state: u32) -> Option<(Content, i32)> {
    let level = blocks::property(state, "level").and_then(|l| l.parse().ok()).unwrap_or(3);
    Some(match blocks::block_of_state(state).name {
        "minecraft:cauldron" => (Content::Empty, 0),
        "minecraft:water_cauldron" => (Content::Water, level),
        "minecraft:lava_cauldron" => (Content::Lava, 3),
        "minecraft:powder_snow_cauldron" => (Content::PowderSnow, level),
        _ => return None,
    })
}

fn cauldron(content: Content, level: i32) -> u32 {
    let name = match content {
        Content::Empty => "minecraft:cauldron",
        Content::Water => "minecraft:water_cauldron",
        Content::Lava => "minecraft:lava_cauldron",
        Content::PowderSnow => "minecraft:powder_snow_cauldron",
    };
    let state = blocks::default_state(name).unwrap_or(blocks::AIR);
    blocks::with_property(state, "level", &level.to_string()).unwrap_or(state)
}

/// A cauldron with one level less, empty after the last.
fn lowered(content: Content, level: i32) -> u32 {
    if level <= 1 {
        cauldron(Content::Empty, 0)
    } else {
        cauldron(content, level - 1)
    }
}

impl Server {
    /// Changes what a cauldron holds, unless plugins stop it. Returns whether it changed.
    fn change_cauldron(&mut self, world: usize, pos: BlockPos, state: u32, by: Option<i32>, reason: &str, event: &str) -> bool {
        let Some(old) = self.worlds[world].block_at(pos.x, pos.y, pos.z) else { return false };
        let Some(state) = events::on_cauldron_level(self, world, pos, by, reason, state) else { return false };
        // Plugins may have changed the block meanwhile.
        if self.worlds[world].block_at(pos.x, pos.y, pos.z) != Some(old) {
            return false;
        }
        self.set_block_and_update(world, pos, state);
        self.game_event(world, event, center(pos), by, Some(state));
        true
    }

    /// A player uses the item in a hand on a cauldron. Returns whether the click was used.
    pub(super) fn use_cauldron(&mut self, id: i32, world: usize, pos: BlockPos, state: u32, hand: i32) -> bool {
        let Some((held, level)) = content(state) else { return false };
        let Some((slot, Some(stack))) = self.hand_item(id, hand) else { return false };
        let item = item_name(&stack);
        let creative = self.players.get(&id).is_some_and(|p| p.game_mode == GameMode::Creative);
        let result = |name: &str| ItemStack::new(items::id(name).unwrap_or(0) as i32, 1);
        let water_bottle = item == "minecraft:potion" && super::effects::potion_of(&stack).as_deref() == Some("minecraft:water");

        // Filled from a bucket.
        if let Some((new, sound)) = match item {
            "minecraft:water_bucket" => Some((cauldron(Content::Water, 3), "minecraft:item.bucket.empty")),
            "minecraft:lava_bucket" => Some((cauldron(Content::Lava, 3), "minecraft:item.bucket.empty_lava")),
            "minecraft:powder_snow_bucket" => Some((cauldron(Content::PowderSnow, 3), "minecraft:item.bucket.empty_powder_snow")),
            _ => None,
        } {
            if !self.change_cauldron(world, pos, new, Some(id), "BUCKET_EMPTY", "minecraft:fluid_place") {
                self.resync_inventory(id);
                return true;
            }
            self.fill_container_item(id, slot, &stack, result("minecraft:bucket"), creative);
            self.play_sound(world, center(pos), sound, category::BLOCKS, 1.0, 1.0, None);
            self.award_stat(id, CUSTOM, "minecraft:fill_cauldron", 1);
            self.award_stat(id, "minecraft:used", item, 1);
            return true;
        }
        // Emptied into a bucket, when full.
        if item == "minecraft:bucket" {
            let (filled, sound) = match held {
                Content::Water => ("minecraft:water_bucket", "minecraft:item.bucket.fill"),
                Content::Lava => ("minecraft:lava_bucket", "minecraft:item.bucket.fill_lava"),
                Content::PowderSnow => ("minecraft:powder_snow_bucket", "minecraft:item.bucket.fill_powder_snow"),
                Content::Empty => return false,
            };
            if level != 3 {
                return false;
            }
            if !self.change_cauldron(world, pos, cauldron(Content::Empty, 0), Some(id), "BUCKET_FILL", "minecraft:fluid_pickup") {
                self.resync_inventory(id);
                return true;
            }
            self.fill_container_item(id, slot, &stack, result(filled), creative);
            self.play_sound(world, center(pos), sound, category::BLOCKS, 1.0, 1.0, None);
            self.award_stat(id, CUSTOM, "minecraft:use_cauldron", 1);
            self.award_stat(id, "minecraft:used", item, 1);
            return true;
        }
        // A water bottle adds a level.
        if water_bottle && (held == Content::Empty || held == Content::Water && level < 3) {
            if !self.change_cauldron(world, pos, cauldron(Content::Water, level + 1), Some(id), "BOTTLE_EMPTY", "minecraft:fluid_place") {
                self.resync_inventory(id);
                return true;
            }
            self.fill_container_item(id, slot, &stack, result("minecraft:glass_bottle"), creative);
            self.play_sound(world, center(pos), "minecraft:item.bottle.empty", category::BLOCKS, 1.0, 1.0, None);
            self.award_stat(id, CUSTOM, "minecraft:use_cauldron", 1);
            self.award_stat(id, "minecraft:used", item, 1);
            return true;
        }
        if held != Content::Water {
            return false;
        }
        // A glass bottle takes one.
        if item == "minecraft:glass_bottle" {
            if !self.change_cauldron(world, pos, lowered(held, level), Some(id), "BOTTLE_FILL", "minecraft:fluid_pickup") {
                self.resync_inventory(id);
                return true;
            }
            self.fill_container_item(id, slot, &stack, super::machines::water_bottle(), creative);
            self.play_sound(world, center(pos), "minecraft:item.bottle.fill", category::BLOCKS, 1.0, 1.0, None);
            self.award_stat(id, CUSTOM, "minecraft:use_cauldron", 1);
            self.award_stat(id, "minecraft:used", item, 1);
            return true;
        }
        self.wash(id, world, pos, level, slot, &stack)
    }

    /// Washing in a water cauldron: a dyed item loses its colour, a banner its last pattern,
    /// a coloured shulker box its colour. Each takes a level of water.
    fn wash(&mut self, id: i32, world: usize, pos: BlockPos, level: i32, slot: usize, stack: &ItemStack) -> bool {
        let item = item_name(stack);
        let water = lowered(Content::Water, level);
        let dyed = paper_data::registries::id("minecraft:data_component_type", "minecraft:dyed_color").map(|t| t as i32);
        let washable = paper_data::synced::tag("minecraft:item", "minecraft:cauldron_can_remove_dye").is_some_and(|t| t.contains(&stack.item));
        let mut washed = stack.clone();
        let (reason, stat) = if washable && washed.added.iter().any(|(t, _)| Some(*t) == dyed) {
            washed.added.retain(|(t, _)| Some(*t) != dyed);
            ("ARMOR_WASH", "minecraft:clean_armor")
        } else if item.ends_with("_banner") {
            let Some(mut layers) = super::stations::banner_layers(stack).filter(|l| !l.is_empty()) else { return false };
            layers.pop();
            washed.count = 1;
            super::stations::write_banner_layers(&mut washed, &layers);
            ("BANNER_WASH", "minecraft:clean_banner")
        } else if item.ends_with("_shulker_box") {
            washed.count = 1;
            washed.item = items::id("minecraft:shulker_box").unwrap_or(0) as i32;
            ("SHULKER_WASH", "minecraft:clean_shulker_box")
        } else {
            return false;
        };
        if !self.change_cauldron(world, pos, water, Some(id), reason, "minecraft:block_change") {
            self.resync_inventory(id);
            return true;
        }
        if reason == "ARMOR_WASH" {
            self.set_inventory_slot(id, slot, Slot(Some(washed)));
        } else {
            // One of the stack is washed; the clean one joins the inventory.
            let creative = self.players.get(&id).is_some_and(|p| p.game_mode == GameMode::Creative);
            if creative {
                if self.add_to_inventory(id, &washed) > 0 {
                    self.player_drop(id, Slot(Some(washed)), false);
                }
                self.resync_inventory(id);
            } else if stack.count == 1 {
                self.set_inventory_slot(id, slot, Slot(Some(washed)));
            } else {
                self.set_inventory_slot(id, slot, Slot(Some(stack.with_count(stack.count - 1))));
                if self.add_to_inventory(id, &washed) > 0 {
                    self.player_drop(id, Slot(Some(washed)), false);
                }
                self.resync_inventory(id);
            }
        }
        self.award_stat(id, CUSTOM, stat, 1);
        true
    }

    /// Rain or snow falling on a cauldron (`handlePrecipitation`): now and then it gains a
    /// level.
    pub(super) fn fill_cauldron_from_sky(&mut self, world: usize, pos: BlockPos) {
        if !self.worlds[world].weather.is_raining() {
            return;
        }
        let Some((held, level)) = self.worlds[world].block_at(pos.x, pos.y, pos.z).and_then(content) else { return };
        if held == Content::Lava || !self.has_precipitation(world, pos) {
            return;
        }
        let snow = self.cold_at(world, pos);
        let falls = if snow { Content::PowderSnow } else { Content::Water };
        if held != Content::Empty && (held != falls || level >= 3) || rand::thread_rng().gen::<f32>() >= if snow { 0.1 } else { 0.05 } {
            return;
        }
        self.change_cauldron(world, pos, cauldron(falls, level + 1), None, "NATURAL_FILL", "minecraft:block_change");
    }

    /// Whether an entity with the box `of` reaches into what the cauldron at `pos` holds.
    fn in_cauldron(state: u32, pos: BlockPos, of: &Aabb) -> bool {
        let Some((held, level)) = content(state) else { return false };
        let top = match held {
            Content::Empty => return false,
            Content::Lava => 15.0 / 16.0,
            _ => (6 + level * 3) as f64 / 16.0,
        };
        let (x, y, z) = (pos.x as f64, pos.y as f64, pos.z as f64);
        of.min.x < x + 0.875 && of.max.x > x + 0.125 && of.min.z < z + 0.875 && of.max.z > z + 0.125 && of.min.y < y + top && of.max.y > y + 0.25
    }

    /// A player or mob with the box `of` in the cauldron at `pos` (`entityInside`): water and
    /// powder snow put its fire out and lose a level, lava burns it.
    pub(super) fn inside_cauldron(&mut self, world: usize, id: i32, pos: BlockPos, of: &Aabb) {
        let Some(state) = self.worlds[world].block_at(pos.x, pos.y, pos.z).filter(|s| Self::in_cauldron(*s, pos, of)) else { return };
        let Some((held, level)) = content(state) else { return };
        if held == Content::Lava {
            if self.players.get(&id).is_some_and(|p| p.game_mode == GameMode::Creative || p.game_mode == GameMode::Spectator) {
                return;
            }
            if self.worlds[world].entities.get(&id).is_some_and(|e| e.info.fire_immune) {
                return;
            }
            self.set_on_fire(world, id, 300, events::Combuster::Block(pos));
            self.hurt_entity(world, id, Damage::new("minecraft:lava"), 4.0);
            return;
        }
        let burning = match self.players.get(&id) {
            Some(p) => p.fire_ticks > 0,
            None => self.worlds[world].entities.get(&id).and_then(|e| e.mob()).is_some_and(|m| m.living.fire_ticks > 0),
        };
        if !burning {
            return;
        }
        // Powder snow melts to water as it puts the fire out.
        if !self.change_cauldron(world, pos, lowered(Content::Water, level), Some(id), "EXTINGUISH", "minecraft:block_change") {
            return;
        }
        if let Some(p) = self.players.get_mut(&id) {
            p.fire_ticks = 0;
            p.metadata_dirty = true;
        } else if let Some(e) = self.worlds[world].entities.get_mut(&id) {
            if let Some(m) = e.mob_mut() {
                m.living.fire_ticks = 0;
                e.metadata_dirty = true;
            }
        }
    }

    /// The blocks a mob stands in that act on it: fire burns it and sets it alight
    /// (`BaseFireBlock.entityInside`), and cauldrons as for anything else.
    pub(super) fn mob_inside_blocks(&mut self, world: usize, id: i32) {
        let w = &self.worlds[world];
        let Some(e) = w.entities.get(&id).filter(|e| e.is_alive() && e.mob().is_some()) else { return };
        let (area, immune) = (e.bounding_box(), e.info.fire_immune);
        let b = area.inflate(-1.0e-5, -1.0e-5, -1.0e-5);
        let mut found: Vec<(BlockPos, &'static str)> = Vec::new();
        for y in b.min.y.floor() as i32..=b.max.y.floor() as i32 {
            for z in b.min.z.floor() as i32..=b.max.z.floor() as i32 {
                for x in b.min.x.floor() as i32..=b.max.x.floor() as i32 {
                    let Some(name) = w.block_at(x, y, z).map(|s| blocks::block_of_state(s).name) else { continue };
                    if matches!(name, "minecraft:fire" | "minecraft:soul_fire") || name.ends_with("_cauldron") {
                        found.push((BlockPos::new(x, y, z), name));
                    }
                }
            }
        }
        for (pos, name) in found {
            if name.ends_with("_cauldron") {
                self.inside_cauldron(world, id, pos, &area);
                continue;
            }
            if immune {
                continue;
            }
            // Catching fire asks plugins (`EntityCombustByBlockEvent`); burning on does not.
            let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
            let burning = e.mob_mut().map(|m| {
                let burning = m.living.fire_ticks > 0;
                if burning {
                    m.living.fire_ticks = m.living.fire_ticks.max(160);
                }
                burning
            });
            if burning == Some(false) {
                self.set_on_fire(world, id, 160, events::Combuster::Block(pos));
            }
            let amount = if name == "minecraft:soul_fire" { 2.0 } else { 1.0 };
            self.hurt_entity(world, id, Damage::new("minecraft:in_fire"), amount);
        }
    }
}
