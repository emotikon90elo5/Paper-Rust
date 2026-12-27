//! Blocks players use by hand: cakes and the candles on them, flower pots, bells and note
//! blocks, with their statistics and plugin events (vanilla's `CakeBlock`, `CandleBlock`,
//! `FlowerPotBlock`, `BellBlock`, `NoteBlock`). Cauldrons are in [`super::cauldrons`].

use super::player::{HOTBAR_START, OFFHAND_SLOT};
use super::stats::CUSTOM;
use super::survival::category;
use super::Server;
use crate::config::GameMode;
use crate::plugins::events;
use crate::world::block_updates::redstone;
use crate::world::entity::Vec3;
use paper_data::{blocks, items};
use paper_protocol::codec::{BlockPos, VarInt};
use paper_protocol::packets::play::{self, SoundRef};
use paper_protocol::types::{ItemStack, Slot};

/// The centre of a block.
pub(super) fn center(pos: BlockPos) -> Vec3 {
    Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)
}

pub(super) fn item_name(stack: &ItemStack) -> &'static str {
    items::get(stack.item as u32).map_or("", |i| i.name)
}

fn is_candle(block: &str) -> bool {
    block == "minecraft:candle" || block.ends_with("_candle")
}

fn is_candle_cake(block: &str) -> bool {
    block.ends_with("candle_cake")
}

/// The block a flower pot becomes with this item's plant in it (`FlowerPotBlock.POTTED_BY_CONTENT`).
fn potted(item: &str) -> Option<u32> {
    let plant = item.strip_prefix("minecraft:")?;
    let plant = match plant {
        "azalea" => "azalea_bush",
        "flowering_azalea" => "flowering_azalea_bush",
        other => other,
    };
    blocks::default_state(&format!("minecraft:potted_{plant}"))
}

/// The item in a potted plant's pot.
fn pot_content(block: &str) -> Option<i32> {
    let plant = block.strip_prefix("minecraft:potted_")?;
    let plant = plant.strip_suffix("_bush").unwrap_or(plant);
    items::id(&format!("minecraft:{plant}")).map(|i| i as i32)
}

/// Whether a hit on a bell's side rings it (`BellBlock.isProperHit`): `face` is the side hit,
/// `y` how high on the block.
fn rings_bell(state: u32, face: usize, y: f64) -> bool {
    // Not from above or below, nor on the yoke at the top.
    if face < 2 || y > 0.8124 {
        return false;
    }
    let facing_x = matches!(blocks::property(state, "facing"), Some("east" | "west"));
    let hit_x = face >= 4;
    match blocks::property(state, "attachment") {
        Some("floor") => facing_x == hit_x,
        Some("single_wall" | "double_wall") => facing_x != hit_x,
        _ => true,
    }
}

/// The face of a bell's `facing` property (0 down to 5 east).
fn facing_face(state: u32) -> usize {
    match blocks::property(state, "facing") {
        Some("south") => 3,
        Some("west") => 4,
        Some("east") => 5,
        _ => 2,
    }
}

impl Server {
    /// The slot of the hand a click used, and the item in it.
    pub(super) fn hand_item(&self, id: i32, hand: i32) -> Option<(usize, Option<ItemStack>)> {
        let p = self.players.get(&id)?;
        let slot = if hand == 1 { OFFHAND_SLOT } else { HOTBAR_START + p.held_slot as usize };
        Some((slot, p.inventory[slot].0.clone()))
    }

    /// Takes one item out of a slot, unless the player is in creative mode.
    pub(super) fn use_up_one(&mut self, id: i32, slot: usize) {
        let Some(p) = self.players.get(&id) else { return };
        if p.game_mode == GameMode::Creative {
            return;
        }
        let Some(stack) = p.inventory[slot].0.clone() else { return };
        let rest = if stack.count > 1 { Slot(Some(stack.with_count(stack.count - 1))) } else { Slot::EMPTY };
        self.set_inventory_slot(id, slot, rest);
    }

    /// A player right-clicks a cake, candle, flower pot, bell, cauldron or note block
    /// (`useItemOn`, then `useWithoutItem`). Sneaking with an item skips this, as for other
    /// blocks. Returns whether the block used the click.
    pub(super) fn use_usable_block(&mut self, id: i32, use_on: &play::UseItemOn) -> bool {
        let Some(p) = self.players.get(&id) else { return false };
        if p.game_mode == GameMode::Spectator || p.sneaking && !(p.held_item().is_empty() && p.inventory[OFFHAND_SLOT].is_empty()) {
            return false;
        }
        let (world, pos, hand) = (p.world, use_on.pos, use_on.hand.0);
        let Some(state) = self.worlds[world].block_at(pos.x, pos.y, pos.z) else { return false };
        let name = blocks::block_of_state(state).name;
        match name {
            "minecraft:cake" => self.use_cake(id, world, pos, state, hand),
            "minecraft:bell" => {
                if hand != 0 || !rings_bell(state, use_on.face.0 as usize, use_on.cursor_y as f64) {
                    return false;
                }
                if self.ring_bell(world, pos, Some(use_on.face.0 as usize), Some(id)) {
                    self.award_stat(id, CUSTOM, "minecraft:bell_ring", 1);
                }
                true
            }
            "minecraft:note_block" => {
                let used = self.use_block(id, use_on);
                if used {
                    self.award_stat(id, CUSTOM, "minecraft:tune_noteblock", 1);
                }
                used
            }
            "minecraft:flower_pot" => self.use_flower_pot(id, world, pos, hand, None),
            n if pot_content(n).is_some() => self.use_flower_pot(id, world, pos, hand, pot_content(n)),
            n if is_candle_cake(n) => self.use_candle_cake(id, world, pos, state, use_on),
            n if is_candle(n) => self.pinch_candle(id, world, pos, state, hand),
            n if n.ends_with("cauldron") => self.use_cauldron(id, world, pos, state, hand),
            _ => false,
        }
    }

    /// `CakeBlock`: a candle goes on a whole cake; else the player eats a slice.
    fn use_cake(&mut self, id: i32, world: usize, pos: BlockPos, state: u32, hand: i32) -> bool {
        let Some((slot, stack)) = self.hand_item(id, hand) else { return false };
        if let Some(stack) = stack.filter(|_| blocks::property(state, "bites") == Some("0")) {
            let name = item_name(&stack);
            if let Some(cake) = name.strip_prefix("minecraft:").filter(|_| is_candle(name)).and_then(|n| blocks::default_state(&format!("minecraft:{n}_cake"))) {
                self.use_up_one(id, slot);
                self.play_sound(world, center(pos), "minecraft:block.cake.add_candle", category::BLOCKS, 1.0, 1.0, None);
                self.set_block_and_update(world, pos, cake);
                self.game_event(world, "minecraft:block_change", center(pos), Some(id), Some(cake));
                self.award_stat(id, "minecraft:used", name, 1);
                return true;
            }
        }
        hand == 0 && self.eat_cake(id, world, pos, state)
    }

    /// `CakeBlock.eat`: 2 food and 0.4 saturation a slice, seven slices a cake. Plugins may
    /// change or stop the food (`FoodLevelChangeEvent`).
    fn eat_cake(&mut self, id: i32, world: usize, pos: BlockPos, state: u32) -> bool {
        let Some(p) = self.players.get(&id) else { return false };
        if p.game_mode != GameMode::Creative && p.food >= 20 {
            return false;
        }
        let old = p.food;
        self.award_stat(id, CUSTOM, "minecraft:eat_cake_slice", 1);
        if let Some(level) = events::on_food_level_change(self, id, (old + 2).min(20), None) {
            if let Some(p) = self.players.get_mut(&id) {
                let eaten = level - old;
                p.food = (p.food + eaten).clamp(0, 20);
                p.saturation = (p.saturation + eaten as f32 * 0.1 * 2.0).clamp(0.0, p.food as f32);
            }
            self.send_health_if_changed(id);
        }
        // Plugins may have changed the block meanwhile.
        if self.worlds[world].block_at(pos.x, pos.y, pos.z) != Some(state) {
            return true;
        }
        self.game_event(world, "minecraft:eat", center(pos), Some(id), None);
        let bites: u32 = blocks::property(state, "bites").and_then(|b| b.parse().ok()).unwrap_or(0);
        match blocks::with_property(state, "bites", &(bites + 1).to_string()) {
            Some(next) if bites < 6 => {
                self.set_block_and_update(world, pos, next);
            }
            _ => {
                self.remove_block(world, pos);
                self.game_event(world, "minecraft:block_destroy", center(pos), Some(id), Some(state));
            }
        }
        true
    }

    /// `CandleCakeBlock`: an empty hand on the candle puts it out; on the cake, a slice is
    /// eaten and the candle drops.
    fn use_candle_cake(&mut self, id: i32, world: usize, pos: BlockPos, state: u32, use_on: &play::UseItemOn) -> bool {
        let Some((_, stack)) = self.hand_item(id, use_on.hand.0) else { return false };
        if stack.as_ref().is_some_and(|s| matches!(item_name(s), "minecraft:flint_and_steel" | "minecraft:fire_charge")) {
            return false;
        }
        if use_on.cursor_y > 0.5 && stack.is_none() && blocks::property(state, "lit") == Some("true") {
            return self.pinch_candle(id, world, pos, state, use_on.hand.0);
        }
        if use_on.hand.0 != 0 {
            return false;
        }
        let Some(cake) = blocks::default_state("minecraft:cake") else { return false };
        // The slice is eaten from a whole cake, which the candle cake is.
        let Some(p) = self.players.get(&id) else { return false };
        if p.game_mode != GameMode::Creative && p.food >= 20 {
            return false;
        }
        self.drop_block_items(world, pos, state, None);
        self.set_block_and_update(world, pos, cake);
        self.eat_cake(id, world, pos, cake)
    }

    /// `AbstractCandleBlock.extinguish` with an empty hand.
    fn pinch_candle(&mut self, id: i32, world: usize, pos: BlockPos, state: u32, hand: i32) -> bool {
        let may_build = self.players.get(&id).is_some_and(|p| matches!(p.game_mode, GameMode::Survival | GameMode::Creative));
        if !may_build || self.hand_item(id, hand).is_none_or(|(_, s)| s.is_some()) || blocks::property(state, "lit") != Some("true") {
            return false;
        }
        let Some(out) = blocks::with_property(state, "lit", "false") else { return false };
        self.set_block_and_update(world, pos, out);
        self.play_sound(world, center(pos), "minecraft:block.candle.extinguish", category::BLOCKS, 1.0, 1.0, None);
        self.game_event(world, "minecraft:block_change", center(pos), Some(id), Some(out));
        true
    }

    /// `FlowerPotBlock`: a plant goes into an empty pot, and comes out of a full one. Plugins
    /// may stop either (`PlayerFlowerPotManipulateEvent`).
    fn use_flower_pot(&mut self, id: i32, world: usize, pos: BlockPos, hand: i32, content: Option<i32>) -> bool {
        let Some((slot, stack)) = self.hand_item(id, hand) else { return false };
        let plant = stack.as_ref().and_then(|s| potted(item_name(s)).map(|p| (s.clone(), p)));
        if let Some((stack, full)) = plant {
            // A full pot takes no second plant.
            if content.is_some() {
                return true;
            }
            if !events::on_flower_pot(self, id, pos, &stack.with_count(1), true) {
                self.resync_inventory(id);
                return true;
            }
            self.set_block_and_update(world, pos, full);
            self.game_event(world, "minecraft:block_change", center(pos), Some(id), Some(full));
            self.award_stat(id, CUSTOM, "minecraft:pot_flower", 1);
            self.use_up_one(id, slot);
            return true;
        }
        if hand != 0 {
            return false;
        }
        // An empty pot does nothing with an empty hand, or with anything that is no plant.
        let Some(item) = content else { return true };
        let taken = ItemStack::new(item, 1);
        if !events::on_flower_pot(self, id, pos, &taken, false) {
            return true;
        }
        let Some(empty) = blocks::default_state("minecraft:flower_pot") else { return false };
        if self.add_to_inventory(id, &taken) > 0 {
            self.player_drop(id, Slot(Some(taken)), false);
        }
        self.resync_inventory(id);
        self.set_block_and_update(world, pos, empty);
        self.game_event(world, "minecraft:block_change", center(pos), Some(id), Some(empty));
        true
    }

    /// `BellBlock.attemptToRing`: the bell at `pos` swings, struck on `face` (else along the way
    /// it faces), unless plugins stop it (`BellRingEvent`). Returns whether it rang.
    pub fn ring_bell(&mut self, world: usize, pos: BlockPos, face: Option<usize>, by: Option<i32>) -> bool {
        let Some(state) = self.worlds[world].block_at(pos.x, pos.y, pos.z).filter(|s| blocks::block_of_state(*s).name == "minecraft:bell") else { return false };
        let face = face.unwrap_or_else(|| facing_face(state));
        if !events::on_bell_ring(self, world, pos, face, by) {
            return false;
        }
        let block = blocks::block_id_of_state(state);
        self.send_near(world, pos, 64.0, None, &play::BlockEvent { pos, action: 1, param: face as u8, block: VarInt(block as i32) });
        self.play_sound(world, center(pos), "minecraft:block.bell.use", category::BLOCKS, 2.0, 1.0, None);
        self.game_event(world, "minecraft:block_change", center(pos), by, Some(state));
        true
    }

    /// A projectile of `owner`'s hit the block at `pos` on `face`, at `at` (`onProjectileHit`):
    /// a bell rings.
    pub(super) fn projectile_hits_block(&mut self, world: usize, pos: BlockPos, face: usize, at: Vec3, owner: Option<i32>) {
        let Some(state) = self.worlds[world].block_at(pos.x, pos.y, pos.z) else { return };
        if blocks::block_of_state(state).name != "minecraft:bell" || !rings_bell(state, face, at.y - pos.y as f64) {
            return;
        }
        let player = owner.filter(|o| self.players.contains_key(o));
        if self.ring_bell(world, pos, Some(face), owner) {
            if let Some(player) = player {
                self.award_stat(player, CUSTOM, "minecraft:bell_ring", 1);
            }
        }
    }

    /// A player punches a block in survival (`BlockState.attack`): a note block plays.
    pub(super) fn punch_block(&mut self, id: i32, pos: BlockPos) {
        let Some(p) = self.players.get(&id) else { return };
        if !matches!(p.game_mode, GameMode::Survival) {
            return;
        }
        let world = p.world;
        let Some(state) = self.worlds[world].block_at(pos.x, pos.y, pos.z).filter(|s| blocks::block_of_state(*s).name == "minecraft:note_block") else { return };
        redstone::play_note(&mut crate::world::block_updates::Level::new(&mut self.worlds[world]), state, pos);
        self.publish_block_updates(world);
        self.award_stat(id, CUSTOM, "minecraft:play_noteblock", 1);
    }

    /// A note block's sound, while plugins listen to it (`NotePlayEvent`): they may change the
    /// instrument and the note, or keep it silent.
    pub(super) fn play_note_for_plugins(&mut self, world: usize, pos: BlockPos, state: u32) {
        let instrument = blocks::property(state, "instrument").unwrap_or("harp");
        let note = blocks::property(state, "note").and_then(|n| n.parse().ok()).unwrap_or(0);
        let Some((instrument, note)) = events::on_note_play(self, world, pos, instrument, note) else { return };
        let block = blocks::block_id_of_state(state);
        self.send_near(world, pos, 64.0, None, &play::BlockEvent { pos, action: 0, param: 0, block: VarInt(block as i32) });
        let Some((sound, pitch)) = redstone::note_sound(&instrument, note) else { return };
        let sound = match paper_data::registries::id("minecraft:sound_event", &sound) {
            Some(i) => SoundRef::Id(i as i32),
            None => SoundRef::Named { name: sound, fixed_range: None },
        };
        let at = center(pos);
        let seed = rand::random::<i64>();
        self.send_near(world, pos, 48.0, None, &play::Sound { sound, category: category::RECORDS, x: at.x, y: at.y, z: at.z, volume: 3.0, pitch, seed });
    }

    /// Right-click tools on blocks, counted as used when they did something
    /// (`ItemStack.useOn`'s `ITEM_USED`).
    pub(super) fn use_tool_counted(&mut self, id: i32, use_on: &play::UseItemOn) -> bool {
        let Some((_, Some(stack))) = self.hand_item(id, use_on.hand.0) else { return self.use_tool_on_block(id, use_on) };
        let pos = use_on.pos;
        let before = self.players.get(&id).and_then(|p| self.worlds[p.world].block_at(pos.x, pos.y, pos.z));
        let used = self.use_tool_on_block(id, use_on);
        let after = self.players.get(&id).and_then(|p| self.worlds[p.world].block_at(pos.x, pos.y, pos.z));
        // Bone meal grows things that do not change the block clicked; a plugin stopping it
        // keeps the meal and counts nothing.
        let meal_kept = item_name(&stack) == "minecraft:bone_meal" && before == after && self.hand_item(id, use_on.hand.0).is_some_and(|(_, s)| s.as_ref() == Some(&stack)) && self.players.get(&id).is_some_and(|p| p.game_mode != GameMode::Creative);
        if used && !meal_kept {
            self.award_stat(id, "minecraft:used", item_name(&stack), 1);
        }
        used
    }
}
