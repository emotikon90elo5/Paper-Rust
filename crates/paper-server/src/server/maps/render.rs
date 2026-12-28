//! Drawing a held map from the world (`MapItem.update`), and the outline an explorer map
//! starts with (`MapItem.renderBiomePreviewMap`).
//!
//! Each time a map is drawn for a player, one pixel column in sixteen around them is drawn
//! again (and the column after one that changed), so a tick costs little. Drawing only reads
//! the world, so the maps of many players are drawn side by side on the tick pool.

use super::data::{Banner, MapData, SIDE};
use crate::world::chunk::{Chunk, ChunkPos};
use crate::world::World;
use paper_data::{blocks, map_colors, physics};
use paper_protocol::codec::BlockPos;

const DIRT: u8 = 10;
const STONE: u8 = 11;
const WATER: u8 = 12;
const COLOR_ORANGE: u8 = 15;
const COLOR_BROWN: u8 = 26;

/// `MapColor.Brightness` ids.
const LOW: u8 = 0;
const NORMAL: u8 = 1;
const HIGH: u8 = 2;
const LOWEST: u8 = 3;

fn packed(color: u8, brightness: u8) -> u8 {
    (color << 2) | brightness
}

/// What one drawing found.
#[derive(Default)]
pub struct Drawn {
    /// Pixels that are to change: x, y, packed colour.
    pub pixels: Vec<(u8, u8, u8)>,
    /// Marked banners that no longer stand as they were.
    pub gone_banners: Vec<String>,
}

/// The banner standing at a position, as a map marks it.
pub fn banner_at(world: &World, pos: BlockPos) -> Option<Banner> {
    let state = world.block_at(pos.x, pos.y, pos.z)?;
    let name = blocks::block_of_state(state).name.strip_prefix("minecraft:")?;
    let color = name.strip_suffix("_wall_banner").or_else(|| name.strip_suffix("_banner"))?;
    let chunk = world.chunks.get(&ChunkPos::of_block(pos.x, pos.z))?;
    let custom = chunk.block_entities.get(&(pos.y, (pos.z & 15) as u8, (pos.x & 15) as u8)).and_then(|e| e.get("CustomName")).cloned();
    Some(Banner::new(pos, color, custom))
}

fn state_at(chunk: &Chunk, x: i32, y: i32, z: i32) -> u32 {
    let rel = (y - chunk.min_y) as usize;
    chunk.sections.get(rel >> 4).map_or(0, |s| s.get((x & 15) as usize, rel & 15, (z & 15) as usize))
}

/// Colours in the order they were met, with how often.
struct Tally(Vec<(u8, u32)>);

impl Tally {
    fn add(&mut self, color: u8, count: u32) {
        match self.0.iter_mut().find(|(c, _)| *c == color) {
            Some((_, n)) => *n += count,
            None => self.0.push((color, count)),
        }
    }

    /// The most frequent, the one met first among equals.
    fn most(&self) -> u8 {
        self.0.iter().fold((0, 0), |best, &(c, n)| if n > best.1 { (c, n) } else { best }).0
    }
}

/// Draws the part of a map around a player that is due this time: `step` counts the
/// drawings for that player, and `ceiling` is set in a dimension with a roof (the Nether),
/// where only noise can be shown.
pub fn draw(world: &World, map: &MapData, x: f64, z: f64, step: u32, ceiling: bool) -> Drawn {
    let mut drawn = Drawn::default();
    let size = 1i32 << map.scale;
    let px = ((x - f64::from(map.center_x)).floor() as i32) / size + 64;
    let pz = ((z - f64::from(map.center_z)).floor() as i32) / size + 64;
    let mut radius = SIDE as i32 / size;
    if ceiling {
        radius /= 2;
    }
    let min_y = world.min_y;
    let mut tally = Tally(Vec::with_capacity(8));
    let mut changed = false;
    for ix in px - radius + 1..px + radius {
        if ix as u32 & 15 != step & 15 && !changed {
            continue;
        }
        changed = false;
        if !(0..SIDE as i32).contains(&ix) {
            continue;
        }
        let mut previous = 0.0f64;
        for iz in pz - radius - 1..pz + radius {
            if iz < -1 || iz >= SIDE as i32 {
                continue;
            }
            let distance = (ix - px) * (ix - px) + (iz - pz) * (iz - pz);
            let fringe = distance > (radius - 2) * (radius - 2);
            let bx = (map.center_x / size + ix - 64).wrapping_mul(size);
            let bz = (map.center_z / size + iz - 64).wrapping_mul(size);
            let Some(chunk) = world.chunks.get(&ChunkPos::of_block(bx, bz)) else { continue };
            tally.0.clear();
            let mut depth = 0i32;
            let mut height = 0.0f64;
            if ceiling {
                let mut n = bx.wrapping_add(bz.wrapping_mul(231_871));
                n = n.wrapping_mul(n).wrapping_mul(31_287_121).wrapping_add(n.wrapping_mul(11));
                if (n >> 20) & 1 == 0 {
                    tally.add(DIRT, 10);
                } else {
                    tally.add(STONE, 100);
                }
                height = 100.0;
            } else {
                for dx in 0..size {
                    for dz in 0..size {
                        let (cx, cz) = (bx + dx, bz + dz);
                        let mut y = chunk.surface_y((cx & 15) as usize, (cz & 15) as usize);
                        let color;
                        if y <= min_y {
                            color = STONE; // bedrock
                        } else {
                            let mut state;
                            loop {
                                y -= 1;
                                state = state_at(chunk, cx, y, cz);
                                if map_colors::of_state(state) != 0 || y <= min_y {
                                    break;
                                }
                            }
                            let mut seen = map_colors::of_state(state);
                            if y > min_y && blocks::has_fluid(state) {
                                let mut below = y - 1;
                                loop {
                                    let under = state_at(chunk, cx, below, cz);
                                    below -= 1;
                                    depth += 1;
                                    if below <= min_y || !blocks::has_fluid(under) {
                                        break;
                                    }
                                }
                                // A block with fluid and no full top shows the fluid.
                                if !physics::is_face_sturdy(state, 1) {
                                    let lava = blocks::block_of_state(state).name == "minecraft:lava";
                                    let fluid = if lava { "minecraft:lava" } else { "minecraft:water" };
                                    seen = blocks::default_state(fluid).map_or(seen, map_colors::of_state);
                                }
                            }
                            color = seen;
                        }
                        if !map.banners.is_empty() {
                            for (key, banner) in &map.banners {
                                if banner.pos.x == cx && banner.pos.z == cz && banner_at(world, banner.pos).as_ref() != Some(banner) {
                                    drawn.gone_banners.push(key.clone());
                                }
                            }
                        }
                        height += f64::from(y) / f64::from(size * size);
                        tally.add(color, 1);
                    }
                }
            }
            depth /= size * size;
            let color = tally.most();
            let odd = (ix + iz) & 1;
            let brightness = if color == WATER {
                let shade = f64::from(depth) * 0.1 + f64::from(odd) * 0.2;
                if shade < 0.5 {
                    HIGH
                } else if shade > 0.9 {
                    LOW
                } else {
                    NORMAL
                }
            } else {
                let slope = (height - previous) * 4.0 / f64::from(size + 4) + (f64::from(odd) - 0.5) * 0.4;
                if slope > 0.6 {
                    HIGH
                } else if slope < -0.6 {
                    LOW
                } else {
                    NORMAL
                }
            };
            previous = height;
            if iz < 0 || distance >= radius * radius || fringe && odd == 0 {
                continue;
            }
            let pixel = packed(color, brightness);
            if map.color(ix as usize, iz as usize) != pixel {
                drawn.pixels.push((ix as u8, iz as u8, pixel));
                changed = true;
            }
        }
    }
    drawn
}

/// The sea and coasts of the biomes a fresh explorer map covers: `watery` says whether the
/// biome at a block column is drawn as water.
pub fn biome_preview(map: &mut MapData, mut watery: impl FnMut(i32, i32) -> bool) {
    let size = 1i32 << map.scale;
    let left = map.center_x / size - 64;
    let top = map.center_z / size - 64;
    let mut water = vec![false; SIDE * SIDE];
    for z in 0..SIDE as i32 {
        for x in 0..SIDE as i32 {
            water[z as usize * SIDE + x as usize] = watery((left + x).wrapping_mul(size), (top + z).wrapping_mul(size));
        }
    }
    let at = |x: usize, z: usize| water[z * SIDE + x];
    for x in 1..SIDE - 1 {
        for z in 1..SIDE - 1 {
            let neighbors = (x - 1..=x + 1).flat_map(|nx| (z - 1..=z + 1).map(move |nz| (nx, nz))).filter(|&(nx, nz)| (nx, nz) != (x, z) && at(nx, nz)).count();
            let mut brightness = LOWEST;
            let mut color = 0;
            if at(x, z) {
                color = COLOR_ORANGE;
                if neighbors > 7 && z % 2 == 0 {
                    let wave = (x as i32 + ((z as f32).sin() * 7.0) as i32) / 8 % 5;
                    brightness = match wave {
                        0 | 4 => LOW,
                        1 | 3 => NORMAL,
                        2 => HIGH,
                        _ => brightness,
                    };
                } else if neighbors > 7 {
                    color = 0;
                } else if neighbors > 5 {
                    brightness = NORMAL;
                } else if neighbors > 1 {
                    brightness = LOW;
                }
            } else if neighbors > 0 {
                color = COLOR_BROWN;
                brightness = if neighbors > 3 { NORMAL } else { LOWEST };
            }
            if color != 0 {
                map.set_color(x, z, packed(color, brightness));
            }
        }
    }
}
