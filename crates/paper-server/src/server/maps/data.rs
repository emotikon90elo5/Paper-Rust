//! What a map holds (vanilla's `MapItemSavedData`): its colours, the markers on it, who is
//! looking at it and what of it they have not been sent yet; and how it is kept in
//! `data/minecraft/maps/<id>.dat`.

use paper_nbt::{Compound, Tag};
use paper_protocol::codec::BlockPos;
use paper_protocol::packets::play::{MapDecoration, MapItemData, MapPatch};

/// A map's side in pixels.
pub const SIDE: usize = 128;
/// Pixels of a map.
pub const PIXELS: usize = SIDE * SIDE;
/// The most markers that count (players, banners, frames) a map takes before it refuses
/// more banners.
const MARKER_LIMIT: i32 = 256;

/// Dye names in id order, as banners on a map are coloured.
const DYES: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
];

pub fn decoration_type(name: &str) -> i32 {
    paper_data::registries::id("minecraft:map_decoration_type", name).map_or(0, |i| i as i32)
}

fn decoration_name(kind: i32) -> &'static str {
    paper_data::registries::name("minecraft:map_decoration_type", kind.max(0) as u32).unwrap_or("minecraft:player")
}

/// Whether a kind of marker counts towards the limit (`MapDecorationType.trackCount`):
/// players, frames, banners and plain markers do, explorers' targets do not.
fn counts(kind: i32) -> bool {
    let name = decoration_name(kind).trim_start_matches("minecraft:");
    name == "frame" || name.starts_with("player") || name.starts_with("banner_") || name == "red_marker" || name == "blue_marker"
}

/// A banner marked on a map.
#[derive(Clone, Debug, PartialEq)]
pub struct Banner {
    pub pos: BlockPos,
    /// The dye's name.
    pub color: &'static str,
    /// The banner's custom name, a component in NBT form.
    pub name: Option<Tag>,
}

impl Banner {
    pub fn new(pos: BlockPos, color: &str, name: Option<Tag>) -> Banner {
        Banner { pos, color: DYES.iter().find(|d| **d == color).copied().unwrap_or("white"), name }
    }

    pub fn key(&self) -> String {
        format!("banner-{},{},{}", self.pos.x, self.pos.y, self.pos.z)
    }

    fn decoration(&self) -> i32 {
        decoration_type(&format!("minecraft:banner_{}", self.color))
    }
}

/// An item frame that shows a map, marked on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub pos: BlockPos,
    pub rotation: i32,
    pub entity_id: i32,
}

impl Frame {
    pub fn key(&self) -> String {
        frame_key(self.pos)
    }
}

pub fn frame_key(pos: BlockPos) -> String {
    format!("frame-{},{},{}", pos.x, pos.y, pos.z)
}

/// A rectangle of pixels not sent yet, corners included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dirty {
    min_x: u8,
    min_y: u8,
    max_x: u8,
    max_y: u8,
}

/// One player looking at a map (`MapItemSavedData.HoldingPlayer`).
#[derive(Clone, Debug)]
pub struct Holder {
    pub player: i32,
    /// How many times the map was drawn for this player: each time draws another column in
    /// sixteen.
    pub step: u32,
    dirty: Option<Dirty>,
    dirty_decorations: bool,
    tick: u32,
    /// Until when the player is kept for seeing the map in an item frame.
    pub framed_until: u64,
    /// What plugins' renderers drew for the player, and what was sent of it all.
    plugin: Option<Box<PluginSent>>,
}

/// What plugin renderers show one player: pixels over the map's (255: none) and markers.
#[derive(Clone, Debug)]
pub struct PluginDrawing {
    pub pixels: Vec<u8>,
    pub cursors: Vec<MapDecoration>,
}

#[derive(Clone, Debug)]
struct PluginSent {
    drawing: PluginDrawing,
    colors: Vec<u8>,
    markers: Option<Vec<MapDecoration>>,
}

impl Holder {
    fn new(player: i32) -> Holder {
        // Everything is new to a new viewer.
        let all = Dirty { min_x: 0, min_y: 0, max_x: (SIDE - 1) as u8, max_y: (SIDE - 1) as u8 };
        Holder { player, step: 0, dirty: Some(all), dirty_decorations: true, tick: 0, framed_until: 0, plugin: None }
    }
}

#[derive(Clone, Debug)]
pub struct MapData {
    pub scale: u8,
    pub center_x: i32,
    pub center_z: i32,
    /// The dimension's id (`minecraft:overworld`), or what the file named.
    pub dimension: String,
    pub tracking_position: bool,
    pub unlimited_tracking: bool,
    pub locked: bool,
    pub colors: Box<[u8]>,
    /// Banners marked on the map, by [`Banner::key`].
    pub banners: Vec<(String, Banner)>,
    pub frames: Vec<(String, Frame)>,
    /// The markers as they are now, by key, in the order they appeared.
    pub decorations: Vec<(String, MapDecoration)>,
    counted: i32,
    pub holders: Vec<Holder>,
    /// Changed since it was last saved.
    pub dirty: bool,
    /// The compound the map was read from, so that what this server does not know of is
    /// saved again; the banners and frames it could not read among it.
    extra: Compound,
    unread_banners: Vec<Tag>,
    unread_frames: Vec<Tag>,
}

/// `(byte)` of a map coordinate (`clampMapCoordinate`).
pub fn clamp_coordinate(v: f32) -> i8 {
    if v <= -63.0 {
        -128
    } else if v >= 63.0 {
        127
    } else {
        (f64::from(v * 2.0) + 0.5) as i32 as i8
    }
}

/// The corner-to-corner centre of the map of a scale that holds a block (`createFresh`).
pub fn center_for(x: f64, z: f64, scale: u8) -> (i32, i32) {
    let side = 128 << scale;
    let cell = |v: f64| ((v + 64.0) / f64::from(side)).floor() as i32;
    let center = |c: i32| c.saturating_mul(side).saturating_add(side / 2 - 64);
    (center(cell(x)), center(cell(z)))
}

impl MapData {
    pub fn new(dimension: &str, center: (i32, i32), scale: u8, tracking_position: bool, unlimited_tracking: bool, locked: bool) -> MapData {
        MapData {
            scale: scale.min(4),
            center_x: center.0,
            center_z: center.1,
            dimension: dimension.to_owned(),
            tracking_position,
            unlimited_tracking,
            locked,
            colors: vec![0; PIXELS].into_boxed_slice(),
            banners: Vec::new(),
            frames: Vec::new(),
            decorations: Vec::new(),
            counted: 0,
            holders: Vec::new(),
            dirty: true,
            extra: Compound::new(),
            unread_banners: Vec::new(),
            unread_frames: Vec::new(),
        }
    }

    /// The copy a locked map is (`locked()`): the same picture and markers, drawn no more.
    pub fn locked_copy(&self) -> MapData {
        let mut copy = MapData::new(&self.dimension, (self.center_x, self.center_z), self.scale, self.tracking_position, self.unlimited_tracking, true);
        copy.colors.copy_from_slice(&self.colors);
        copy.banners = self.banners.clone();
        copy.decorations = self.decorations.clone();
        copy.counted = self.counted;
        copy
    }

    /// An empty map of the next scale around the same place (`scaled()`).
    pub fn scaled_copy(&self) -> MapData {
        let scale = (self.scale + 1).min(4);
        let center = center_for(f64::from(self.center_x), f64::from(self.center_z), scale);
        MapData::new(&self.dimension, center, scale, self.tracking_position, self.unlimited_tracking, false)
    }

    // --- colours ---------------------------------------------------------------------------

    pub fn color(&self, x: usize, y: usize) -> u8 {
        self.colors[x + y * SIDE]
    }

    /// `setColor`: sets a pixel and remembers to send it.
    pub fn set_color(&mut self, x: usize, y: usize, color: u8) {
        self.colors[x + y * SIDE] = color;
        self.dirty = true;
        let (x, y) = (x as u8, y as u8);
        for h in &mut self.holders {
            h.dirty = Some(match h.dirty {
                Some(d) => Dirty { min_x: d.min_x.min(x), min_y: d.min_y.min(y), max_x: d.max_x.max(x), max_y: d.max_y.max(y) },
                None => Dirty { min_x: x, min_y: y, max_x: x, max_y: y },
            });
        }
    }

    // --- holders ---------------------------------------------------------------------------

    pub fn holder(&mut self, player: i32) -> &mut Holder {
        let at = match self.holders.iter().position(|h| h.player == player) {
            Some(i) => i,
            None => {
                self.holders.push(Holder::new(player));
                self.holders.len() - 1
            }
        };
        &mut self.holders[at]
    }

    /// The news a viewer is due (`nextUpdatePacket`): the changed pixels, and the markers
    /// every fifth time while they change.
    pub fn next_update(&mut self, player: i32, id: i32) -> Option<MapItemData> {
        let at = self.holders.iter().position(|h| h.player == player)?;
        let holder = &mut self.holders[at];
        let patch = holder.dirty.take().map(|d| {
            let (width, height) = (d.max_x - d.min_x + 1, d.max_y - d.min_y + 1);
            let mut colors = Vec::with_capacity(width as usize * height as usize);
            for y in d.min_y..=d.max_y {
                let row = y as usize * SIDE;
                colors.extend_from_slice(&self.colors[row + d.min_x as usize..=row + d.max_x as usize]);
            }
            MapPatch { x: d.min_x, y: d.min_y, width, height, colors }
        });
        let mut decorations = None;
        if holder.dirty_decorations {
            let due = holder.tick % 5 == 0;
            holder.tick = holder.tick.wrapping_add(1);
            if due {
                holder.dirty_decorations = false;
                decorations = Some(self.decorations.iter().map(|(_, d)| d.clone()).collect());
            }
        }
        if patch.is_none() && decorations.is_none() {
            return None;
        }
        Some(MapItemData { map_id: id, scale: self.scale as i8, locked: self.locked, decorations, patch })
    }

    /// Everyone looking is owed the whole map again.
    pub fn send_all_again(&mut self) {
        for h in &mut self.holders {
            let new = Holder::new(h.player);
            (h.dirty, h.dirty_decorations, h.tick, h.plugin) = (new.dirty, true, 0, None);
        }
    }

    /// One viewer is owed the whole map again.
    pub fn send_all_to(&mut self, player: i32) {
        if let Some(h) = self.holders.iter_mut().find(|h| h.player == player) {
            let new = Holder::new(player);
            (h.dirty, h.dirty_decorations, h.tick, h.plugin) = (new.dirty, true, 0, None);
        }
    }

    /// Keeps what plugins' renderers drew for a viewer.
    pub fn set_drawing(&mut self, player: i32, drawing: PluginDrawing) {
        let holder = self.holder(player);
        match &mut holder.plugin {
            Some(sent) => sent.drawing = drawing,
            None => holder.plugin = Some(Box::new(PluginSent { drawing, colors: Vec::new(), markers: None })),
        }
    }

    /// [`MapData::next_update`] for a map with plugin renderers: their pixels over the
    /// map's (or over nothing, without the vanilla renderer), and both kinds of markers.
    pub fn next_plugin_update(&mut self, player: i32, id: i32, vanilla: bool) -> Option<MapItemData> {
        let at = self.holders.iter().position(|h| h.player == player)?;
        let holder = &mut self.holders[at];
        let sent = holder.plugin.as_mut()?;
        (holder.dirty, holder.dirty_decorations) = (None, false);
        let now: Vec<u8> = (0..PIXELS)
            .map(|i| match sent.drawing.pixels[i] {
                u8::MAX if vanilla => self.colors[i],
                u8::MAX => 0,
                drawn => drawn,
            })
            .collect();
        let patch = if sent.colors.len() != PIXELS {
            Some(MapPatch { x: 0, y: 0, width: SIDE as u8, height: SIDE as u8, colors: now.clone() })
        } else {
            let mut area: Option<(usize, usize, usize, usize)> = None;
            for i in (0..PIXELS).filter(|&i| now[i] != sent.colors[i]) {
                let (x, y) = (i % SIDE, i / SIDE);
                let (a, b, c, d) = area.unwrap_or((x, y, x, y));
                area = Some((a.min(x), b.min(y), c.max(x), d.max(y)));
            }
            area.map(|(min_x, min_y, max_x, max_y)| {
                let colors = (min_y..=max_y).flat_map(|y| now[y * SIDE + min_x..=y * SIDE + max_x].iter().copied()).collect();
                MapPatch { x: min_x as u8, y: min_y as u8, width: (max_x - min_x + 1) as u8, height: (max_y - min_y + 1) as u8, colors }
            })
        };
        let own = if vanilla { self.decorations.as_slice() } else { &[] };
        let markers: Vec<MapDecoration> = own.iter().map(|(_, d)| d.clone()).chain(sent.drawing.cursors.iter().cloned()).collect();
        let decorations = (sent.markers.as_ref() != Some(&markers)).then(|| markers.clone());
        sent.colors = now;
        sent.markers = Some(markers);
        if patch.is_none() && decorations.is_none() {
            return None;
        }
        Some(MapItemData { map_id: id, scale: self.scale as i8, locked: self.locked, decorations, patch })
    }

    // --- markers ---------------------------------------------------------------------------

    pub fn decorations_changed(&mut self) {
        self.holders.iter_mut().for_each(|h| h.dirty_decorations = true);
    }

    pub fn has_decoration(&self, key: &str) -> bool {
        self.decorations.iter().any(|(k, _)| k == key)
    }

    pub fn remove_decoration(&mut self, key: &str) {
        let Some(at) = self.decorations.iter().position(|(k, _)| k == key) else { return };
        let (_, old) = self.decorations.remove(at);
        if counts(old.kind) {
            self.counted -= 1;
        }
        self.decorations_changed();
    }

    /// `calculateRotation`: sixteenths of a turn; in the Nether markers spin.
    fn rotation(&self, yaw: f64, game_time: Option<i64>) -> i8 {
        if let (true, Some(time)) = (self.dimension == "minecraft:the_nether", game_time) {
            let t = (time / 10) as i32;
            return ((t.wrapping_mul(t).wrapping_mul(34187121).wrapping_add(t.wrapping_mul(121)) >> 15) & 15) as i8;
        }
        let turned = if yaw < 0.0 { yaw - 8.0 } else { yaw + 8.0 };
        (turned * 16.0 / 360.0) as i32 as i8
    }

    /// `addDecoration`: puts (or moves, or takes away when it is off the map) a marker at a
    /// place in the world. `game_time` is `None` for markers that do not spin in the Nether.
    #[allow(clippy::too_many_arguments)]
    pub fn add_decoration(&mut self, mut kind: i32, key: &str, x: f64, z: f64, yaw: f64, name: Option<Tag>, game_time: Option<i64>) {
        let size = (1 << self.scale) as f32;
        let mx = (x - f64::from(self.center_x)) as f32 / size;
        let my = (z - f64::from(self.center_z)) as f32 / size;
        let inside = (-63.0..=63.0).contains(&mx) && (-63.0..=63.0).contains(&my);
        let mut rot = None;
        if kind == decoration_type("minecraft:player") {
            if !inside {
                kind = if mx.abs() < 320.0 && my.abs() < 320.0 {
                    decoration_type("minecraft:player_off_map")
                } else if self.unlimited_tracking {
                    decoration_type("minecraft:player_off_limits")
                } else {
                    return self.remove_decoration(key);
                };
            }
        } else if !inside {
            if !self.unlimited_tracking {
                return self.remove_decoration(key);
            }
            rot = Some(self.rotation(yaw, game_time));
        }
        let rot = rot.unwrap_or_else(|| self.rotation(yaw, game_time));
        let new = MapDecoration { kind, x: clamp_coordinate(mx), y: clamp_coordinate(my), rot, name };
        match self.decorations.iter_mut().find(|(k, _)| k == key) {
            Some((_, old)) => {
                if *old == new {
                    return;
                }
                if counts(old.kind) {
                    self.counted -= 1;
                }
                *old = new;
            }
            None => self.decorations.push((key.to_owned(), new)),
        }
        if counts(kind) {
            self.counted += 1;
        }
        self.decorations_changed();
    }

    fn mark_banner(&mut self, banner: &Banner) {
        let (x, z) = (f64::from(banner.pos.x), f64::from(banner.pos.z));
        self.add_decoration(banner.decoration(), &banner.key(), x, z, 180.0, banner.name.clone(), None);
    }

    /// `toggleBanner`: marks a banner used with the map, or unmarks a marked one. False when
    /// the banner is outside the map or the map is full of markers.
    pub fn toggle_banner(&mut self, banner: Banner) -> bool {
        let size = f64::from(1 << self.scale);
        let x = (f64::from(banner.pos.x) + 0.5 - f64::from(self.center_x)) / size;
        let z = (f64::from(banner.pos.z) + 0.5 - f64::from(self.center_z)) / size;
        if !(-63.0..=63.0).contains(&x) || !(-63.0..=63.0).contains(&z) {
            return false;
        }
        let key = banner.key();
        if let Some(at) = self.banners.iter().position(|(k, b)| *k == key && *b == banner) {
            self.banners.remove(at);
            self.remove_decoration(&key);
            self.dirty = true;
            return true;
        }
        if self.counted > MARKER_LIMIT {
            return false;
        }
        self.banners.retain(|(k, _)| *k != key);
        let (dx, dz) = (f64::from(banner.pos.x) + 0.5, f64::from(banner.pos.z) + 0.5);
        self.add_decoration(banner.decoration(), &key, dx, dz, 180.0, banner.name.clone(), None);
        self.banners.push((key, banner));
        self.dirty = true;
        true
    }

    /// A banner marked on the map no longer stands there as it was.
    pub fn remove_banner(&mut self, key: &str) {
        let before = self.banners.len();
        self.banners.retain(|(k, _)| k != key);
        if self.banners.len() != before {
            self.remove_decoration(key);
            self.dirty = true;
        }
    }

    /// The frame showing the map was broken or emptied (`removedFromFrame`).
    pub fn removed_from_frame(&mut self, pos: BlockPos, entity_id: i32) {
        self.remove_decoration(&format!("frame-{entity_id}"));
        let key = frame_key(pos);
        self.frames.retain(|(k, _)| *k != key);
        self.dirty = true;
    }

    /// Marks an item frame that shows the map.
    pub fn mark_frame(&mut self, frame: Frame, game_time: i64) {
        let key = frame.key();
        if let Some(old) = self.frames.iter().find(|(k, _)| *k == key).map(|(_, f)| *f) {
            if old.entity_id != frame.entity_id {
                self.remove_decoration(&format!("frame-{}", old.entity_id));
            }
        }
        let (x, z) = (f64::from(frame.pos.x), f64::from(frame.pos.z));
        let kind = decoration_type("minecraft:frame");
        self.add_decoration(kind, &format!("frame-{}", frame.entity_id), x, z, f64::from(frame.rotation), None, Some(game_time));
        match self.frames.iter_mut().find(|(k, _)| *k == key) {
            Some((_, old)) => {
                if *old != frame {
                    *old = frame;
                    self.dirty = true;
                }
            }
            None => {
                self.frames.push((key, frame));
                self.dirty = true;
            }
        }
    }

    // --- saving ------------------------------------------------------------------------------

    /// Reads the `data` compound of a map file. Keys and markers this server does not know
    /// are kept and written back.
    pub fn from_nbt(data: &Compound) -> Option<MapData> {
        let dimension = match data.get("dimension") {
            Some(Tag::String(s)) => s.clone(),
            // Before 1.16.
            Some(t) => match t.as_i64()? {
                -1 => "minecraft:the_nether".to_owned(),
                1 => "minecraft:the_end".to_owned(),
                _ => "minecraft:overworld".to_owned(),
            },
            None => return None,
        };
        let flag = |key: &str, default: bool| data.get(key).and_then(Tag::as_i64).map_or(default, |v| v != 0);
        let scale = data.get("scale").and_then(Tag::as_i64).unwrap_or(0).clamp(0, 4) as u8;
        let center = (data.i32("xCenter")?, data.i32("zCenter")?);
        let mut map = MapData::new(&dimension, center, scale, flag("trackingPosition", true), flag("unlimitedTracking", false), flag("locked", false));
        if let Some(colors) = data.byte_array("colors").filter(|c| c.len() == PIXELS) {
            map.colors.copy_from_slice(colors);
        }
        for entry in data.list("banners").unwrap_or(&[]) {
            match read_banner(entry) {
                Some(banner) => {
                    map.mark_banner(&banner);
                    map.banners.push((banner.key(), banner));
                }
                None => map.unread_banners.push(entry.clone()),
            }
        }
        for entry in data.list("frames").unwrap_or(&[]) {
            match read_frame(entry) {
                Some(frame) => {
                    let (x, z) = (f64::from(frame.pos.x), f64::from(frame.pos.z));
                    let kind = decoration_type("minecraft:frame");
                    map.add_decoration(kind, &format!("frame-{}", frame.entity_id), x, z, f64::from(frame.rotation), None, None);
                    map.frames.push((frame.key(), frame));
                }
                None => map.unread_frames.push(entry.clone()),
            }
        }
        map.extra = data.clone();
        map.dirty = false;
        Some(map)
    }

    /// The `data` compound of the map's file.
    pub fn to_nbt(&self) -> Compound {
        let mut c = self.extra.clone();
        c.insert("dimension", Tag::String(self.dimension.clone()));
        c.insert("xCenter", Tag::Int(self.center_x));
        c.insert("zCenter", Tag::Int(self.center_z));
        c.insert("scale", Tag::Byte(self.scale as i8));
        c.insert("colors", Tag::ByteArray(self.colors.to_vec()));
        c.insert("trackingPosition", Tag::Byte(self.tracking_position as i8));
        c.insert("unlimitedTracking", Tag::Byte(self.unlimited_tracking as i8));
        c.insert("locked", Tag::Byte(self.locked as i8));
        let mut banners: Vec<Tag> = self.banners.iter().map(|(_, b)| write_banner(b)).collect();
        banners.extend(self.unread_banners.iter().cloned());
        c.insert("banners", Tag::List(banners));
        let mut frames: Vec<Tag> = self
            .frames
            .iter()
            .map(|(_, f)| {
                Tag::Compound(Compound::new().with("pos", pos_tag(f.pos)).with("rotation", Tag::Int(f.rotation)).with("entity_id", Tag::Int(f.entity_id)))
            })
            .collect();
        frames.extend(self.unread_frames.iter().cloned());
        c.insert("frames", Tag::List(frames));
        c
    }
}

fn pos_tag(p: BlockPos) -> Tag {
    Tag::IntArray(vec![p.x, p.y, p.z])
}

/// A position as `BlockPos.CODEC` writes it, or as before 1.21.5.
fn read_pos(t: &Tag) -> Option<BlockPos> {
    match t {
        Tag::IntArray(v) if v.len() == 3 => Some(BlockPos::new(v[0], v[1], v[2])),
        Tag::Compound(c) => Some(BlockPos::new(c.i32("X")?, c.i32("Y")?, c.i32("Z")?)),
        _ => None,
    }
}

fn read_banner(t: &Tag) -> Option<Banner> {
    let c = t.as_compound()?;
    let pos = read_pos(c.get("pos").or_else(|| c.get("Pos"))?)?;
    let color = c.string("color").or_else(|| c.string("Color")).unwrap_or("white");
    let name = c.get("name").cloned().or_else(|| {
        // Before 1.21.5 the name was a JSON string.
        Some(paper_protocol::text::Component::from_json_str(c.string("Name")?).ok()?.to_nbt())
    });
    Some(Banner::new(pos, color, name))
}

fn write_banner(b: &Banner) -> Tag {
    let mut c = Compound::new().with("pos", pos_tag(b.pos)).with("color", Tag::String(b.color.to_owned()));
    if let Some(name) = &b.name {
        c.insert("name", name.clone());
    }
    Tag::Compound(c)
}

fn read_frame(t: &Tag) -> Option<Frame> {
    let c = t.as_compound()?;
    let pos = read_pos(c.get("pos").or_else(|| c.get("Pos"))?)?;
    let rotation = c.i32("rotation").or_else(|| c.i32("Rotation"))?;
    let entity_id = c.i32("entity_id").or_else(|| c.i32("EntityId"))?;
    Some(Frame { pos, rotation, entity_id })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centres_and_coordinates() {
        assert_eq!(center_for(0.0, 0.0, 0), (0, 0));
        assert_eq!(center_for(64.0, -65.0, 0), (128, -128));
        assert_eq!(center_for(100.0, 100.0, 4), (960, 960));
        assert_eq!(clamp_coordinate(-70.0), -128);
        assert_eq!(clamp_coordinate(63.0), 127);
        assert_eq!(clamp_coordinate(10.0), 20);
    }

    #[test]
    fn saved_maps_keep_what_is_not_known() {
        let mut map = MapData::new("minecraft:overworld", (64, -64), 1, true, false, false);
        map.set_color(3, 4, 7);
        assert!(map.toggle_banner(Banner::new(BlockPos::new(70, 65, -60), "red", None)));
        let mut saved = map.to_nbt();
        saved.insert("something:else", Tag::Int(9));
        let strange = Tag::Compound(Compound::new().with("shape", Tag::Int(1)));
        saved.insert("banners", Tag::List(saved.list("banners").unwrap().iter().cloned().chain([strange.clone()]).collect()));
        let read = MapData::from_nbt(&saved).unwrap();
        assert_eq!(read.color(3, 4), 7);
        assert_eq!(read.banners.len(), 1);
        assert_eq!(read.decorations.len(), 1);
        let again = read.to_nbt();
        assert_eq!(again.i32("something:else"), Some(9));
        assert!(again.list("banners").unwrap().contains(&strange));
    }

    #[test]
    fn viewers_get_the_changed_rectangle() {
        let mut map = MapData::new("minecraft:overworld", (0, 0), 0, true, false, false);
        map.holder(1);
        let first = map.next_update(1, 0).unwrap();
        assert_eq!(first.patch.map(|p| (p.width, p.height)), Some((128, 128)));
        assert!(map.next_update(1, 0).is_none());
        map.set_color(10, 20, 4);
        map.set_color(12, 25, 5);
        let next = map.next_update(1, 0).unwrap().patch.unwrap();
        assert_eq!((next.x, next.y, next.width, next.height), (10, 20, 3, 6));
        assert_eq!(next.colors[0], 4);
        assert_eq!(*next.colors.last().unwrap(), 5);
    }
}
