//! What dispensers launch and place (`DispenseItemBehavior`): firework rockets, wind charges,
//! minecarts and shulker boxes. Each returns what stays of the used stack; a dispenser that
//! cannot do its thing keeps the item, unless vanilla drops it instead.

use super::Server;
use super::machines::Face;
use crate::world::entity::{Aabb, Entity, EntityKind, Vec3};
use paper_data::{blocks, items};
use paper_nbt::Tag;
use paper_protocol::codec::{BlockPos, Reader, WriteExt};
use paper_protocol::types::{ItemStack, Slot};
use rand::Rng;

fn one_less(stack: ItemStack) -> Option<ItemStack> {
    Some(stack.with_count(stack.count - 1))
}

impl Server {
    /// A rocket shot out of the front, flying straight (`FireworkRocketItem`'s
    /// `ProjectileItem` side: speed 0.5, little spread).
    pub(super) fn dispense_firework(&mut self, world: usize, pos: BlockPos, facing: Face, stack: ItemStack) -> Option<ItemStack> {
        let (dx, dy, dz) = facing.offset();
        let dir = Vec3::new(dx as f64, dy as f64, dz as f64);
        // Just outside the front (a rocket is a quarter block wide and tall).
        let mut at = Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.375, pos.z as f64 + 0.5).add(Vec3::new(dir.x * 0.62501, 0.0, dir.z * 0.62501));
        if dy != 0 {
            at.y = pos.y as f64 + if dy > 0 { 1.00001 } else { -0.25001 };
        }
        let Some(mut e) = self.new_firework(at, Slot(Some(stack.with_count(1))), None) else { return Some(stack) };
        let mut rng = rand::thread_rng();
        let mut noise = || (rng.gen::<f64>() - rng.gen::<f64>()) * 0.0172275;
        e.vel = Vec3::new(dir.x + noise(), dir.y + noise(), dir.z + noise()).scale(0.5);
        e.yaw = -(e.vel.x.atan2(e.vel.z).to_degrees()) as f32;
        e.pitch = -(e.vel.y.atan2(e.vel.horizontal_length()).to_degrees()) as f32;
        if let EntityKind::Firework(f) = &mut e.kind {
            f.shot_at_angle = true;
        }
        let id = self.spawn_entity(world, e);
        // Plugins may stop it (`ProjectileLaunchEvent`): the rocket stays in the dispenser.
        if !self.launch(world, id) {
            return Some(stack);
        }
        self.dispensed(world, pos, facing, 1004);
        one_less(stack)
    }

    /// A wind charge shot from a block out of the front (`WindChargeItem.asProjectile`).
    pub(super) fn dispense_wind_charge(&mut self, world: usize, pos: BlockPos, facing: Face, stack: ItemStack) -> Option<ItemStack> {
        let (dx, dy, dz) = facing.offset();
        let origin = Vec3::new(pos.x as f64 + 0.5 + dx as f64, pos.y as f64 + 0.5 + dy as f64, pos.z as f64 + 0.5 + dz as f64);
        let mut rng = rand::thread_rng();
        let mut wobble = |m: f64| m + (rng.gen::<f64>() - rng.gen::<f64>()) * 0.11485;
        let dir = Vec3::new(wobble(dx as f64), wobble(dy as f64), wobble(dz as f64));
        if self.spawn_thrown(world, super::wind::WIND_CHARGE, origin, dir, 1.0, 6.666_666_5, 0.0, Slot(Some(stack.with_count(1))), None).is_none() {
            return Some(stack);
        }
        self.dispensed(world, pos, facing, 1051);
        one_less(stack)
    }

    /// `MinecartDispenseItemBehavior`: a minecart on the rail in front (or on the rail one
    /// block down); with no rail there the item flies out.
    pub(super) fn dispense_minecart(&mut self, world: usize, pos: BlockPos, facing: Face, stack: ItemStack) -> Option<ItemStack> {
        let (dx, dy, dz) = facing.offset();
        let front = pos.offset(dx, dy, dz);
        let w = &self.worlds[world];
        let is_rail = |s: u32| blocks::block_of_state(s).name.ends_with("rail");
        let slope = |s: u32| blocks::property(s, "shape").is_some_and(|shape| shape.starts_with("ascending"));
        let here = w.block_at(front.x, front.y, front.z);
        let below = w.block_at(front.x, front.y - 1, front.z);
        let lift = match (here, below) {
            (Some(s), _) if is_rail(s) => Some(if slope(s) { 0.6 } else { 0.1 }),
            (Some(s), Some(b)) if blocks::is_air(s) && is_rail(b) => Some(if facing != Face::Down && slope(b) { -0.4 } else { -0.9 }),
            _ => None,
        };
        let name = items::get(stack.item as u32).map_or("", |i| i.name);
        let (Some(lift), Some(info)) = (lift, paper_data::entity_types::by_name(name)) else { return Some(self.drop_from(world, pos, facing, stack)) };
        let at = Vec3::new(pos.x as f64 + 0.5 + dx as f64 * 1.125, (pos.y + dy) as f64 + lift, pos.z as f64 + 0.5 + dz as f64 * 1.125);
        let mut e = Entity::new(self.next_entity_id(), info, at, super::minecarts::minecart_kind(name));
        e.custom_name = super::workstations::custom_name_of(&stack);
        let cart = self.spawn_entity(world, e);
        // Plugins may take it back (`VehicleCreateEvent`): the minecart stays in the dispenser.
        if !crate::plugins::events::on_vehicle_create(self, world, cart) {
            if let Some(e) = self.worlds[world].entities.get_mut(&cart) {
                e.removed = true;
            }
            return Some(stack);
        }
        self.dispensed(world, pos, facing, 1000);
        one_less(stack)
    }

    /// `ShulkerBoxDispenseBehavior`: the box is placed in front with its contents, opening
    /// away from the dispenser over air and upwards otherwise. It stays in the dispenser
    /// (which clicks) when there is no room.
    pub(super) fn dispense_shulker_box(&mut self, world: usize, pos: BlockPos, facing: Face, stack: ItemStack) -> Option<ItemStack> {
        let (dx, dy, dz) = facing.offset();
        let front = pos.offset(dx, dy, dz);
        let w = &self.worlds[world];
        let name = items::get(stack.item as u32).map_or("", |i| i.name);
        let below_is_air = w.block_at(front.x, front.y - 1, front.z).is_some_and(blocks::is_air);
        let opens = match facing {
            _ if !below_is_air => "up",
            Face::Down => "down",
            Face::Up => "up",
            Face::North => "north",
            Face::South => "south",
            Face::West => "west",
            Face::East => "east",
        };
        let room = w.in_bounds(front.y) && w.block_at(front.x, front.y, front.z).is_some_and(blocks::is_replaceable) && !self.block_obstructed(world, front);
        let state = blocks::default_state(name).and_then(|s| blocks::with_property(s, "facing", opens));
        let Some(state) = state.filter(|_| room) else {
            self.dispensed(world, pos, facing, 1001);
            return Some(stack);
        };
        if !self.set_block_and_update(world, front, state) {
            self.dispensed(world, pos, facing, 1001);
            return Some(stack);
        }
        self.fill_placed_shulker(world, front, &stack);
        self.play_sound(world, Vec3::new(front.x as f64 + 0.5, front.y as f64 + 0.5, front.z as f64 + 0.5), "minecraft:block.stone.place", super::survival::category::BLOCKS, 1.0, 0.8, None);
        self.dispensed(world, pos, facing, 1000);
        one_less(stack)
    }

    /// Whether a player or a solid-bodied entity is in the way of a full block at `pos`
    /// (`Level.isUnobstructed`).
    fn block_obstructed(&self, world: usize, pos: BlockPos) -> bool {
        let cell = Aabb::new(Vec3::new(pos.x as f64, pos.y as f64, pos.z as f64), Vec3::new(pos.x as f64 + 1.0, pos.y as f64 + 1.0, pos.z as f64 + 1.0));
        let player = self.players.values().any(|p| p.world == world && !p.dead && p.game_mode != crate::config::GameMode::Spectator && Aabb::of_entity(Vec3::new(p.loc.x, p.loc.y, p.loc.z), 0.6, 1.8).intersects(&cell));
        let w = &self.worlds[world];
        player
            || w.entities_in(&cell).into_iter().filter_map(|id| w.entities.get(&id)).any(|e| {
                let solid = matches!(e.kind, EntityKind::Mob(_) | EntityKind::Boat { .. } | EntityKind::Crystal { .. } | EntityKind::Tnt { .. } | EntityKind::FallingBlock { .. }) || e.info.name.ends_with("minecart");
                solid && !e.removed && e.bounding_box().intersects(&cell)
            })
    }

    /// A block with a block entity was placed from `stack`: what the item holds (the data,
    /// contents, name and loot table components) goes into the block entity.
    pub(super) fn fill_placed_shulker(&mut self, world: usize, pos: BlockPos, stack: &ItemStack) {
        let state = self.worlds[world].block_at(pos.x, pos.y, pos.z);
        let Some(state) = state.filter(|s| blocks::flags(*s) & blocks::FLAG_BLOCK_ENTITY != 0) else { return };
        let size = super::containers::storage_size(state);
        let component = |name: &str| {
            let ty = paper_data::registries::id("minecraft:data_component_type", name)? as i32;
            stack.added.iter().find(|(t, _)| *t == ty).map(|(_, data)| data.as_slice())
        };
        if let Some(data) = component("minecraft:block_entity_data") {
            self.apply_block_entity_data(world, pos, state, data);
        }
        if let Some(data) = component("minecraft:container").filter(|_| size > 0) {
            let mut items = container_contents(data);
            items.truncate(size);
            self.set_container_items(world, pos, &items);
        }
        let nbt = |name: &str| component(name).and_then(|data| Reader::new(data).nbt().ok().flatten());
        if let Some(name) = nbt("minecraft:custom_name") {
            self.set_block_entity_value(world, pos, "CustomName", name);
        }
        if let Some(Tag::Compound(loot)) = nbt("minecraft:container_loot").filter(|_| size > 0) {
            if let Some(table) = loot.string("loot_table") {
                self.set_block_entity_value(world, pos, "LootTable", Tag::String(table.to_owned()));
                self.set_block_entity_value(world, pos, "LootTableSeed", Tag::Long(loot.i64("seed").unwrap_or(0)));
            }
        }
    }

    /// `minecraft:block_entity_data`: a block entity type, then its tags. As in vanilla,
    /// the types only operators may set are left alone (anyone can be handed such an item);
    /// plugins set those through the placed block's state. Data of another type than the
    /// block's is not for it: clients in creative mode name the type themselves.
    fn apply_block_entity_data(&mut self, world: usize, pos: BlockPos, state: u32, data: &[u8]) {
        const OP_ONLY: [&str; 6] = ["command_block", "lectern", "sign", "hanging_sign", "mob_spawner", "trial_spawner"];
        let mut r = Reader::new(data);
        let Ok(ty) = r.varint() else { return };
        let Some(name) = u32::try_from(ty).ok().and_then(|ty| paper_data::registries::name("minecraft:block_entity_type", ty)) else { return };
        if OP_ONLY.contains(&name.trim_start_matches("minecraft:")) || crate::world::chunk::block_entity_type(blocks::block_of_state(state).name).as_deref() != Some(name) {
            return;
        }
        let Ok(Some(Tag::Compound(tags))) = r.nbt() else { return };
        for (key, value) in tags.iter() {
            // The server keeps a container's items in its own form, from the component above.
            if !matches!(key.as_str(), "id" | "x" | "y" | "z" | "Items") {
                self.set_block_entity_value(world, pos, key, value.clone());
            }
        }
    }
}

/// The slots of a `minecraft:container` component: a list of optional item templates (item,
/// count, component patch).
fn container_contents(data: &[u8]) -> Vec<Slot> {
    let mut r = Reader::new(data);
    let n = r.varint().unwrap_or(0).clamp(0, 256);
    let mut slots = Vec::new();
    for _ in 0..n {
        let Ok(present) = r.bool() else { break };
        if !present {
            slots.push(Slot::EMPTY);
            continue;
        }
        let (Ok(item), Ok(count)) = (r.varint(), r.varint()) else { break };
        // A stack has the same patch after its count and item.
        let mut as_stack = Vec::new();
        as_stack.put_varint(count);
        as_stack.put_varint(item);
        let header = as_stack.len();
        as_stack.extend_from_slice(r.peek());
        let mut s = Reader::new(&as_stack);
        let Ok(stack) = paper_compat::components::read_slot(&mut s) else {
            log::warn!("A shulker box item holds a stack that cannot be read; the rest of its contents is lost");
            break;
        };
        if r.take(as_stack.len() - s.remaining() - header).is_err() {
            break;
        }
        slots.push(Slot(stack));
    }
    slots
}
