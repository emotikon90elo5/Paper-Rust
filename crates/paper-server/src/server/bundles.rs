//! Bundles (vanilla's `BundleItem` and `BundleContents`): filling and emptying them by left
//! and right clicks in windows, the item picked in one (`ServerboundSelectBundleItemPacket`)
//! and emptying one by using it.
//!
//! The contents are the item's `minecraft:bundle_contents` component. Weights are exact
//! fractions of a full bundle. A bundle whose contents cannot be read is left alone.

use super::entities::{max_stack, same_item};
use super::menu::{Menu, SlotKind};
use super::player::{HOTBAR_START, OFFHAND_SLOT};
use super::survival::category;
use super::Server;
use crate::world::entity::Vec3;
use paper_compat::components::{read_templates, write_templates};
use paper_data::items;
use paper_protocol::codec::{Reader, VarInt};
use paper_protocol::types::{ItemStack, Slot};
use rand::Rng;

pub const INSERT: &str = "minecraft:item.bundle.insert";
pub const INSERT_FAIL: &str = "minecraft:item.bundle.insert_fail";
pub const REMOVE_ONE: &str = "minecraft:item.bundle.remove_one";
const DROP_CONTENTS: &str = "minecraft:item.bundle.drop_contents";

/// How long a bundle can be used (`getUseDuration`), how long after the first item the next
/// one falls out, and how often after that.
pub const USE_TICKS: i32 = 200;
const AFTER_FIRST: i32 = 10;
const BETWEEN: i32 = 2;

/// How deep items holding items may go into a bundle. (Items nested more than 16 deep cannot
/// be read back, and a bundle may yet go into a shulker box.)
const MAX_DEPTH: usize = 10;

/// The item picked in a bundle: in which window slot, what the bundle held then, and which.
#[derive(Clone, Debug)]
pub struct Selection {
    pub window: i32,
    pub slot: usize,
    pub bundle: ItemStack,
    pub index: usize,
}

pub fn is_bundle(stack: &ItemStack) -> bool {
    items::get(stack.item as u32).is_some_and(|i| i.name.ends_with("bundle"))
}

fn component_id(name: &str) -> Option<i32> {
    paper_data::registries::id("minecraft:data_component_type", name).map(|i| i as i32)
}

fn component<'a>(stack: &'a ItemStack, name: &str) -> Option<&'a [u8]> {
    let ty = component_id(name)?;
    stack.added.iter().find(|(t, _)| *t == ty).map(|(_, d)| d.as_slice())
}

/// What a bundle holds, first the one put in last. `None` if it is no single bundle whose
/// contents can be read: it is then not changed.
pub fn contents(stack: &ItemStack) -> Option<Vec<ItemStack>> {
    if !is_bundle(stack) || component_id("minecraft:bundle_contents").is_some_and(|ty| stack.removed.contains(&ty)) {
        return None;
    }
    match component(stack, "minecraft:bundle_contents") {
        Some(data) => read_templates(data).ok(),
        None => Some(Vec::new()),
    }
}

fn set_contents(stack: &mut ItemStack, items: &[ItemStack]) {
    let Some(ty) = component_id("minecraft:bundle_contents") else { return };
    let at = stack.added.iter().position(|(t, _)| *t == ty);
    match at {
        Some(at) if items.is_empty() => {
            stack.added.remove(at);
        }
        Some(at) => stack.added[at].1 = write_templates(items),
        None if !items.is_empty() => stack.added.push((ty, write_templates(items))),
        None => {}
    }
}

/// A share of a full bundle. Sums too fine to hold count as more than any bundle takes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Weight(u128, u128);

impl Weight {
    const FULL: Weight = Weight(1, 1);
    const OVER: Weight = Weight(u64::MAX as u128, 1);

    fn gcd(a: u128, b: u128) -> u128 {
        if b == 0 {
            a
        } else {
            Self::gcd(b, a % b)
        }
    }

    fn add(self, other: Weight) -> Weight {
        let shared = Self::gcd(self.1, other.1);
        let sum = || {
            let den = self.1.checked_mul(other.1 / shared)?;
            let num = self.0.checked_mul(other.1 / shared)?.checked_add(other.0.checked_mul(self.1 / shared)?)?;
            let by = Self::gcd(num, den).max(1);
            Some(Weight(num / by, den / by))
        };
        sum().filter(|w| w.0 / w.1 < u64::MAX as u128).unwrap_or(Self::OVER)
    }

    fn times(self, n: i32) -> Weight {
        self.0.checked_mul(n.max(0) as u128).map_or(Self::OVER, |num| Weight(num, self.1))
    }

    /// How many of `item` weight fit beside `self`.
    fn room_for(self, item: Weight) -> i32 {
        if self.0 >= self.1 || item.0 == 0 {
            return 0;
        }
        let free = self.1 - self.0;
        match (free.checked_mul(item.1), self.1.checked_mul(item.0)) {
            (Some(a), Some(b)) => (a / b).min(i32::MAX as u128) as i32,
            _ => 0,
        }
    }
}

/// The largest stack of an item, as its own component may say.
fn stack_limit(stack: &ItemStack) -> u128 {
    let own = component(stack, "minecraft:max_stack_size").and_then(|d| Reader::new(d).varint().ok());
    own.unwrap_or_else(|| max_stack(stack)).max(1) as u128
}

/// `BundleContents.getWeight`: of one item.
fn weight(stack: &ItemStack, depth: usize) -> Weight {
    if depth > 16 {
        return Weight::OVER;
    }
    if is_bundle(stack) {
        let Some(inside) = contents(stack) else { return Weight::FULL };
        return Weight(1, 16).add(total(&inside, depth + 1));
    }
    if component(stack, "minecraft:bees").is_some_and(|d| d != [0]) {
        return Weight::FULL;
    }
    Weight(1, stack_limit(stack))
}

fn total(items: &[ItemStack], depth: usize) -> Weight {
    items.iter().fold(Weight(0, 1), |sum, s| sum.add(weight(s, depth).times(s.count)))
}

/// How many levels of items an item holds.
fn nesting(stack: &ItemStack, depth: usize) -> usize {
    if depth > MAX_DEPTH {
        return depth;
    }
    let mut inside: Vec<ItemStack> = Vec::new();
    for name in ["minecraft:bundle_contents", "minecraft:charged_projectiles"] {
        if let Some(data) = component(stack, name) {
            match read_templates(data) {
                Ok(items) => inside.extend(items),
                Err(_) => return MAX_DEPTH + 1,
            }
        }
    }
    if let Some(data) = component(stack, "minecraft:container") {
        match crate::plugins::nested_items::read_container(data) {
            Ok(slots) => inside.extend(slots.into_iter().filter_map(|s| s.0)),
            Err(_) => return MAX_DEPTH + 1,
        }
    }
    inside.iter().map(|s| nesting(s, depth + 1) + 1).max().unwrap_or(0)
}

/// `Mutable.tryInsert`: moves as much of `from` as fits into the contents (to the front),
/// taking no more than `most`. Returns how many went in.
fn insert(inside: &mut Vec<ItemStack>, from: &ItemStack, most: i32) -> i32 {
    if from.count <= 0 || super::shulkers::is_shulker_item(from) || nesting(from, 0) >= MAX_DEPTH {
        return 0;
    }
    let n = from.count.min(most).min(total(inside, 0).room_for(weight(from, 0))).max(0);
    if n == 0 {
        return 0;
    }
    let same = inside.iter().position(|s| max_stack(s) > 1 && same_item(s, from));
    match same {
        Some(i) => {
            let mut there = inside.remove(i);
            there.count += n;
            inside.insert(0, there);
        }
        // (A list of templates is read back up to 256 long; full bundles hold 64 at most.)
        None if inside.len() < 64 => inside.insert(0, from.with_count(n)),
        None => return 0,
    }
    n
}

/// Takes out the picked item, else the first.
fn remove_one(inside: &mut Vec<ItemStack>, picked: Option<usize>) -> Option<ItemStack> {
    if inside.is_empty() {
        return None;
    }
    let at = picked.filter(|i| *i < inside.len()).unwrap_or(0);
    Some(inside.remove(at))
}

fn take(slot: &mut Slot, n: i32) {
    if let Some(stack) = slot.0.as_mut() {
        stack.count -= n;
        if stack.count <= 0 {
            *slot = Slot::EMPTY;
        }
    }
}

impl Menu<'_> {
    /// The bundle behaviour of a left or right click on slot `i` (`tryItemClickBehaviourOverride`):
    /// `None` if the click is an ordinary one, else the sound it makes (if it did anything).
    pub(super) fn bundle_click(&mut self, i: usize, right: bool) -> Option<Option<&'static str>> {
        if matches!(self.layout.kinds[i], SlotKind::CraftResult | SlotKind::Output | SlotKind::Locked) {
            return None;
        }
        // The bundle on the cursor (`overrideStackedOnOther`).
        if let Some(bundle) = self.carried.0.clone().filter(|b| b.count == 1) {
            if let Some(mut inside) = contents(&bundle) {
                if !right && !self.slots[i].is_empty() {
                    let there = self.slots[i].0.clone().unwrap();
                    let whole = inside.clone();
                    let mut n = insert(&mut inside, &there, there.count);
                    // A slot that takes its item back no longer gives it up only whole.
                    if n < there.count && !self.may_place(i, &self.slots[i]) {
                        inside = whole;
                        n = 0;
                    }
                    take(&mut self.slots[i], n);
                    let mut changed = bundle;
                    set_contents(&mut changed, &inside);
                    *self.carried = Slot(Some(changed));
                    return Some(Some(if n > 0 { INSERT } else { INSERT_FAIL }));
                }
                if right && self.slots[i].is_empty() {
                    let Some(out) = remove_one(&mut inside, None) else { return Some(None) };
                    let item = Slot(Some(out.clone()));
                    let n = if self.may_place(i, &item) { out.count.min(self.slot_limit(i, &out)) } else { 0 };
                    if n > 0 {
                        self.slots[i] = Slot(Some(out.with_count(n)));
                    }
                    // What the slot does not take goes back in.
                    if n < out.count {
                        inside.insert(0, out.with_count(out.count - n));
                    }
                    let mut changed = bundle;
                    set_contents(&mut changed, &inside);
                    *self.carried = Slot(Some(changed));
                    return Some((n > 0).then_some(REMOVE_ONE));
                }
            }
        }
        // The bundle in the slot (`overrideOtherStackedOnMe`).
        let bundle = self.slots[i].0.clone().filter(|b| b.count == 1)?;
        let mut inside = contents(&bundle)?;
        let carried = self.carried.0.clone();
        let sound = match (carried, right) {
            (Some(held), false) => {
                let n = if self.may_place(i, &self.slots[i]) { insert(&mut inside, &held, held.count) } else { 0 };
                take(self.carried, n);
                Some(if n > 0 { INSERT } else { INSERT_FAIL })
            }
            (None, true) => {
                let out = if self.may_place(i, &self.slots[i]) { remove_one(&mut inside, self.picked) } else { None };
                out.map(|out| {
                    *self.carried = Slot(Some(out));
                    REMOVE_ONE
                })
            }
            _ => return None,
        };
        let mut changed = bundle;
        set_contents(&mut changed, &inside);
        self.slots[i] = Slot(Some(changed));
        Some(sound)
    }
}

impl Server {
    /// Plays a bundle's sound for those near `id` (its own client plays it itself).
    pub(super) fn bundle_sound(&self, id: i32, sound: &str) {
        let Some(p) = self.players.get(&id) else { return };
        let pitch = 0.8 + rand::thread_rng().gen::<f32>() * 0.4;
        self.play_sound(p.world, Vec3::new(p.loc.x, p.loc.y, p.loc.z), sound, category::PLAYERS, 0.8, pitch, Some(id));
    }

    /// The client scrolled to an item of the bundle in slot `slot` of the open window
    /// (`setSelectedBundleItemIndex`). Anything out of range picks nothing.
    pub(super) fn handle_select_bundle_item(&mut self, id: i32, slot: VarInt, index: VarInt) {
        let Some((_, slots)) = self.menu_slots(id) else { return };
        let Some(p) = self.players.get_mut(&id) else { return };
        let window = p.open_menu.as_ref().map_or(0, |m| m.window_id);
        let Ok(at) = usize::try_from(slot.0) else { return };
        let Some(bundle) = slots.get(at).and_then(|s| s.0.clone()) else { return };
        let Some(inside) = contents(&bundle) else { return };
        let before = p.bundle_selection.take();
        let again = before.is_some_and(|s| s.window == window && s.slot == at && s.bundle == bundle && s.index as i64 == index.0 as i64);
        if let Some(index) = usize::try_from(index.0).ok().filter(|i| *i < inside.len() && !again) {
            p.bundle_selection = Some(Selection { window, slot: at, bundle, index });
        }
    }

    /// The item picked in the bundle now in slot `slot` of window `window`.
    pub(super) fn picked_in_bundle(&self, id: i32, window: i32, slot: usize, there: &Slot) -> Option<usize> {
        let s = self.players.get(&id)?.bundle_selection.as_ref()?;
        (s.window == window && s.slot == slot && there.0.as_ref() == Some(&s.bundle)).then_some(s.index)
    }

    /// Using a bundle: while the button is held, what it holds is thrown out one stack at a
    /// time (`BundleItem.onUseTick`). `remaining`: the use ticks left.
    pub(super) fn tick_using_bundle(&mut self, id: i32, hand: u8, remaining: i32) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let slot = if hand == 1 { OFFHAND_SLOT } else { HOTBAR_START + p.held_slot as usize };
        if remaining <= 1 {
            p.using_item = None;
            p.metadata_dirty = true;
        } else {
            p.using_item = Some((hand, remaining - 1));
        }
        if !(remaining == USE_TICKS || remaining < USE_TICKS - AFTER_FIRST && remaining % BETWEEN == 0) {
            return;
        }
        let Some(mut bundle) = p.inventory[slot].0.clone().filter(|b| b.count == 1) else { return };
        let Some(mut inside) = contents(&bundle) else { return };
        // The picked item first, if the hand's slot has one picked.
        let picked = self.picked_in_bundle(id, 0, slot, &Slot(Some(bundle.clone())));
        let Some(out) = remove_one(&mut inside, picked) else { return };
        set_contents(&mut bundle, &inside);
        let name = items::get(bundle.item as u32).map_or("", |i| i.name);
        if let Some(p) = self.players.get_mut(&id) {
            p.bundle_selection = None;
        }
        self.set_inventory_slot(id, slot, Slot(Some(bundle)));
        self.bundle_sound(id, DROP_CONTENTS);
        self.award_stat(id, "minecraft:used", name, 1);
        // Last: it runs plugins.
        self.player_drop(id, Slot(Some(out)), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(name: &str, count: i32) -> ItemStack {
        ItemStack::new(items::id(name).unwrap() as i32, count)
    }

    #[test]
    fn weights_add_up_to_one_bundle() {
        let mut inside = Vec::new();
        assert_eq!(insert(&mut inside, &stack("minecraft:stone", 40), 40), 40);
        // Ender pearls stack to 16: each weighs four stones.
        assert_eq!(insert(&mut inside, &stack("minecraft:ender_pearl", 16), 16), 6);
        assert_eq!(insert(&mut inside, &stack("minecraft:stone", 1), 1), 0);
        assert_eq!(remove_one(&mut inside, None).unwrap().count, 6);
        assert_eq!(insert(&mut inside, &stack("minecraft:iron_sword", 1), 1), 0);
        assert_eq!(insert(&mut inside, &stack("minecraft:stone", 64), 64), 24);
        assert_eq!(inside.len(), 1);
    }

    #[test]
    fn bundles_go_in_only_so_deep_and_boxes_not_at_all() {
        assert_eq!(insert(&mut Vec::new(), &stack("minecraft:shulker_box", 1), 1), 0);
        let mut bundle = stack("minecraft:bundle", 1);
        let mut depth = 0;
        loop {
            let mut outer = Vec::new();
            if insert(&mut outer, &bundle, 1) == 0 {
                break;
            }
            let mut next = stack("minecraft:bundle", 1);
            set_contents(&mut next, &outer);
            assert_eq!(contents(&next).unwrap(), outer, "read back at depth {depth}");
            bundle = next;
            depth += 1;
            assert!(depth <= MAX_DEPTH);
        }
        assert!(depth >= 8);
    }
}
