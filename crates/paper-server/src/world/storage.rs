//! World persistence in Minecraft's Anvil format.
//!
//! * `<world>/region/r.<x>.<z>.mca` holds 32x32 chunks: a 4 KiB table of sector offsets, a
//!   4 KiB table of timestamps, then every chunk as a length, a compression type and its
//!   compressed NBT, padded to 4 KiB sectors.
//! * `<world>/level.dat` is gzip-compressed NBT with the seed, spawn point and time.
//! * `<world>/playerdata/<uuid>.dat` is gzip-compressed NBT per player.
//!
//! Chunk NBT uses vanilla's layout (`DataVersion`, `xPos`/`yPos`/`zPos`, `Status`, `sections`
//! with paletted `block_states` and `biomes`, light arrays, `Heightmaps`, `block_entities`), so
//! the data this server models can move between it and vanilla or Paper. Data is not upgraded
//! between Minecraft versions.
//!
//! What cannot be read is never written over: it stays in its region file as it is, and what
//! takes its place in the game is kept apart, in `<world>/replacements/region` and
//! `<world>/replacements/entities` (see [`WorldStorage::load_chunk`]). A chunk with blocks or
//! biomes this version does not know is loaded without them; the chunk as it was is copied to
//! `<world>/originals/region` before it is first written over.
//!
//! Reads run on worker threads. Writes go through one I/O thread ([`ChunkIo`]); until a chunk
//! is on disk it stays in its world's pending table, which reads consult first, so a chunk
//! that is unloaded and requested again straight away never comes back stale. What cannot be
//! written stays there too and is tried again.

use super::dimension_files::DimensionFiles;
use crate::plugins::item_format::{add_vanilla_components, codec::list_tag};
use super::chunk::{BiomeStorage, BlockStorage, Chunk, ChunkPos, ChunkSnapshot, GenStatus, LightSection, ProtoData, Section};
use super::ticks::{ticks_from_nbt, ticks_to_nbt, ChunkTicks, SavedTicks, TickKind};
use anyhow::{anyhow, bail, Context, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use flate2::read::{GzDecoder, ZlibDecoder};
use flate2::write::{GzEncoder, ZlibEncoder};
use flate2::Compression;
use paper_data::blocks;
use paper_nbt::{Compound, Tag};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SECTOR: usize = 4096;
/// Decompressed NBT larger than this is rejected as corrupt.
const MAX_NBT: usize = 64 * 1024 * 1024;
/// Region files kept open per world.
const MAX_OPEN_REGIONS: usize = 64;
/// Chunks written before their region files are synced and the headers updated, at most.
const MAX_STAGED: usize = 256;
/// How long the I/O thread waits before it tries failed writes again.
const RETRY_AFTER: Duration = Duration::from_secs(10);

/// The oldest `DataVersion` read (Minecraft 1.18, which gave chunks their present layout).
const OLDEST_DATA_VERSION: i32 = 2860;

pub fn data_version() -> i32 {
    paper_data::DATA_VERSION as i32
}

/// Refuses data in the layout of another time: before 1.18 (or without a version, before
/// 1.9) and, as Paper does, from a Minecraft newer than this server's.
fn check_data_version(nbt: &Compound) -> Result<()> {
    match nbt.i32("DataVersion") {
        None => bail!("it has no DataVersion; worlds from before Minecraft 1.18 must be upgraded with vanilla or Paper first"),
        Some(v) if v < OLDEST_DATA_VERSION => bail!("its DataVersion {v} is older than Minecraft 1.18 ({OLDEST_DATA_VERSION}); upgrade the world with vanilla or Paper first"),
        Some(v) if v > data_version() => bail!("its DataVersion {v} is newer than this server's ({})", data_version()),
        Some(_) => Ok(()),
    }
}

// --- region files ------------------------------------------------------------------------

/// One `.mca` file.
///
/// Whenever the process or the machine stops, the header on disk refers to complete chunks,
/// the old or the new version of each: a chunk is written to free sectors ([`Self::stage`]),
/// the file is synced, only then do the header entries change ([`Self::commit`]), and the
/// sectors of the old version are used again only after another sync, when the changed header
/// is sure to be on disk. An external `.mcc` file no longer needed is deleted as late.
pub struct RegionFile {
    path: PathBuf,
    file: File,
    offsets: Box<[u32; 1024]>,
    timestamps: Box<[u32; 1024]>,
    /// Which 4 KiB sectors are in use (the first two hold the header).
    used: Vec<bool>,
    /// Chunks whose header entry points nowhere valid: they cannot be read, and the entry
    /// stays as it is.
    invalid: HashSet<usize>,
    /// Chunks written but not in the header yet: their new entries, and whether the data is
    /// in an external file.
    staged: Vec<(ChunkPos, u32, bool)>,
    /// Header entries replaced since the last sync.
    released: Vec<u32>,
    /// Chunks that moved from an external file into the region since the last sync.
    released_external: Vec<ChunkPos>,
}

fn region_index(pos: ChunkPos) -> usize {
    ((pos.x & 31) + (pos.z & 31) * 32) as usize
}

impl RegionFile {
    /// Opens a region file; returns `None` if it does not exist and `create` is false.
    pub fn open(path: &Path, create: bool) -> Result<Option<RegionFile>> {
        if !create && !path.exists() {
            return Ok(None);
        }
        let mut file = OpenOptions::new().read(true).write(true).create(create).truncate(false).open(path).with_context(|| format!("opening {}", path.display()))?;
        let mut offsets = Box::new([0u32; 1024]);
        let mut timestamps = Box::new([0u32; 1024]);
        if file.metadata()?.len() < 2 * SECTOR as u64 {
            // New (or cut short before its header was complete): start empty.
            file.set_len(0)?;
            file.write_all(&[0u8; 2 * SECTOR])?;
            sync_parent(path);
        } else {
            let mut header = vec![0u8; 2 * SECTOR];
            file.seek(SeekFrom::Start(0))?;
            file.read_exact(&mut header)?;
            for i in 0..1024 {
                offsets[i] = u32::from_be_bytes(header[i * 4..i * 4 + 4].try_into().unwrap());
                timestamps[i] = u32::from_be_bytes(header[SECTOR + i * 4..SECTOR + i * 4 + 4].try_into().unwrap());
            }
        }
        let sectors = (file.metadata()?.len() as usize).div_ceil(SECTOR).max(2);
        let mut used = vec![false; sectors];
        used[0] = true;
        used[1] = true;
        let mut invalid = HashSet::new();
        for (i, entry) in offsets.iter().enumerate() {
            if *entry == 0 {
                continue;
            }
            let (start, count) = ((*entry >> 8) as usize, (*entry & 0xFF) as usize);
            if start < 2 || count == 0 || start + count > sectors {
                invalid.insert(i);
            }
            // What there is of an invalid entry's sectors is left alone too.
            used.iter_mut().skip(start).take(count).for_each(|u| *u = true);
        }
        Ok(Some(RegionFile { path: path.to_owned(), file, offsets, timestamps, used, invalid, staged: Vec::new(), released: Vec::new(), released_external: Vec::new() }))
    }

    fn external_path(&self, pos: ChunkPos) -> PathBuf {
        self.path.with_file_name(format!("c.{}.{}.mcc", pos.x, pos.z))
    }

    /// Whether the region holds data for a chunk.
    pub fn has(&self, pos: ChunkPos) -> bool {
        self.offsets[region_index(pos)] != 0
    }

    /// The decompressed NBT of a chunk, or `None` if the region has no data for it.
    pub fn read(&mut self, pos: ChunkPos) -> Result<Option<Vec<u8>>> {
        self.read_compressed(pos)?.map(|(kind, data)| decompress(kind, &data)).transpose()
    }

    /// A chunk's data as it is in the file, with its compression type.
    fn read_compressed(&mut self, pos: ChunkPos) -> Result<Option<(u8, Vec<u8>)>> {
        let entry = self.offsets[region_index(pos)];
        if entry == 0 {
            return Ok(None);
        }
        let (start, count) = ((entry >> 8) as usize, (entry & 0xFF) as usize);
        if self.invalid.contains(&region_index(pos)) {
            bail!("the header of {} has an invalid entry for chunk {},{} (sector {start}, {count} long)", self.path.display(), pos.x, pos.z);
        }
        let mut head = [0u8; 5];
        self.file.seek(SeekFrom::Start((start * SECTOR) as u64))?;
        self.file.read_exact(&mut head)?;
        let length = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        let kind = head[4];
        if length == 0 {
            bail!("chunk {},{} has an entry but no data", pos.x, pos.z);
        }
        let compressed = if kind & 0x80 != 0 {
            let data = std::fs::read(self.external_path(pos)).with_context(|| format!("reading the external data of chunk {},{}", pos.x, pos.z))?;
            // A crash before the header changed leaves the entry of another server's version,
            // which may name another compression, with the file this server wrote.
            if data.starts_with(&ZLIB_MAGIC) {
                return Ok(Some((ZLIB, data)));
            }
            data
        } else {
            if length - 1 > count * SECTOR - 5 {
                bail!("chunk {},{} claims {} bytes but has {} sectors", pos.x, pos.z, length, count);
            }
            let mut data = vec![0u8; length - 1];
            self.file.read_exact(&mut data)?;
            data
        };
        Ok(Some((kind & 0x7F, compressed)))
    }

    /// Writes (or replaces) a chunk's NBT, zlib-compressed.
    pub fn write(&mut self, pos: ChunkPos, nbt: &[u8]) -> Result<()> {
        self.write_compressed(pos, ZLIB, &compress(nbt)?)
    }

    fn write_compressed(&mut self, pos: ChunkPos, kind: u8, compressed: &[u8]) -> Result<()> {
        self.stage(pos, kind, compressed)?;
        let synced = self.file.sync_data();
        self.commit(synced)
    }

    /// Writes a chunk's compressed data to free sectors. The header, and so what reads see,
    /// stays as it is until [`Self::commit`].
    fn stage(&mut self, pos: ChunkPos, kind: u8, compressed: &[u8]) -> Result<()> {
        if self.invalid.contains(&region_index(pos)) {
            bail!("chunk {},{} has an invalid entry in {}, which is not written over", pos.x, pos.z, self.path.display());
        }
        let mut payload = Vec::with_capacity(compressed.len() + 5);
        let is_external = compressed.len() + 5 > 255 * SECTOR;
        if is_external {
            // Too big for the region: the data goes to its own file, as vanilla does.
            let external = self.external_path(pos);
            write_atomically(&external, compressed)?;
            sync_parent(&external);
            self.released_external.retain(|p| *p != pos);
            payload.extend_from_slice(&1u32.to_be_bytes());
            payload.push(kind | 0x80);
        } else {
            payload.extend_from_slice(&(compressed.len() as u32 + 1).to_be_bytes());
            payload.push(kind);
            payload.extend_from_slice(compressed);
        }
        let needed = payload.len().div_ceil(SECTOR);

        // The first run of free sectors that fits.
        let mut start = 2;
        let mut run = 0;
        let mut found = None;
        for (i, used) in self.used.iter().enumerate().skip(2) {
            if *used {
                run = 0;
                start = i + 1;
            } else {
                run += 1;
                if run == needed {
                    found = Some(start);
                    break;
                }
            }
        }
        let start = found.unwrap_or(if run > 0 { start } else { self.used.len() });
        payload.resize(needed * SECTOR, 0);
        self.file.seek(SeekFrom::Start((start * SECTOR) as u64))?;
        self.file.write_all(&payload)?;

        if start + needed > self.used.len() {
            self.used.resize(start + needed, false);
        }
        self.used[start..start + needed].iter_mut().for_each(|u| *u = true);
        self.staged.push((pos, ((start as u32) << 8) | needed as u32, is_external));
        Ok(())
    }

    /// Puts the staged chunks into the header, given how syncing the file after staging them
    /// went. After an error the chunks staged must be written again: some may not be in the
    /// header, whose entries then still refer to their old versions.
    fn commit(&mut self, synced: std::io::Result<()>) -> Result<()> {
        let mut staged = std::mem::take(&mut self.staged).into_iter();
        let mut result = synced.context("syncing the region file");
        if result.is_ok() {
            self.free_released();
            for (pos, entry, is_external) in staged.by_ref() {
                let index = region_index(pos);
                let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32);
                result = self.write_header(index, entry, time).context("writing the region header");
                if result.is_err() {
                    // Either version may be the one the header refers to now: both stay.
                    break;
                }
                let old = std::mem::replace(&mut self.offsets[index], entry);
                self.timestamps[index] = time;
                if old != 0 {
                    self.released.push(old);
                }
                self.released_external.retain(|p| *p != pos);
                if !is_external {
                    self.released_external.push(pos);
                }
            }
        }
        // Nothing refers to what was not reached.
        for (_, entry, _) in staged {
            self.free(entry);
        }
        result
    }

    fn write_header(&mut self, index: usize, entry: u32, time: u32) -> std::io::Result<()> {
        self.file.seek(SeekFrom::Start((index * 4) as u64))?;
        self.file.write_all(&entry.to_be_bytes())?;
        self.file.seek(SeekFrom::Start((SECTOR + index * 4) as u64))?;
        self.file.write_all(&time.to_be_bytes())
    }

    /// Makes what the header stopped referring to before the last sync available again.
    fn free_released(&mut self) {
        for entry in std::mem::take(&mut self.released) {
            self.free(entry);
        }
        for pos in std::mem::take(&mut self.released_external) {
            let external = self.external_path(pos);
            if external.exists() {
                let _ = std::fs::remove_file(&external);
            }
        }
    }

    /// Frees an entry's sectors, but for those another entry has too (in a damaged file).
    fn free(&mut self, entry: u32) {
        let sectors = |entry: u32| (entry >> 8) as usize..(entry >> 8) as usize + (entry & 0xFF) as usize;
        for sector in sectors(entry) {
            self.used[sector] = self.offsets.iter().any(|e| sectors(*e).contains(&sector));
        }
    }

    pub fn sync(&mut self) -> Result<()> {
        self.file.sync_data()?;
        self.free_released();
        Ok(())
    }
}

/// Finishes the chunks staged in a region file. Reads of other chunks wait only while the
/// header is written, not for the disk to sync.
fn commit_region(region: &Mutex<RegionFile>) -> Result<()> {
    let file = region.lock().file.try_clone();
    let synced = file.and_then(|f| f.sync_data());
    region.lock().commit(synced)
}

/// The compression type of zlib, which this server writes.
const ZLIB: u8 = 2;
/// How the zlib data this server writes starts (NBT and the other compressions do not).
const ZLIB_MAGIC: [u8; 2] = [0x78, 0x9C];

fn compress(nbt: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::with_capacity(nbt.len() / 4), Compression::default());
    encoder.write_all(nbt)?;
    Ok(encoder.finish()?)
}

/// Makes a file created or renamed in a directory sure to be there after a power failure,
/// where the system can (elsewhere this does nothing).
fn sync_parent(path: &Path) {
    if let Some(Ok(dir)) = path.parent().map(File::open) {
        let _ = dir.sync_all();
    }
}

fn decompress(kind: u8, data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() * 4);
    match kind {
        1 => GzDecoder::new(data).take(MAX_NBT as u64 + 1).read_to_end(&mut out)?,
        2 => ZlibDecoder::new(data).take(MAX_NBT as u64 + 1).read_to_end(&mut out)?,
        3 => {
            out.extend_from_slice(data);
            out.len()
        }
        4 => bail!("LZ4-compressed chunks are not supported; set region-file-compression=deflate where the world was saved"),
        other => bail!("unknown chunk compression type {other}"),
    };
    if out.len() > MAX_NBT {
        bail!("chunk data is larger than {MAX_NBT} bytes");
    }
    Ok(out)
}

/// Writes a file through a temporary file and a rename, so a crash leaves the old or the new
/// version, never half of one.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", path.extension().and_then(|e| e.to_str()).unwrap_or("")));
    {
        let mut file = File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// [`write_atomically`], making the directory if needed.
fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    write_atomically(path, bytes)
}

pub fn read_gzip_nbt(path: &Path) -> Result<Option<Compound>> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let data = decompress(1, &bytes).with_context(|| format!("decompressing {}", path.display()))?;
    let (_, root) = paper_nbt::read_named(&mut data.as_slice(), MAX_NBT).with_context(|| format!("parsing {}", path.display()))?;
    Ok(Some(root))
}

pub fn gzip_nbt(root: &Compound) -> Result<Vec<u8>> {
    let mut raw = Vec::new();
    paper_nbt::write_named(&mut raw, "", root);
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw)?;
    Ok(encoder.finish()?)
}

// --- paletted data -----------------------------------------------------------------------

/// Bits needed to store values `0..n` (0 for `n <= 1`).
fn ceil_log2(n: usize) -> u32 {
    if n <= 1 {
        0
    } else {
        usize::BITS - (n - 1).leading_zeros()
    }
}

/// Packs values into longs without letting a value span two longs (the format since 1.16).
fn pack(values: impl ExactSizeIterator<Item = u64>, bits: u32) -> Vec<i64> {
    let per_long = (64 / bits) as usize;
    let mut out = vec![0i64; values.len().div_ceil(per_long)];
    for (i, v) in values.enumerate() {
        out[i / per_long] |= (v << ((i % per_long) as u32 * bits)) as i64;
    }
    out
}

fn unpack(longs: &[i64], bits: u32, count: usize) -> Result<Vec<u32>> {
    let per_long = (64 / bits) as usize;
    if longs.len() != count.div_ceil(per_long) {
        bail!("packed array has {} longs, expected {} for {} values of {} bits", longs.len(), count.div_ceil(per_long), count, bits);
    }
    let mask = (1u64 << bits) - 1;
    Ok((0..count).map(|i| ((longs[i / per_long] as u64 >> ((i % per_long) as u32 * bits)) & mask) as u32).collect())
}

/// A block state as saved since 26.3: the block's name for its default state, else
/// `{id, properties}`.
pub fn state_nbt(state: u32) -> Tag {
    let info = blocks::block_of_state(state);
    let name = Tag::String(info.name.to_owned());
    if blocks::default_state(info.name) == Some(state) {
        return name;
    }
    let mut p = Compound::new();
    for (k, v) in blocks::properties_of(state) {
        p.insert(k, Tag::String(v.to_owned()));
    }
    Tag::Compound(Compound::new().with("id", name).with("properties", Tag::Compound(p)))
}

/// Whether a block state is in the form from before 26.3: `{Name, Properties}`.
fn is_old_state(tag: &Tag) -> bool {
    tag.as_compound().is_some_and(|c| c.contains_key("Name"))
}

pub fn state_from_nbt(tag: &Tag) -> Option<u32> {
    // In a list with compounds other values are wrapped in one.
    let tag = tag.as_compound().filter(|c| c.len() == 1).and_then(|c| c.get("")).unwrap_or(tag);
    if let Some(name) = tag.as_str() {
        return blocks::default_state(name);
    }
    let c = tag.as_compound()?;
    let mut state = blocks::default_state(c.string("id").or_else(|| c.string("Name"))?)?;
    if let Some(props) = c.compound("properties").or_else(|| c.compound("Properties")) {
        for (k, v) in props.iter() {
            if let Some(s) = v.as_str().and_then(|v| blocks::with_property(state, k, v)) {
                state = s;
            }
        }
    }
    Some(state)
}

fn biome_names() -> &'static [&'static str] {
    paper_data::synced::entries("minecraft:worldgen/biome").unwrap_or(&[])
}

fn block_states_nbt(section: &Section) -> Compound {
    match &section.blocks {
        BlockStorage::Uniform(v) => Compound::new().with("palette", Tag::List(vec![state_nbt(*v as u32)])),
        BlockStorage::Dense(data) => {
            let mut palette: Vec<u16> = Vec::new();
            let mut lookup: HashMap<u16, u64> = HashMap::new();
            let indices: Vec<u64> = data
                .iter()
                .map(|s| {
                    *lookup.entry(*s).or_insert_with(|| {
                        palette.push(*s);
                        (palette.len() - 1) as u64
                    })
                })
                .collect();
            let mut c = Compound::new().with("palette", list_tag(palette.iter().map(|s| state_nbt(*s as u32)).collect()));
            if palette.len() > 1 {
                c.insert("data", Tag::LongArray(pack(indices.into_iter(), ceil_log2(palette.len()).max(4))));
            }
            c
        }
    }
}

fn biomes_nbt(section: &Section) -> Compound {
    let names = biome_names();
    let name = |id: u8| Tag::String(names.get(id as usize).copied().unwrap_or("minecraft:plains").to_owned());
    match &section.biomes {
        BiomeStorage::Uniform(b) => Compound::new().with("palette", Tag::List(vec![name(*b)])),
        BiomeStorage::Dense(data) => {
            let mut palette: Vec<u8> = Vec::new();
            let indices: Vec<u64> = data
                .iter()
                .map(|b| match palette.iter().position(|p| p == b) {
                    Some(i) => i as u64,
                    None => {
                        palette.push(*b);
                        (palette.len() - 1) as u64
                    }
                })
                .collect();
            let mut c = Compound::new().with("palette", Tag::List(palette.iter().map(|b| name(*b)).collect()));
            if palette.len() > 1 {
                c.insert("data", Tag::LongArray(pack(indices.into_iter(), ceil_log2(palette.len()))));
            }
            c
        }
    }
}

fn read_block_states(c: &Compound, unknown: &mut usize) -> Result<BlockStorage> {
    let palette: Vec<u32> = c
        .list("palette")
        .ok_or_else(|| anyhow!("block_states without a palette"))?
        .iter()
        .map(|t| {
            state_from_nbt(t).unwrap_or_else(|| {
                *unknown += 1;
                blocks::AIR
            })
        })
        .collect();
    match (palette.len(), c.long_array("data")) {
        (0, _) => bail!("empty block palette"),
        (1, _) | (_, None) => Ok(BlockStorage::Uniform(palette[0] as u16)),
        (n, Some(data)) => {
            let indices = unpack(data, ceil_log2(n).max(4), 4096)?;
            let mut out = Box::new([0u16; 4096]);
            for (slot, i) in out.iter_mut().zip(indices) {
                *slot = *palette.get(i as usize).ok_or_else(|| anyhow!("block palette index {i} out of range"))? as u16;
            }
            Ok(BlockStorage::Dense(out))
        }
    }
}

fn read_biomes(c: &Compound, default: u8, unknown: &mut usize) -> Result<BiomeStorage> {
    let names = biome_names();
    let palette: Vec<u8> = c
        .list("palette")
        .unwrap_or(&[])
        .iter()
        .map(|t| {
            t.as_str().and_then(|n| names.iter().position(|e| *e == n)).map_or_else(
                || {
                    *unknown += 1;
                    default
                },
                |i| i as u8,
            )
        })
        .collect();
    match (palette.len(), c.long_array("data")) {
        (0, _) => Ok(BiomeStorage::Uniform(default)),
        (1, _) | (_, None) => Ok(BiomeStorage::Uniform(palette[0])),
        (n, Some(data)) => {
            let indices = unpack(data, ceil_log2(n), 64)?;
            let mut out = Box::new([0u8; 64]);
            for (slot, i) in out.iter_mut().zip(indices) {
                *slot = *palette.get(i as usize).ok_or_else(|| anyhow!("biome palette index {i} out of range"))?;
            }
            Ok(BiomeStorage::Dense(out))
        }
    }
}

// --- chunks ------------------------------------------------------------------------------

/// What the I/O thread needs to write a chunk.
pub struct SaveChunk {
    pub snapshot: ChunkSnapshot,
    pub lit: bool,
    pub has_skylight: bool,
    /// Scheduled block and fluid ticks, relative to the time of saving.
    pub ticks: SavedTicks,
    /// `Full`, or how far an unfinished chunk got.
    pub status: GenStatus,
    /// Heightmaps and entities of an unfinished chunk.
    pub proto: Option<Box<ProtoData>>,
    /// The structure starts and references of the chunk (vanilla generation); `None` writes
    /// an empty compound.
    pub structures: Option<Compound>,
}

impl SaveChunk {
    /// A finished chunk.
    pub fn full(chunk: &Chunk, has_skylight: bool, age: i64) -> Self {
        SaveChunk { snapshot: chunk.snapshot(), lit: chunk.lit, has_skylight, ticks: chunk.ticks.save(age), status: GenStatus::Full, proto: None, structures: None }
    }
}

impl SaveChunk {
    /// The chunk again, for a read that finds it still waiting to be written.
    fn to_chunk(&self) -> Chunk {
        let s = &self.snapshot;
        Chunk {
            pos: s.pos,
            min_y: s.min_y,
            sections: s.sections.clone(),
            sky_light: s.sky_light.clone(),
            block_light: s.block_light.clone(),
            block_entities: s.block_entities.clone(),
            motion_blocking: s.motion_blocking.clone(),
            world_surface: s.world_surface.clone(),
            lit: self.lit,
            dirty: false,
            revision: 0,
            fresh: false,
            entity_nbt: Vec::new(),
            unread_entities: Vec::new(),
            entities_saved: false,
            ticks: ChunkTicks::from_saved(self.ticks.clone()),
            status: self.status,
            proto: self.proto.clone(),
            saved_structures: self.structures.clone(),
            plugin_data: s.plugin_data.clone(),
            incomplete: false,
        }
    }
}

/// Vanilla's `Status` of a chunk.
fn status_name(status: GenStatus) -> &'static str {
    match status {
        GenStatus::Terrain => "minecraft:terrain",
        GenStatus::Decorated => "minecraft:features",
        GenStatus::Full => "minecraft:full",
    }
}

/// A saved `Status` as far as this server continues from it; `None` for chunks saved
/// before their terrain was complete (they are generated again).
fn parse_status(name: &str) -> Result<Option<GenStatus>> {
    Ok(Some(match name.trim_start_matches("minecraft:") {
        "full" | "light" | "spawn" | "heightmaps" => GenStatus::Full,
        "features" | "initialize_light" => GenStatus::Decorated,
        "terrain" | "carvers" => GenStatus::Terrain,
        "empty" | "structure_starts" | "structure_references" | "biomes" | "noise" | "surface" | "liquid_carvers" => return Ok(None),
        other => bail!("unknown chunk status {other}"),
    }))
}

/// Worldgen heightmaps (`ProtoChunk` layout: highest y per `x * 16 + z`) in vanilla's
/// packing (first free y above `min_y` per `z * 16 + x`).
fn wg_heightmap_tag(map: &[i16; 256], min_y: i32, bits: u32) -> Tag {
    let values = (0..256).map(|i| {
        let (x, z) = (i & 15, i >> 4);
        (map[x * 16 + z] as i32 + 1 - min_y).max(0) as u64
    });
    Tag::LongArray(pack(values.collect::<Vec<_>>().into_iter(), bits))
}

fn wg_heightmap_from(longs: &[i64], min_y: i32, bits: u32) -> Option<[i16; 256]> {
    let values = unpack(longs, bits, 256).ok()?;
    let mut map = [0i16; 256];
    for (i, v) in values.into_iter().enumerate() {
        let (x, z) = (i & 15, i >> 4);
        map[x * 16 + z] = (v as i32 - 1 + min_y) as i16;
    }
    Some(map)
}

/// A chunk as vanilla stores it.
pub fn chunk_to_nbt(save: &SaveChunk) -> Compound {
    let s = &save.snapshot;
    let min_section = s.min_y >> 4;
    let count = s.sections.len();
    let mut sections = Vec::with_capacity(count + 2);
    for i in 0..count + 2 {
        let mut c = Compound::new().with("Y", Tag::Byte((min_section - 1 + i as i32) as i8));
        if (1..=count).contains(&i) {
            let section = &s.sections[i - 1];
            c.insert("block_states", Tag::Compound(block_states_nbt(section)));
            c.insert("biomes", Tag::Compound(biomes_nbt(section)));
        }
        if save.lit {
            if !matches!(*s.block_light[i], LightSection::Uniform(0)) {
                c.insert("BlockLight", Tag::ByteArray(s.block_light[i].to_bytes()));
            }
            if save.has_skylight {
                c.insert("SkyLight", Tag::ByteArray(s.sky_light[i].to_bytes()));
            }
        }
        if c.len() > 1 {
            sections.push(Tag::Compound(c));
        }
    }
    let height = (count * 16) as u32;
    let heightmap_bits = ceil_log2(height as usize + 1);
    let heightmap = |map: &[i16; 256]| Tag::LongArray(pack(map.iter().map(|h| *h as u64), heightmap_bits));
    let block_entities = s
        .block_entities
        .iter()
        .map(|((y, z, x), data)| {
            let mut c = data.clone();
            c.insert("x", Tag::Int(s.pos.x * 16 + *x as i32));
            c.insert("y", Tag::Int(*y));
            c.insert("z", Tag::Int(s.pos.z * 16 + *z as i32));
            add_vanilla_components(&mut c);
            Tag::Compound(c)
        })
        .collect();
    let mut heightmaps = Compound::new().with("MOTION_BLOCKING", heightmap(&s.motion_blocking)).with("WORLD_SURFACE", heightmap(&s.world_surface));
    // Unfinished chunks keep the worldgen heightmaps and their entities, as in vanilla.
    let proto_entities = match &save.proto {
        Some(proto) => {
            if let Some(maps) = &proto.wg_heightmaps {
                heightmaps.insert("WORLD_SURFACE_WG", wg_heightmap_tag(&maps[0], s.min_y, heightmap_bits));
                heightmaps.insert("OCEAN_FLOOR_WG", wg_heightmap_tag(&maps[1], s.min_y, heightmap_bits));
            }
            Some(proto.entities.iter().cloned().map(Tag::Compound).collect::<Vec<_>>())
        }
        None => None,
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let mut out = Compound::new()
        .with("DataVersion", Tag::Int(data_version()))
        .with("xPos", Tag::Int(s.pos.x))
        .with("yPos", Tag::Int(min_section))
        .with("zPos", Tag::Int(s.pos.z))
        .with("Status", Tag::String(status_name(save.status).into()))
        .with("LastUpdate", Tag::Long(now / 50))
        .with("InhabitedTime", Tag::Long(0))
        .with("isLightOn", Tag::Byte(save.lit as i8))
        .with("sections", Tag::List(sections))
        .with("Heightmaps", Tag::Compound(heightmaps))
        .with("block_entities", Tag::List(block_entities))
        .with("block_ticks", ticks_to_nbt(&save.ticks.blocks, TickKind::Block))
        .with("fluid_ticks", ticks_to_nbt(&save.ticks.fluids, TickKind::Fluid))
        .with("structures", Tag::Compound(save.structures.clone().unwrap_or_else(|| Compound::new().with("References", Tag::Compound(Compound::new())).with("starts", Tag::Compound(Compound::new())))));
    if let Some(entities) = proto_entities {
        out.insert("entities", Tag::List(entities));
    }
    if let Some(data) = save.snapshot.plugin_data.as_ref().filter(|d| !d.is_empty()) {
        out.insert("ChunkBukkitValues", Tag::Compound(data.clone()));
    }
    out
}

/// Reads a chunk saved by this server, vanilla or Paper. Unfinished chunks come back with
/// their `status`; `None` for chunks saved before their terrain was complete (they are
/// generated again). Chunks of a version whose layout this server does not read are errors.
pub fn chunk_from_nbt(nbt: &Compound, pos: ChunkPos, min_y: i32, height: i32, has_skylight: bool) -> Result<Option<Chunk>> {
    check_data_version(nbt)?;
    let Some(status) = parse_status(nbt.string("Status").unwrap_or("minecraft:full"))? else { return Ok(None) };
    let sections = nbt.list("sections").ok_or_else(|| anyhow!("the chunk has no sections"))?;
    if let (Some(x), Some(z)) = (nbt.i32("xPos"), nbt.i32("zPos")) {
        if (x, z) != (pos.x, pos.z) {
            bail!("chunk {},{} is stored where {},{} belongs", x, z, pos.x, pos.z);
        }
    }
    let plains = biome_names().iter().position(|b| *b == "minecraft:plains").unwrap_or(0) as u8;
    let mut chunk = Chunk::empty(pos, min_y, height, plains);
    chunk.saved_structures = nbt.compound("structures").cloned();
    chunk.plugin_data = nbt.compound("ChunkBukkitValues").filter(|c| !c.is_empty()).cloned();
    let min_section = min_y >> 4;
    let count = chunk.sections.len() as i32;
    let mut unknown = 0usize;
    let mut sky_present = vec![false; chunk.sky_light.len()];
    for tag in sections {
        let Some(c) = tag.as_compound() else { continue };
        let y = c.i32("Y").ok_or_else(|| anyhow!("section without Y"))?;
        let light_index = y - (min_section - 1);
        if !(0..count + 2).contains(&light_index) {
            continue;
        }
        let section_index = y - min_section;
        if (0..count).contains(&section_index) {
            if let Some(states) = c.compound("block_states") {
                let blocks = read_block_states(states, &mut unknown).with_context(|| format!("section {y} of chunk {},{}", pos.x, pos.z))?;
                let biomes = c.compound("biomes").map(|b| read_biomes(b, plains, &mut unknown)).transpose()?.unwrap_or(BiomeStorage::Uniform(plains));
                let mut section = Section { blocks, biomes, non_air: 0, fluids: 0, ticking: 0 };
                section.recount();
                section.compact();
                chunk.sections[section_index as usize] = Arc::new(section);
            }
        }
        if let Some(light) = c.byte_array("BlockLight").and_then(LightSection::from_bytes) {
            chunk.block_light[light_index as usize] = Arc::new(light);
        }
        if let Some(light) = c.byte_array("SkyLight").and_then(LightSection::from_bytes) {
            chunk.sky_light[light_index as usize] = Arc::new(light);
            sky_present[light_index as usize] = true;
        }
    }
    if unknown > 0 {
        log::warn!("Chunk {},{} has {} block states or biomes this version does not know; they were loaded as air and plains", pos.x, pos.z, unknown);
        chunk.incomplete = true;
    }
    for tag in nbt.list("block_entities").unwrap_or(&[]) {
        let Some(c) = tag.as_compound() else { continue };
        let (Some(x), Some(y), Some(z)) = (c.i32("x"), c.i32("y"), c.i32("z")) else { continue };
        let mut data = c.clone();
        for key in ["x", "y", "z"] {
            data.remove(key);
        }
        crate::server::playerdata::adopt_items(&mut data);
        chunk.block_entities.insert((y, (z & 15) as u8, (x & 15) as u8), data);
    }
    let saved_ticks = SavedTicks {
        blocks: ticks_from_nbt(nbt.list("block_ticks").unwrap_or(&[]), TickKind::Block, pos),
        fluids: ticks_from_nbt(nbt.list("fluid_ticks").unwrap_or(&[]), TickKind::Fluid, pos),
    };
    chunk.ticks = ChunkTicks::from_saved(saved_ticks);
    chunk.recompute_derived();
    // Stored light is used only if it is complete; otherwise it is computed again.
    chunk.lit = nbt.bool("isLightOn").unwrap_or(false) && (!has_skylight || sky_present.iter().all(|p| *p));
    if !chunk.lit {
        for light in chunk.sky_light.iter_mut().chain(chunk.block_light.iter_mut()) {
            *light = Arc::new(LightSection::Uniform(0));
        }
    }
    // This server used to write blocks in the older form under today's version number, which
    // makes vanilla and Paper take them for air: such chunks are saved anew.
    chunk.dirty = nbt.i32("DataVersion") == Some(data_version())
        && nbt.list("sections").unwrap_or(&[]).iter().filter_map(|s| s.as_compound()?.compound("block_states")?.list("palette")).flatten().any(is_old_state);
    chunk.status = status;
    if status != GenStatus::Full {
        chunk.lit = false;
        let bits = ceil_log2(height as usize + 1);
        let maps = nbt.compound("Heightmaps");
        let wg = |key: &str| maps.and_then(|m| m.long_array(key)).and_then(|l| wg_heightmap_from(l, min_y, bits));
        let wg_heightmaps = match (wg("WORLD_SURFACE_WG"), wg("OCEAN_FLOOR_WG")) {
            (Some(surface), Some(ocean)) => Some(Box::new([surface, ocean])),
            _ => None,
        };
        let entities = nbt.list("entities").unwrap_or(&[]).iter().filter_map(|t| t.as_compound().cloned()).collect();
        chunk.proto = Some(Box::new(ProtoData { wg_heightmaps, entities }));
    }
    Ok(Some(chunk))
}

// --- level.dat -----------------------------------------------------------------------------

/// What `level.dat` records about a world.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelData {
    pub name: String,
    pub seed: i64,
    /// The generator the world was created with: `vanilla`, `flat`, or the built-in
    /// `noise`, `nether` and `end` (see `server::Server::make_generator`).
    pub generator: String,
    pub spawn: (i32, i32, i32),
    pub spawn_yaw: f32,
    pub age: i64,
    pub day_time: i64,
    pub daylight_cycle: bool,
    pub game_type: i32,
    pub hardcore: bool,
    /// Rain and thunder with their timers (the levels follow `raining` and `thundering`).
    pub weather: super::Weather,
    /// The world border (`Border*`, as before borders moved out of `level.dat`).
    pub border: super::Border,
    /// The wandering trader spawner: ticks until the next try and its chance in percent.
    pub trader_spawn_delay: i32,
    pub trader_spawn_chance: i32,
    /// The End's dragon fight (`DragonFight`), kept as saved.
    pub dragon_fight: Option<Compound>,
}

impl LevelData {
    pub fn to_nbt(&self) -> Compound {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let generator = if self.generator == "flat" {
            Compound::new().with("type", Tag::String("minecraft:flat".into()))
        } else {
            Compound::new().with("type", Tag::String("minecraft:noise".into())).with("settings", Tag::String("minecraft:overworld".into()))
        };
        let dimensions = Compound::new().with(
            "minecraft:overworld",
            Tag::Compound(Compound::new().with("type", Tag::String("minecraft:overworld".into())).with("generator", Tag::Compound(generator))),
        );
        let data = Compound::new()
            .with("DataVersion", Tag::Int(data_version()))
            .with("version", Tag::Int(19133))
            .with(
                "Version",
                Tag::Compound(
                    Compound::new()
                        .with("Id", Tag::Int(data_version()))
                        .with("Name", Tag::String(paper_data::VERSION_NAME.into()))
                        .with("Series", Tag::String("main".into()))
                        .with("Snapshot", Tag::Byte(0)),
                ),
            )
            .with("LevelName", Tag::String(self.name.clone()))
            .with("GameType", Tag::Int(self.game_type))
            .with("hardcore", Tag::Byte(self.hardcore as i8))
            .with("allowCommands", Tag::Byte(1))
            .with("initialized", Tag::Byte(1))
            .with("Time", Tag::Long(self.age))
            .with("DayTime", Tag::Long(self.day_time))
            .with("LastPlayed", Tag::Long(now))
            .with(
                "spawn",
                Tag::Compound(
                    Compound::new()
                        .with("dimension", Tag::String("minecraft:overworld".into()))
                        .with("pos", Tag::IntArray(vec![self.spawn.0, self.spawn.1, self.spawn.2]))
                        .with("yaw", Tag::Float(self.spawn_yaw))
                        .with("pitch", Tag::Float(0.0)),
                ),
            )
            .with("SpawnX", Tag::Int(self.spawn.0))
            .with("SpawnY", Tag::Int(self.spawn.1))
            .with("SpawnZ", Tag::Int(self.spawn.2))
            .with("SpawnAngle", Tag::Float(self.spawn_yaw))
            .with(
                "WorldGenSettings",
                Tag::Compound(
                    Compound::new()
                        .with("seed", Tag::Long(self.seed))
                        .with("generate_features", Tag::Byte(1))
                        .with("bonus_chest", Tag::Byte(0))
                        .with("dimensions", Tag::Compound(dimensions)),
                ),
            )
            .with("GameRules", Tag::Compound(Compound::new().with("doDaylightCycle", Tag::String(self.daylight_cycle.to_string()))))
            .with("DataPacks", Tag::Compound(Compound::new().with("Enabled", Tag::List(vec![Tag::String("vanilla".into())])).with("Disabled", Tag::List(Vec::new()))))
            .with("ServerBrands", Tag::List(vec![Tag::String(crate::net::BRAND.into())]))
            .with("WasModded", Tag::Byte(0))
            .with("raining", Tag::Byte(self.weather.raining as i8))
            .with("thundering", Tag::Byte(self.weather.thundering as i8))
            .with("rainTime", Tag::Int(self.weather.rain_time))
            .with("thunderTime", Tag::Int(self.weather.thunder_time))
            .with("clearWeatherTime", Tag::Int(self.weather.clear_time))
            .with("WanderingTraderSpawnDelay", Tag::Int(self.trader_spawn_delay))
            .with("WanderingTraderSpawnChance", Tag::Int(self.trader_spawn_chance))
            .with("BorderCenterX", Tag::Double(self.border.center_x))
            .with("BorderCenterZ", Tag::Double(self.border.center_z))
            .with("BorderSize", Tag::Double(self.border.size))
            .with("BorderSizeLerpTime", Tag::Long(self.border.lerp_left))
            .with("BorderSizeLerpTarget", Tag::Double(self.border.lerp_target))
            .with("BorderSafeZone", Tag::Double(self.border.damage_safe_zone))
            .with("BorderDamagePerBlock", Tag::Double(self.border.damage_per_block))
            .with("BorderWarningBlocks", Tag::Double(self.border.warning_blocks as f64))
            .with("BorderWarningTime", Tag::Double(self.border.warning_time as f64))

            .with("paper-rs", Tag::Compound(Compound::new().with("generator", Tag::String(self.generator.clone())).with("daylight_cycle", Tag::Byte(self.daylight_cycle as i8))));
        let mut data = data;
        if let Some(fight) = &self.dragon_fight {
            data.insert("DragonFight", Tag::Compound(fight.clone()));
        }
        Compound::new().with("Data", Tag::Compound(data))
    }

    pub fn from_nbt(root: &Compound) -> Result<LevelData> {
        let data = root.compound("Data").ok_or_else(|| anyhow!("level.dat has no Data compound"))?;
        let seed = data.compound("WorldGenSettings").and_then(|w| w.i64("seed")).or_else(|| data.i64("RandomSeed")).unwrap_or(0);
        let ours = data.compound("paper-rs");
        let generator = match ours.and_then(|p| p.string("generator")) {
            Some(g) => g.to_owned(),
            None => {
                let kind = data
                    .compound("WorldGenSettings")
                    .and_then(|w| w.compound("dimensions"))
                    .and_then(|d| d.compound("minecraft:overworld"))
                    .and_then(|o| o.compound("generator"))
                    .and_then(|g| g.string("type"))
                    .unwrap_or("minecraft:noise");
                // A world from vanilla or Paper.
                if kind.ends_with("flat") { "flat" } else { "vanilla" }.to_owned()
            }
        };
        let spawn = match data.compound("spawn").and_then(|s| s.get("pos")).and_then(Tag::as_int_array) {
            Some([x, y, z]) => (*x, *y, *z),
            _ => (data.i32("SpawnX").unwrap_or(0), data.i32("SpawnY").unwrap_or(64), data.i32("SpawnZ").unwrap_or(0)),
        };
        let spawn_yaw = data.compound("spawn").and_then(|s| s.f64("yaw")).or_else(|| data.f64("SpawnAngle")).unwrap_or(0.0) as f32;
        let daylight_cycle = match ours.and_then(|p| p.bool("daylight_cycle")) {
            Some(v) => v,
            None => data.compound("GameRules").and_then(|g| g.string("doDaylightCycle")).is_none_or(|v| v != "false"),
        };
        Ok(LevelData {
            name: data.string("LevelName").unwrap_or("world").to_owned(),
            seed,
            generator,
            spawn,
            spawn_yaw,
            age: data.i64("Time").unwrap_or(0),
            day_time: data.i64("DayTime").unwrap_or(0),
            daylight_cycle,
            game_type: data.i32("GameType").unwrap_or(0),
            hardcore: data.bool("hardcore").unwrap_or(false),
            weather: {
                let (raining, thundering) = (data.bool("raining").unwrap_or(false), data.bool("thundering").unwrap_or(false));
                super::Weather {
                    raining,
                    thundering,
                    rain_time: data.i32("rainTime").unwrap_or(0),
                    thunder_time: data.i32("thunderTime").unwrap_or(0),
                    clear_time: data.i32("clearWeatherTime").unwrap_or(0),
                    rain_level: if raining { 1.0 } else { 0.0 },
                    thunder_level: if thundering { 1.0 } else { 0.0 },
                }
            },
            border: {
                let defaults = super::Border::default();
                let size = data.f64("BorderSize").unwrap_or(defaults.size).clamp(1.0, super::MAX_BORDER_SIZE);
                let left = data.i64("BorderSizeLerpTime").unwrap_or(0).max(0);
                super::Border {
                    center_x: data.f64("BorderCenterX").unwrap_or(0.0),
                    center_z: data.f64("BorderCenterZ").unwrap_or(0.0),
                    size,
                    lerp_from: size,
                    lerp_target: if left > 0 { data.f64("BorderSizeLerpTarget").unwrap_or(size) } else { size },
                    lerp_left: left,
                    lerp_duration: left,
                    damage_safe_zone: data.f64("BorderSafeZone").unwrap_or(defaults.damage_safe_zone),
                    damage_per_block: data.f64("BorderDamagePerBlock").unwrap_or(defaults.damage_per_block),
                    warning_blocks: data.f64("BorderWarningBlocks").map_or(defaults.warning_blocks, |v| v as i32),
                    warning_time: data.f64("BorderWarningTime").map_or(defaults.warning_time, |v| v as i32),
                }
            },
            trader_spawn_delay: data.i32("WanderingTraderSpawnDelay").unwrap_or(0),
            trader_spawn_chance: data.i32("WanderingTraderSpawnChance").unwrap_or(0),
            dragon_fight: data.compound("DragonFight").cloned(),
        })
    }
}

// --- the I/O thread ------------------------------------------------------------------------

enum IoJob {
    Chunk(Arc<WorldStorage>, Arc<SaveChunk>),
    /// The entities of a chunk (`entities/r.x.z.mca`).
    Entities(Arc<WorldStorage>, ChunkPos, Arc<Compound>),
    Player(Arc<WorldStorage>, uuid::Uuid, Arc<Compound>),
    /// A player's statistics (`stats/<uuid>.json`).
    Stats(Arc<WorldStorage>, uuid::Uuid, Arc<Vec<u8>>),
    File { path: PathBuf, bytes: Vec<u8> },
    /// Answers whether everything queued before it is written.
    Flush(std::sync::mpsc::Sender<bool>),
}

impl IoJob {
    /// Whether this is still the newest version of what it writes (its path aside).
    fn is_current(&self) -> bool {
        match self {
            IoJob::Chunk(storage, chunk) => storage.pending.lock().get(&chunk.snapshot.pos).is_some_and(|p| Arc::ptr_eq(p, chunk)),
            IoJob::Entities(storage, pos, data) => storage.pending_entities.lock().get(pos).is_some_and(|p| Arc::ptr_eq(p, data)),
            IoJob::Player(storage, uuid, data) => storage.pending_players.lock().get(uuid).is_some_and(|p| Arc::ptr_eq(p, data)),
            IoJob::Stats(storage, uuid, bytes) => storage.pending_stats.lock().get(uuid).is_some_and(|p| Arc::ptr_eq(p, bytes)),
            IoJob::File { .. } | IoJob::Flush(_) => true,
        }
    }

    /// It is on disk: reads need not find it in the pending tables any more, unless a newer
    /// version is there.
    fn finish(self) {
        match self {
            IoJob::Chunk(storage, chunk) => remove_same(&storage.pending, &chunk.snapshot.pos, &chunk),
            IoJob::Entities(storage, pos, data) => remove_same(&storage.pending_entities, &pos, &data),
            IoJob::Player(storage, uuid, data) => remove_same(&storage.pending_players, &uuid, &data),
            IoJob::Stats(storage, uuid, bytes) => remove_same(&storage.pending_stats, &uuid, &bytes),
            IoJob::File { .. } | IoJob::Flush(_) => {}
        }
    }

    fn describe(&self) -> String {
        match self {
            IoJob::Chunk(storage, chunk) => format!("chunk {},{} of {}", chunk.snapshot.pos.x, chunk.snapshot.pos.z, storage.dir.display()),
            IoJob::Entities(storage, pos, _) => format!("the entities of chunk {},{} of {}", pos.x, pos.z, storage.dir.display()),
            IoJob::Player(_, uuid, _) => format!("the player data of {uuid}"),
            IoJob::Stats(_, uuid, _) => format!("the statistics of {uuid}"),
            IoJob::File { path, .. } => path.display().to_string(),
            IoJob::Flush(_) => String::new(),
        }
    }
}

/// Takes `value` out of a pending table if it is still the one there.
fn remove_same<K: std::hash::Hash + Eq, V>(pending: &Mutex<HashMap<K, Arc<V>>>, key: &K, value: &Arc<V>) {
    let mut pending = pending.lock();
    if pending.get(key).is_some_and(|p| Arc::ptr_eq(p, value)) {
        pending.remove(key);
    }
}

/// The state of the I/O thread.
#[derive(Default)]
struct IoWriter {
    /// Chunks and entity lists written to region files whose headers do not have them yet.
    staged: Vec<(IoJob, Arc<Mutex<RegionFile>>)>,
    /// What could not be written, to try again: its data is nowhere else.
    failed: Vec<IoJob>,
    retry_at: Option<Instant>,
    /// Failures were logged when they first happened.
    retrying: bool,
}

impl IoWriter {
    fn run(mut self, jobs: Receiver<IoJob>) {
        loop {
            let job = match jobs.try_recv() {
                Err(TryRecvError::Empty) => {
                    // Nothing more to write together with what is staged.
                    self.commit();
                    match self.retry_at {
                        Some(at) => jobs.recv_deadline(at),
                        None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    }
                }
                job => job.map_err(|_| RecvTimeoutError::Disconnected),
            };
            match job {
                Ok(IoJob::Flush(done)) => {
                    self.commit();
                    self.retry();
                    let _ = done.send(self.failed.is_empty());
                }
                Ok(job) => self.write(job),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if self.retry_at.is_some_and(|at| Instant::now() >= at) {
                self.retry();
            }
        }
        self.commit();
        self.retry();
    }

    fn write(&mut self, job: IoJob) {
        if let IoJob::File { path, .. } = &job {
            // This version replaces one that could not be written.
            self.failed.retain(|f| !matches!(f, IoJob::File { path: p, .. } if p == path));
        }
        // A newer version follows.
        if !job.is_current() {
            return;
        }
        let result = match &job {
            IoJob::Chunk(storage, chunk) => storage.stage_chunk(chunk).map(Some),
            IoJob::Entities(storage, pos, data) => storage.stage_entities(*pos, data).map(Some),
            IoJob::Player(storage, uuid, data) => {
                let mut data = Compound::clone(data);
                add_vanilla_components(&mut data);
                gzip_nbt(&data).and_then(|bytes| write_file(&storage.player_path(*uuid), &bytes)).map(|()| None)
            }
            IoJob::Stats(storage, uuid, bytes) => write_file(&storage.stats_path(*uuid), bytes).map(|()| None),
            IoJob::File { path, bytes } => write_file(path, bytes).map(|()| None),
            IoJob::Flush(_) => Ok(None),
        };
        match result {
            Ok(Some(region)) => {
                self.staged.push((job, region));
                if self.staged.len() >= MAX_STAGED {
                    self.commit();
                }
            }
            Ok(None) => job.finish(),
            Err(e) => self.fail(job, &format!("{e:#}")),
        }
    }

    /// Puts what is staged into the region headers, with one sync for each file.
    fn commit(&mut self) {
        let mut regions: Vec<(Arc<Mutex<RegionFile>>, Option<String>)> = Vec::new();
        for (job, region) in std::mem::take(&mut self.staged) {
            let done = match regions.iter().position(|(r, _)| Arc::ptr_eq(r, &region)) {
                Some(i) => i,
                None => {
                    let error = commit_region(&region).err().map(|e| format!("{e:#}"));
                    regions.push((region, error));
                    regions.len() - 1
                }
            };
            match &regions[done].1 {
                None => job.finish(),
                Some(error) => self.fail(job, error),
            }
        }
    }

    fn fail(&mut self, job: IoJob, error: &str) {
        if !self.retrying {
            log::error!("Failed to save {}: {error}. It stays in memory and is tried again", job.describe());
        }
        self.retry_at.get_or_insert_with(|| Instant::now() + RETRY_AFTER);
        self.failed.push(job);
    }

    fn retry(&mut self) {
        self.retry_at = None;
        let failed = std::mem::take(&mut self.failed);
        if failed.is_empty() {
            return;
        }
        self.retrying = true;
        for job in failed {
            self.write(job);
        }
        self.commit();
        self.retrying = false;
        match self.failed.first() {
            Some(job) => log::error!("{} save(s) still fail, among them {}", self.failed.len(), job.describe()),
            None => log::info!("What could not be saved before is saved now"),
        }
    }
}

/// The thread that writes chunks and other world files, in the order they were queued.
#[derive(Clone)]
pub struct ChunkIo {
    tx: Sender<IoJob>,
}

impl ChunkIo {
    pub fn start() -> ChunkIo {
        let (tx, rx): (Sender<IoJob>, Receiver<IoJob>) = crossbeam_channel::unbounded();
        std::thread::Builder::new().name("Chunk I/O".into()).spawn(move || IoWriter::default().run(rx)).expect("starting the chunk I/O thread");
        ChunkIo { tx }
    }

    /// Writes a file in the background.
    pub fn write_file(&self, path: PathBuf, bytes: Vec<u8>) {
        let _ = self.tx.send(IoJob::File { path, bytes });
    }

    /// Waits until everything queued so far is written. False if some of it could not be:
    /// that stays queued and is tried again.
    pub fn flush(&self) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        self.tx.send(IoJob::Flush(tx)).is_ok() && rx.recv().unwrap_or(false)
    }
}

// --- one world's files ---------------------------------------------------------------------

/// A directory of region files and those of them that are open.
struct RegionDir {
    dir: PathBuf,
    open: Mutex<HashMap<(i32, i32), Arc<Mutex<RegionFile>>>>,
}

impl RegionDir {
    fn new(dir: PathBuf) -> Self {
        RegionDir { dir, open: Mutex::new(HashMap::new()) }
    }

    /// The region file of a chunk; `None` if it does not exist and `create` is false.
    fn region(&self, pos: ChunkPos, create: bool) -> Result<Option<Arc<Mutex<RegionFile>>>> {
        let key = (pos.x >> 5, pos.z >> 5);
        let mut regions = self.open.lock();
        if let Some(region) = regions.get(&key) {
            return Ok(Some(region.clone()));
        }
        if create {
            std::fs::create_dir_all(&self.dir).with_context(|| format!("creating {}", self.dir.display()))?;
        }
        let path = self.dir.join(format!("r.{}.{}.mca", key.0, key.1));
        let Some(file) = RegionFile::open(&path, create)? else { return Ok(None) };
        if regions.len() >= MAX_OPEN_REGIONS {
            // Close an arbitrary region that nobody uses: opened a second time while in use,
            // it would not know of what is being written to it.
            if let Some(k) = regions.iter().find(|(_, r)| Arc::strong_count(r) == 1).map(|(k, _)| *k) {
                regions.remove(&k);
            }
        }
        let region = Arc::new(Mutex::new(file));
        regions.insert(key, region.clone());
        Ok(Some(region))
    }

    /// The NBT saved for a chunk, if there is any.
    fn read(&self, pos: ChunkPos) -> Result<Option<Compound>> {
        let Some(region) = self.region(pos, false)? else { return Ok(None) };
        // Other chunks of the region need not wait while this one is unpacked.
        let compressed = region.lock().read_compressed(pos)?;
        let Some((kind, data)) = compressed else { return Ok(None) };
        let bytes = decompress(kind, &data)?;
        Ok(Some(paper_nbt::read_named(&mut bytes.as_slice(), MAX_NBT).context("parsing its NBT")?.1))
    }
}

/// Where a chunk (or its entity list) that could not be read is kept from then on. The
/// original is not touched again.
#[derive(Clone, Copy, PartialEq)]
enum Instead {
    /// Under `replacements`.
    Replacement,
    /// Nowhere: the replacement cannot be read either. Neither is written over.
    Nowhere,
}

/// The positions found unreadable since the world was opened.
#[derive(Default)]
struct Unreadable {
    chunks: HashMap<ChunkPos, Instead>,
    entities: HashMap<ChunkPos, Instead>,
    /// Chunks read only in part (see `Chunk::incomplete`), not written over yet.
    incomplete: HashSet<ChunkPos>,
}

/// The files of one world: regions, `level.dat`, player data.
///
/// Like CraftBukkit, every world has its own folder with a `level.dat`; the Nether and the
/// End keep their regions in a dimension subfolder (`world_nether/DIM-1/region`,
/// `world_the_end/DIM1/region`). Worlds of vanilla and Paper since 26.1 are laid out
/// otherwise and used as they are ([`DimensionFiles`]).
pub struct WorldStorage {
    pub dir: PathBuf,
    /// Where regions (and other per-dimension data) live: `dir` or `dir/DIM-1`, `dir/DIM1`.
    pub dimension_dir: PathBuf,
    /// The dimension's files, for a world in the new layout.
    files: Option<DimensionFiles>,
    io: ChunkIo,
    regions: RegionDir,
    entity_regions: RegionDir,
    /// What took the place of chunks and entity lists that could not be read.
    replaced_regions: RegionDir,
    replaced_entity_regions: RegionDir,
    /// Chunks as they were before parts of them that could not be read were lost.
    original_regions: RegionDir,
    unreadable: Mutex<Unreadable>,
    /// Entity chunks queued for writing.
    pending_entities: Mutex<HashMap<ChunkPos, Arc<Compound>>>,
    /// Chunks queued for writing, by position; the newest version of each.
    pending: Mutex<HashMap<ChunkPos, Arc<SaveChunk>>>,
    /// Player data queued for writing.
    pending_players: Mutex<HashMap<uuid::Uuid, Arc<Compound>>>,
    /// Statistics queued for writing, so reads see them.
    pending_stats: Mutex<HashMap<uuid::Uuid, Arc<Vec<u8>>>>,
    /// Held open (and locked) while the server uses the world.
    session_lock: Arc<File>,
}

impl WorldStorage {
    /// Opens (creating if needed) a world directory and locks it against other servers.
    pub fn open(dir: &Path, io: ChunkIo) -> Result<Arc<WorldStorage>> {
        if super::dimension_files::is_used(dir) {
            let lock = Self::lock(dir)?;
            return Self::with_files(DimensionFiles::new(dir, "minecraft:overworld"), dir, io, lock);
        }
        Self::open_dimension(dir, "", io)
    }

    /// Another dimension (`minecraft:the_nether`) of this world, if it is in the new layout,
    /// where they share a folder.
    pub fn sibling(&self, key: &str) -> Result<Option<Arc<WorldStorage>>> {
        self.files.as_ref().map(|_| Self::with_files(DimensionFiles::new(&self.dir, key), &self.dir, self.io.clone(), self.session_lock.clone())).transpose()
    }

    fn with_files(files: DimensionFiles, dir: &Path, io: ChunkIo, lock: Arc<File>) -> Result<Arc<WorldStorage>> {
        let dimension_dir = files.dir().to_owned();
        std::fs::create_dir_all(dimension_dir.join("region")).with_context(|| format!("creating {}", dimension_dir.display()))?;
        Ok(Arc::new(Self::new(dir, dimension_dir, Some(files), io, lock)))
    }

    /// Opens a world whose regions are in the subfolder `dimension` (`DIM-1`, `DIM1`, or
    /// empty for the overworld).
    pub fn open_dimension(dir: &Path, dimension: &str, io: ChunkIo) -> Result<Arc<WorldStorage>> {
        let dimension_dir = if dimension.is_empty() { dir.to_owned() } else { dir.join(dimension) };
        std::fs::create_dir_all(dimension_dir.join("region")).with_context(|| format!("creating {}", dimension_dir.display()))?;
        let lock = Self::lock(dir)?;
        Ok(Arc::new(Self::new(dir, dimension_dir, None, io, lock)))
    }

    fn lock(dir: &Path) -> Result<Arc<File>> {
        let lock_path = dir.join("session.lock");
        let mut lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path).with_context(|| format!("opening {}", lock_path.display()))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => bail!("{} is in use by another server", dir.display()),
            Err(std::fs::TryLockError::Error(e)) => return Err(e).with_context(|| format!("locking {}", lock_path.display())),
        }
        lock.set_len(0)?;
        lock.write_all("☃".as_bytes())?;
        Ok(Arc::new(lock))
    }

    fn new(dir: &Path, dimension_dir: PathBuf, files: Option<DimensionFiles>, io: ChunkIo, session_lock: Arc<File>) -> WorldStorage {
        WorldStorage {
            dir: dir.to_owned(),
            io,
            regions: RegionDir::new(dimension_dir.join("region")),
            entity_regions: RegionDir::new(dimension_dir.join("entities")),
            replaced_regions: RegionDir::new(dimension_dir.join("replacements").join("region")),
            replaced_entity_regions: RegionDir::new(dimension_dir.join("replacements").join("entities")),
            original_regions: RegionDir::new(dimension_dir.join("originals").join("region")),
            unreadable: Default::default(),
            dimension_dir,
            files,
            pending_entities: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            pending_players: Mutex::new(HashMap::new()),
            pending_stats: Mutex::new(HashMap::new()),
            session_lock,
        }
    }

    /// Where what is saved of this dimension is (maps and the scoreboard are in `dir`'s).
    fn data_dir(&self) -> PathBuf {
        self.files.as_ref().map_or(&*self.dir, DimensionFiles::dir).join("data")
    }

    /// The folder of the players' `playerdata` or `stats`.
    pub fn players_dir(&self, kind: &str) -> PathBuf {
        match &self.files {
            Some(_) => self.dir.join("players").join(if kind == "playerdata" { "data" } else { kind }),
            None => self.dir.join(kind),
        }
    }

    /// The folder plugins are told a world has.
    pub fn folder(&self) -> &Path {
        self.files.as_ref().map_or(&self.dir, DimensionFiles::dir)
    }

    pub fn io(&self) -> &ChunkIo {
        &self.io
    }

    /// Whether a chunk was saved (or is waiting to be), without reading it.
    pub fn has_chunk(&self, pos: ChunkPos) -> bool {
        if self.pending.lock().contains_key(&pos) {
            return true;
        }
        matches!(self.regions.region(pos, false), Ok(Some(region)) if region.lock().has(pos))
    }

    /// Loads a chunk: from the queue of unwritten chunks, else from its region file.
    ///
    /// A chunk that cannot be read stays on disk as it is, for whoever can repair it. Its
    /// place is taken by the replacement saved for it under `replacements`, or `None`: newly
    /// generated terrain, which is then saved there. Once the chunk can be read again (after a
    /// restart), it is back and the replacement is no longer used. An error means that the
    /// replacement cannot be read either; nothing is saved for the chunk then.
    pub fn load_chunk(&self, pos: ChunkPos, min_y: i32, height: i32, has_skylight: bool) -> Result<Option<Chunk>> {
        if let Some(pending) = self.pending.lock().get(&pos).cloned() {
            return Ok(Some(pending.to_chunk()));
        }
        let parse = |nbt: Option<Compound>| nbt.map_or(Ok(None), |nbt| chunk_from_nbt(&nbt, pos, min_y, height, has_skylight));
        let known = self.unreadable.lock().chunks.get(&pos).copied();
        if known.is_none() {
            match self.regions.read(pos).and_then(parse) {
                Ok(chunk) => {
                    if chunk.as_ref().is_some_and(|c| c.incomplete) {
                        self.unreadable.lock().incomplete.insert(pos);
                    }
                    return Ok(chunk);
                }
                Err(e) => log::error!(
                    "Chunk {},{} of {} could not be read and is left on disk as it is: {e:#}. New terrain takes its place, kept in {}",
                    pos.x,
                    pos.z,
                    self.dimension_dir.display(),
                    self.replaced_regions.dir.display()
                ),
            }
        }
        let replacement = self.replaced_regions.read(pos).and_then(parse);
        self.unreadable.lock().chunks.insert(pos, if replacement.is_ok() { Instead::Replacement } else { Instead::Nowhere });
        replacement.context("its replacement cannot be read either; what is built there will not be saved")
    }

    /// The `structures` compound a chunk was saved with, if the chunk was saved.
    pub fn load_structures(&self, pos: ChunkPos) -> Result<Option<Compound>> {
        if let Some(pending) = self.pending.lock().get(&pos) {
            return Ok(pending.structures.clone());
        }
        let replaced = self.unreadable.lock().chunks.contains_key(&pos);
        let Some(nbt) = if replaced { &self.replaced_regions } else { &self.regions }.read(pos)? else { return Ok(None) };
        check_data_version(&nbt)?;
        Ok(nbt.compound("structures").cloned())
    }

    /// Queues a chunk for writing.
    pub fn save_chunk(self: &Arc<Self>, chunk: SaveChunk) {
        if self.unreadable.lock().chunks.get(&chunk.snapshot.pos) == Some(&Instead::Nowhere) {
            return;
        }
        let chunk = Arc::new(chunk);
        self.pending.lock().insert(chunk.snapshot.pos, chunk.clone());
        let _ = self.io.tx.send(IoJob::Chunk(self.clone(), chunk));
    }

    /// Writes a chunk to its region file, which must be committed then.
    fn stage_chunk(&self, chunk: &SaveChunk) -> Result<Arc<Mutex<RegionFile>>> {
        let mut nbt = Vec::with_capacity(64 * 1024);
        paper_nbt::write_named(&mut nbt, "", &chunk_to_nbt(chunk));
        let replaced = self.unreadable.lock().chunks.contains_key(&chunk.snapshot.pos);
        let region = if replaced { &self.replaced_regions } else { &self.regions }.region(chunk.snapshot.pos, true)?.expect("created");
        let compressed = compress(&nbt)?;
        self.keep_original(chunk.snapshot.pos).context("copying the chunk as it was before")?;
        region.lock().stage(chunk.snapshot.pos, ZLIB, &compressed)?;
        Ok(region)
    }

    /// Copies a chunk that was read only in part before it is written over (the oldest copy
    /// stays).
    fn keep_original(&self, pos: ChunkPos) -> Result<()> {
        if !self.unreadable.lock().incomplete.contains(&pos) {
            return Ok(());
        }
        let original = match self.regions.region(pos, false)? {
            Some(region) => region.lock().read_compressed(pos)?,
            None => None,
        };
        if let Some((kind, data)) = original {
            let copies = self.original_regions.region(pos, true)?.expect("created");
            let mut copies = copies.lock();
            if !copies.has(pos) {
                copies.write_compressed(pos, kind, &data)?;
            }
        }
        self.unreadable.lock().incomplete.remove(&pos);
        Ok(())
    }

    /// Where the entity list of a chunk is kept if not in its own place: with a chunk that
    /// could not be read its entities stay on disk too.
    fn entities_instead(&self, pos: ChunkPos) -> Option<Instead> {
        let unreadable = self.unreadable.lock();
        unreadable.entities.get(&pos).or_else(|| unreadable.chunks.get(&pos)).copied()
    }

    /// The saved entities of a chunk (the `Entities` list), from the write queue or the
    /// entity region file. A list that cannot be read stays on disk as it is and is replaced
    /// as chunks are (see [`Self::load_chunk`]), by an empty one at first.
    pub fn load_entities(&self, pos: ChunkPos) -> Result<Vec<Compound>> {
        let list = |root: Option<Compound>| -> Result<Vec<Compound>> {
            let Some(root) = root else { return Ok(Vec::new()) };
            check_data_version(&root)?;
            let entities = root.list("Entities").ok_or_else(|| anyhow!("there is no list of entities"))?;
            Ok(entities.iter().filter_map(|t| t.as_compound().cloned()).collect())
        };
        if let Some(pending) = self.pending_entities.lock().get(&pos).cloned() {
            return list(Some((*pending).clone()));
        }
        if self.entities_instead(pos).is_none() {
            match self.entity_regions.read(pos).and_then(list) {
                Ok(entities) => return Ok(entities),
                Err(e) => log::error!(
                    "The entities of chunk {},{} of {} could not be read and are left on disk as they are: {e:#}. The chunk starts without them; its entities are now kept in {}",
                    pos.x,
                    pos.z,
                    self.dimension_dir.display(),
                    self.replaced_entity_regions.dir.display()
                ),
            }
        }
        let replacement = self.replaced_entity_regions.read(pos).and_then(list);
        self.unreadable.lock().entities.insert(pos, if replacement.is_ok() { Instead::Replacement } else { Instead::Nowhere });
        replacement.context("their replacement cannot be read either; entities there will not be saved")
    }

    /// Queues the entities of a chunk for writing (vanilla's entity chunk layout).
    pub fn save_entities(self: &Arc<Self>, pos: ChunkPos, entities: Vec<Compound>) {
        if self.entities_instead(pos) == Some(Instead::Nowhere) {
            return;
        }
        let root = Compound::new()
            .with("DataVersion", Tag::Int(data_version()))
            .with("Position", Tag::IntArray(vec![pos.x, pos.z]))
            .with("Entities", Tag::List(entities.into_iter().map(Tag::Compound).collect()));
        let root = Arc::new(root);
        self.pending_entities.lock().insert(pos, root.clone());
        let _ = self.io.tx.send(IoJob::Entities(self.clone(), pos, root));
    }

    fn stage_entities(&self, pos: ChunkPos, root: &Compound) -> Result<Arc<Mutex<RegionFile>>> {
        let mut nbt = Vec::with_capacity(4 * 1024);
        let mut root = root.clone();
        add_vanilla_components(&mut root);
        paper_nbt::write_named(&mut nbt, "", &root);
        let replaced = self.entities_instead(pos).is_some();
        let region = if replaced { &self.replaced_entity_regions } else { &self.entity_regions }.region(pos, true)?.expect("created");
        let compressed = compress(&nbt)?;
        region.lock().stage(pos, ZLIB, &compressed)?;
        Ok(region)
    }

    /// Flushes region files to the disk (after [`ChunkIo::flush`]). Returns whether it could.
    pub fn sync(&self) -> bool {
        let mut synced = true;
        for regions in [&self.entity_regions, &self.regions, &self.replaced_entity_regions, &self.replaced_regions] {
            for region in regions.open.lock().values() {
                if let Err(e) = region.lock().sync() {
                    log::error!("Could not sync a region file in {}: {e}", regions.dir.display());
                    synced = false;
                }
            }
        }
        synced
    }

    pub fn read_level(&self) -> Result<Option<LevelData>> {
        let saved = match &self.files {
            Some(files) => files.read_level()?,
            None => read_gzip_nbt(&self.dir.join("level.dat"))?,
        };
        match saved {
            Some(root) => LevelData::from_nbt(&root).map(Some),
            None => Ok(None),
        }
    }

    /// Queues `level.dat` for writing.
    pub fn save_level(&self, level: &LevelData) -> Result<()> {
        if let Some(files) = &self.files {
            return files.save_level(&self.io, &level.to_nbt());
        }
        self.io.write_file(self.dir.join("level.dat"), gzip_nbt(&level.to_nbt())?);
        Ok(())
    }

    /// Game rules from `data/minecraft/game_rules.dat`, or from the `GameRules` of an older
    /// `level.dat`. `None` for a new world.
    pub fn read_game_rules(&self) -> Result<Option<super::rules::GameRules>> {
        if let Some(root) = read_gzip_nbt(&self.data_dir().join("minecraft").join("game_rules.dat"))? {
            return Ok(Some(super::rules::GameRules::from_nbt(&root)));
        }
        let Some(level) = read_gzip_nbt(&self.dir.join("level.dat"))? else { return Ok(None) };
        Ok(level.compound("Data").and_then(|d| d.compound("GameRules")).map(super::rules::GameRules::from_legacy))
    }

    /// A player's statistics (`stats/<uuid>.json`).
    pub fn read_stats(&self, uuid: uuid::Uuid) -> Option<serde_json::Value> {
        if let Some(pending) = self.pending_stats.lock().get(&uuid) {
            return serde_json::from_slice(pending).ok();
        }
        let bytes = std::fs::read(self.stats_path(uuid)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Queues a player's statistics for writing.
    pub fn save_stats(self: &Arc<Self>, uuid: uuid::Uuid, stats: &serde_json::Value) {
        if let Ok(bytes) = serde_json::to_vec(stats) {
            let bytes = Arc::new(bytes);
            self.pending_stats.lock().insert(uuid, bytes.clone());
            let _ = self.io.tx.send(IoJob::Stats(self.clone(), uuid, bytes));
        }
    }

    fn stats_path(&self, uuid: uuid::Uuid) -> PathBuf {
        self.players_dir("stats").join(format!("{uuid}.json"))
    }

    /// The main scoreboard (`data/minecraft/scoreboard.dat`, or `data/scoreboard.dat` of older
    /// worlds).
    pub fn read_scoreboard(&self) -> Result<Option<Compound>> {
        if let Some(root) = read_gzip_nbt(&self.dir.join("data").join("minecraft").join("scoreboard.dat"))? {
            return Ok(Some(root));
        }
        read_gzip_nbt(&self.dir.join("data").join("scoreboard.dat"))
    }

    pub fn save_scoreboard(&self, root: &Compound) -> Result<()> {
        self.io.write_file(self.dir.join("data").join("minecraft").join("scoreboard.dat"), gzip_nbt(root)?);
        Ok(())
    }

    /// What plugins keep with the world: Paper's `paper:persistent_data_container` saved data
    /// (`data/paper/persistent_data_container.dat`), or the `BukkitValues` older Paper versions
    /// kept in `level.dat`.
    pub fn read_plugin_data(&self) -> Result<Option<Compound>> {
        if let Some(root) = read_gzip_nbt(&self.data_dir().join("paper").join("persistent_data_container.dat"))? {
            return Ok(root.compound("data").cloned());
        }
        let Some(level) = read_gzip_nbt(&self.dir.join("level.dat"))? else { return Ok(None) };
        Ok(level.compound("Data").and_then(|d| d.compound("BukkitValues")).cloned())
    }

    pub fn save_plugin_data(&self, data: &Compound) -> Result<()> {
        let root = Compound::new().with("data", Tag::Compound(data.clone())).with("DataVersion", Tag::Int(data_version()));
        self.io.write_file(self.data_dir().join("paper").join("persistent_data_container.dat"), gzip_nbt(&root)?);
        Ok(())
    }

    pub fn save_game_rules(&self, rules: &super::rules::GameRules) -> Result<()> {
        self.io.write_file(self.data_dir().join("minecraft").join("game_rules.dat"), gzip_nbt(&rules.to_nbt())?);
        Ok(())
    }

    fn player_path(&self, uuid: uuid::Uuid) -> PathBuf {
        self.players_dir("playerdata").join(format!("{}.dat", uuid.hyphenated()))
    }

    pub fn read_player(&self, uuid: uuid::Uuid) -> Result<Option<Compound>> {
        if let Some(pending) = self.pending_players.lock().get(&uuid) {
            return Ok(Some((**pending).clone()));
        }
        read_gzip_nbt(&self.player_path(uuid))
    }

    /// Copies a player's file that could not be read to a name of its own, before the player's
    /// next save writes over it. Returns the copy.
    pub fn keep_unreadable_player(&self, uuid: uuid::Uuid) -> Result<PathBuf> {
        let path = self.player_path(uuid);
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let copy = path.with_extension(format!("dat_unreadable_{time}"));
        std::fs::copy(&path, &copy).with_context(|| format!("copying {}", path.display()))?;
        Ok(copy)
    }

    /// Queues a player's data for writing.
    pub fn save_player(self: &Arc<Self>, uuid: uuid::Uuid, data: Compound) {
        let data = Arc::new(data);
        self.pending_players.lock().insert(uuid, data.clone());
        let _ = self.io.tx.send(IoJob::Player(self.clone(), uuid, data));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::generator::{FlatGenerator, Generator, NoiseGenerator};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("paper-rs-storage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn packing_round_trips() {
        for bits in [1, 4, 5, 9, 15] {
            let values: Vec<u64> = (0..4096u64).map(|i| (i * 7919) % (1 << bits)).collect();
            let packed = pack(values.iter().copied(), bits);
            assert_eq!(packed.len(), 4096usize.div_ceil((64 / bits) as usize));
            let back = unpack(&packed, bits, 4096).unwrap();
            assert!(back.iter().zip(&values).all(|(a, b)| *a as u64 == *b), "{bits} bits");
        }
        assert_eq!(ceil_log2(1), 0);
        assert_eq!(ceil_log2(2), 1);
        assert_eq!(ceil_log2(17), 5);
        assert_eq!(ceil_log2(385), 9);
    }

    #[test]
    fn region_file_reads_back_what_it_wrote() {
        let dir = temp_dir("region");
        let path = dir.join("r.0.0.mca");
        let mut region = RegionFile::open(&path, true).unwrap().unwrap();
        let small = vec![7u8; 100];
        let big: Vec<u8> = (0..300_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        region.write(ChunkPos::new(0, 0), &small).unwrap();
        region.write(ChunkPos::new(31, 31), &big).unwrap();
        region.write(ChunkPos::new(5, 3), &small).unwrap();
        // Grow a chunk so it has to move.
        region.write(ChunkPos::new(0, 0), &big).unwrap();
        drop(region);
        let mut region = RegionFile::open(&path, false).unwrap().unwrap();
        assert_eq!(region.read(ChunkPos::new(0, 0)).unwrap().unwrap(), big);
        assert_eq!(region.read(ChunkPos::new(31, 31)).unwrap().unwrap(), big);
        assert_eq!(region.read(ChunkPos::new(5, 3)).unwrap().unwrap(), small);
        assert!(region.read(ChunkPos::new(1, 1)).unwrap().is_none());
        // Incompressible data beyond 255 sectors goes to an external .mcc file.
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let huge: Vec<u8> = (0..1_200_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect();
        region.write(ChunkPos::new(2, 2), &huge).unwrap();
        assert!(dir.join("c.2.2.mcc").exists());
        assert_eq!(region.read(ChunkPos::new(2, 2)).unwrap().unwrap(), huge);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chunks_survive_a_round_trip_through_nbt() {
        let generator = NoiseGenerator::new(42);
        let pos = ChunkPos::new(3, -2);
        let mut chunk = generator.generate(pos, -64, 384);
        let stairs = blocks::parse_state("minecraft:oak_stairs[facing=east,half=top]").unwrap();
        chunk.set_block(1, 100, 2, stairs).unwrap();
        // Fake light so the light arrays are written.
        for (i, light) in chunk.sky_light.iter_mut().enumerate() {
            *light = Arc::new(if i % 2 == 0 { LightSection::Uniform(15) } else { LightSection::Uniform(3) });
        }
        let mut lamp = LightSection::Uniform(0);
        lamp.set(4, 5, 6, 14);
        chunk.block_light[7] = Arc::new(lamp);
        chunk.lit = true;
        // Plugins' values for the chunk travel along, as Paper keeps them.
        chunk.plugin_data = Some(Compound::new().with("myplugin:note", Tag::String("kept".into())));

        let save = SaveChunk { snapshot: chunk.snapshot(), lit: true, has_skylight: true, ticks: SavedTicks::default(), status: GenStatus::Full, proto: None, structures: None };
        let nbt = chunk_to_nbt(&save);
        let mut bytes = Vec::new();
        paper_nbt::write_named(&mut bytes, "", &nbt);
        let (_, parsed) = paper_nbt::read_named(&mut bytes.as_slice(), MAX_NBT).unwrap();
        let back = chunk_from_nbt(&parsed, pos, -64, 384, true).unwrap().unwrap();

        for y in [-64, -1, 0, 63, 100, 200] {
            for (x, z) in [(0, 0), (1, 2), (15, 15), (7, 9)] {
                assert_eq!(back.get_block(x, y, z), chunk.get_block(x, y, z), "block at {x},{y},{z}");
            }
        }
        assert_eq!(back.get_block(1, 100, 2), stairs);
        assert!(nbt.compound("ChunkBukkitValues").is_some());
        assert_eq!(back.plugin_data.as_ref().and_then(|d| d.string("myplugin:note")), Some("kept"));
        for (a, b) in back.sections.iter().zip(&chunk.sections) {
            assert_eq!(a.biomes, b.biomes);
        }
        assert!(back.lit);
        assert_eq!(back.sky_light, chunk.sky_light);
        assert_eq!(back.block_light[7].get(4, 5, 6), 14);
        assert_eq!(back.motion_blocking, chunk.motion_blocking);
        assert_eq!(back.world_surface, chunk.world_surface);
    }

    #[test]
    fn storage_loads_saved_and_pending_chunks() {
        let dir = temp_dir("world");
        let io = ChunkIo::start();
        let storage = WorldStorage::open(&dir, io.clone()).unwrap();
        assert!(WorldStorage::open(&dir, io.clone()).is_err(), "a second server cannot open the world");
        let generator = FlatGenerator::new(-64);
        let pos = ChunkPos::new(-40, 70);
        let mut chunk = generator.generate(pos, -64, 384);
        chunk.set_block(3, -60, 3, blocks::default_state("minecraft:gold_block").unwrap()).unwrap();
        storage.save_chunk(SaveChunk { snapshot: chunk.snapshot(), lit: false, has_skylight: true, ticks: SavedTicks::default(), status: GenStatus::Full, proto: None, structures: None });
        // Readable at once, whether or not the write has happened yet.
        let loaded = storage.load_chunk(pos, -64, 384, true).unwrap().unwrap();
        assert_eq!(loaded.get_block(3, -60, 3), blocks::default_state("minecraft:gold_block").unwrap());
        io.flush();
        assert!(storage.pending.lock().is_empty());
        assert!(dir.join("region/r.-2.2.mca").exists());
        let loaded = storage.load_chunk(pos, -64, 384, true).unwrap().unwrap();
        assert_eq!(loaded.get_block(3, -60, 3), blocks::default_state("minecraft:gold_block").unwrap());
        assert!(!loaded.lit, "unlit chunks are lit again after loading");
        assert!(storage.load_chunk(ChunkPos::new(0, 0), -64, 384, true).unwrap().is_none());

        let weather = crate::world::Weather { raining: true, thundering: false, rain_time: 500, thunder_time: 12000, clear_time: 0, rain_level: 1.0, thunder_level: 0.0 };
        let level = LevelData { name: "world".into(), seed: -99, generator: "flat".into(), spawn: (1, 2, 3), spawn_yaw: 90.0, age: 1234, day_time: 6000, daylight_cycle: false, game_type: 1, hardcore: false, weather, border: crate::world::Border { center_x: 10.5, size: 1000.0, lerp_from: 1000.0, lerp_target: 1000.0, ..Default::default() }, trader_spawn_delay: 1200, trader_spawn_chance: 50, dragon_fight: None };
        storage.save_level(&level).unwrap();
        io.flush();
        assert_eq!(storage.read_level().unwrap().unwrap(), level);
        drop(storage);
        assert!(WorldStorage::open(&dir, io).is_ok(), "the lock is released with the storage");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A flat chunk with one block of `block`, for saving.
    fn marked_chunk(pos: ChunkPos, block: &str) -> SaveChunk {
        let mut chunk = FlatGenerator::new(-64).generate(pos, -64, 384);
        chunk.set_block(3, -50, 3, blocks::default_state(block).unwrap()).unwrap();
        SaveChunk::full(&chunk, true, 0)
    }

    fn mark_of(storage: &WorldStorage, pos: ChunkPos) -> Option<&'static str> {
        storage.load_chunk(pos, -64, 384, true).unwrap().map(|c| blocks::block_of_state(c.get_block(3, -50, 3)).name)
    }

    /// The byte offset of a chunk's sectors in its region file.
    fn data_offset(file: &[u8], pos: ChunkPos) -> usize {
        let at = region_index(pos) * 4;
        (u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) >> 8) as usize * SECTOR
    }

    #[test]
    fn chunks_that_cannot_be_read_are_kept_and_replaced() {
        let dir = temp_dir("unreadable");
        let path = dir.join("region/r.0.0.mca");
        let (garbled, lost, fine) = (ChunkPos::new(1, 1), ChunkPos::new(2, 2), ChunkPos::new(3, 3));
        let entity = |name: &str| vec![Compound::new().with("id", Tag::String(name.into()))];
        {
            let io = ChunkIo::start();
            let storage = WorldStorage::open(&dir, io.clone()).unwrap();
            for pos in [garbled, lost, fine] {
                storage.save_chunk(marked_chunk(pos, "minecraft:gold_block"));
                storage.save_entities(pos, entity("minecraft:cow"));
            }
            io.flush();
        }
        // One chunk's data is garbled, another's header entry points past the end.
        let intact = std::fs::read(&path).unwrap();
        let mut broken = intact.clone();
        let at = data_offset(&broken, garbled);
        broken[at + 20..at + 60].fill(0xAA);
        let entry = region_index(lost) * 4;
        broken[entry..entry + 4].copy_from_slice(&0x00FF_FF01u32.to_be_bytes());
        std::fs::write(&path, &broken).unwrap();
        let entities = std::fs::read(dir.join("entities/r.0.0.mca")).unwrap();

        for run in 0..2 {
            let io = ChunkIo::start();
            let storage = WorldStorage::open(&dir, io.clone()).unwrap();
            for pos in [garbled, lost] {
                assert!(storage.has_chunk(pos));
                if run == 0 {
                    assert_eq!(mark_of(&storage, pos), None, "generated anew");
                    storage.save_chunk(marked_chunk(pos, "minecraft:stone"));
                    // Nor are the entities of the chunk that is not there written over.
                    storage.save_entities(pos, entity("minecraft:pig"));
                    io.flush();
                }
                assert_eq!(mark_of(&storage, pos), Some("minecraft:stone"), "the replacement, run {run}");
                assert_eq!(storage.load_entities(pos).unwrap(), entity("minecraft:pig"));
            }
            assert_eq!(mark_of(&storage, fine), Some("minecraft:gold_block"));
            assert!(std::fs::read(&path).unwrap() == broken, "the region file is as it was");
            assert!(std::fs::read(dir.join("entities/r.0.0.mca")).unwrap() == entities);
        }

        // Repaired, the original is back.
        std::fs::write(&path, &intact).unwrap();
        let storage = WorldStorage::open(&dir, ChunkIo::start()).unwrap();
        assert_eq!(mark_of(&storage, garbled), Some("minecraft:gold_block"));
        assert_eq!(storage.load_entities(garbled).unwrap(), entity("minecraft:cow"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn entity_lists_that_cannot_be_read_are_kept_and_replaced() {
        let dir = temp_dir("unreadable-entities");
        let path = dir.join("entities/r.0.0.mca");
        let pos = ChunkPos::new(4, 5);
        let entity = |name: &str| vec![Compound::new().with("id", Tag::String(name.into()))];
        let io = ChunkIo::start();
        let storage = WorldStorage::open(&dir, io.clone()).unwrap();
        storage.save_chunk(marked_chunk(pos, "minecraft:gold_block"));
        storage.save_entities(pos, entity("minecraft:cow"));
        io.flush();
        drop(storage);
        let mut broken = std::fs::read(&path).unwrap();
        let at = data_offset(&broken, pos);
        broken[at + 5..at + 30].fill(0xAA);
        std::fs::write(&path, &broken).unwrap();

        let storage = WorldStorage::open(&dir, io.clone()).unwrap();
        assert_eq!(mark_of(&storage, pos), Some("minecraft:gold_block"), "the chunk itself is fine");
        assert!(storage.load_entities(pos).unwrap().is_empty());
        storage.save_entities(pos, entity("minecraft:pig"));
        io.flush();
        assert_eq!(storage.load_entities(pos).unwrap(), entity("minecraft:pig"));
        assert!(std::fs::read(&path).unwrap() == broken, "the entity file is as it was");
        // The chunk is still saved in its own place.
        storage.save_chunk(marked_chunk(pos, "minecraft:stone"));
        io.flush();
        assert!(!dir.join("replacements/region").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chunks_of_other_versions_are_errors() {
        let pos = ChunkPos::new(0, 0);
        let nbt = chunk_to_nbt(&marked_chunk(pos, "minecraft:stone"));
        let load = |nbt: &Compound| chunk_from_nbt(nbt, pos, -64, 384, true);
        let version = |v: i32| nbt.clone().with("DataVersion", Tag::Int(v));
        assert!(load(&nbt).unwrap().is_some());
        assert!(load(&version(OLDEST_DATA_VERSION)).unwrap().is_some());
        // Minecraft 1.17.1, 1.12.2, and one to come.
        for v in [2730, 1343, data_version() + 1] {
            assert!(load(&version(v)).is_err(), "DataVersion {v}");
        }
        for key in ["DataVersion", "sections"] {
            let mut without = nbt.clone();
            without.remove(key);
            assert!(load(&without).is_err(), "without {key}");
        }
        assert!(load(&nbt.clone().with("Status", Tag::String("minecraft:noise".into()))).unwrap().is_none(), "terrain not complete: generated again");
        assert!(load(&nbt.clone().with("Status", Tag::String("minecraft:later".into()))).is_err());
    }

    /// Data that does not compress, `n` bytes of it.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut state = seed | 1;
        (0..n)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect()
    }

    #[test]
    fn a_crash_at_any_point_leaves_the_old_or_the_new_chunk() {
        let dir = temp_dir("crash");
        let path = dir.join("r.0.0.mca");
        let (pos, other) = (ChunkPos::new(1, 0), ChunkPos::new(2, 0));
        // What a server started after a crash finds, given what was on disk then.
        let after_crash = |bytes: &[u8], pos: ChunkPos| {
            let copy = dir.join("crashed.mca");
            std::fs::write(&copy, bytes).unwrap();
            RegionFile::open(&copy, false).unwrap().unwrap().read(pos).unwrap().unwrap()
        };
        let disk = || std::fs::read(&path).unwrap();
        let versions: Vec<Vec<u8>> = (0..6).map(|i| noise(10_000, 100 + i)).collect();
        let other_data = noise(9_000, 7);
        let mut region = RegionFile::open(&path, true).unwrap().unwrap();
        region.write(pos, &versions[0]).unwrap();
        region.write(other, &other_data).unwrap();
        for pair in versions.windows(2) {
            let header_before = disk()[..2 * SECTOR].to_vec();
            region.stage(pos, ZLIB, &compress(&pair[1]).unwrap()).unwrap();
            assert_eq!(after_crash(&disk(), pos), pair[0], "written, not committed");
            // Cut short while the new version was being written.
            let new = (region.staged[0].1 >> 8) as usize * SECTOR;
            let mut torn = disk();
            torn[new + 100..new + 3 * SECTOR].fill(0);
            assert_eq!(after_crash(&torn, pos), pair[0], "the new version written in part");

            let synced = region.file.sync_data();
            region.commit(synced).unwrap();
            assert_eq!(after_crash(&disk(), pos), pair[1], "committed");
            // The power went before the new header was on disk, but not what was staged after.
            region.stage(other, ZLIB, &compress(&other_data).unwrap()).unwrap();
            let mut old_header = disk();
            old_header[..2 * SECTOR].copy_from_slice(&header_before);
            assert_eq!(after_crash(&old_header, pos), pair[0], "the old sectors are not used again too early");
            let synced = region.file.sync_data();
            region.commit(synced).unwrap();
            assert_eq!(after_crash(&disk(), other), other_data);
        }
        assert!(disk().len() < 20 * SECTOR, "old sectors are used again: {} sectors", disk().len() / SECTOR);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_region_writes_leave_the_old_chunk() {
        let dir = temp_dir("failed-region");
        let path = dir.join("r.0.0.mca");
        let pos = ChunkPos::new(1, 0);
        let (old, new) = (noise(10_000, 1), noise(10_000, 2));
        let mut region = RegionFile::open(&path, true).unwrap().unwrap();
        region.write(pos, &old).unwrap();
        // The sync fails (a full disk, a broken one).
        region.stage(pos, ZLIB, &compress(&new).unwrap()).unwrap();
        assert!(region.commit(Err(std::io::ErrorKind::StorageFull.into())).is_err());
        assert_eq!(region.read(pos).unwrap().unwrap(), old);
        // Writing fails outright.
        let writable = std::mem::replace(&mut region.file, File::open(&path).unwrap());
        assert!(region.stage(pos, ZLIB, &compress(&new).unwrap()).is_err());
        // Writing the header does.
        region.file = writable.try_clone().unwrap();
        region.stage(pos, ZLIB, &compress(&new).unwrap()).unwrap();
        region.file = File::open(&path).unwrap();
        assert!(region.commit(Ok(())).is_err());
        assert_eq!(region.read(pos).unwrap().unwrap(), old);
        region.file = writable;
        // No two chunks share sectors after all that.
        for x in 2..6 {
            region.write(ChunkPos::new(x, 0), &noise(10_000, x as u64)).unwrap();
        }
        assert_eq!(region.read(pos).unwrap().unwrap(), old);
        region.write(pos, &new).unwrap();
        let mut region = RegionFile::open(&path, false).unwrap().unwrap();
        assert_eq!(region.read(pos).unwrap().unwrap(), new);
        for x in 2..6 {
            assert_eq!(region.read(ChunkPos::new(x, 0)).unwrap().unwrap(), noise(10_000, x as u64));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn player_files_that_cannot_be_read_are_copied() {
        let dir = temp_dir("player-unreadable");
        let io = ChunkIo::start();
        let storage = WorldStorage::open(&dir, io.clone()).unwrap();
        let player = uuid::Uuid::from_u128(7);
        std::fs::create_dir_all(dir.join("playerdata")).unwrap();
        std::fs::write(storage.player_path(player), b"not gzip").unwrap();
        assert!(storage.read_player(player).is_err());
        let copy = storage.keep_unreadable_player(player).unwrap();
        storage.save_player(player, Compound::new().with("Score", Tag::Int(1)));
        assert!(io.flush());
        assert_eq!(std::fs::read(copy).unwrap(), b"not gzip");
        assert!(storage.read_player(player).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_chunk_files_last_as_long_as_the_header_needs_them() {
        let dir = temp_dir("external");
        let (path, external) = (dir.join("r.0.0.mca"), dir.join("c.2.2.mcc"));
        let pos = ChunkPos::new(2, 2);
        let (huge, small) = (noise(1_200_000, 3), noise(5_000, 4));
        let mut region = RegionFile::open(&path, true).unwrap().unwrap();
        region.write(pos, &huge).unwrap();
        region.stage(pos, ZLIB, &compress(&small).unwrap()).unwrap();
        assert_eq!(RegionFile::open(&path, false).unwrap().unwrap().read(pos).unwrap().unwrap(), huge, "until the header changes");
        region.commit(Ok(())).unwrap();
        assert!(external.exists(), "the new header may not be on disk yet");
        region.sync().unwrap();
        assert!(!external.exists());
        assert_eq!(region.read(pos).unwrap().unwrap(), small);
        // Another server's huge chunk, compressed with gzip, replaced up to the header.
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(&huge).unwrap();
        region.write_compressed(pos, 1, &gzip.finish().unwrap()).unwrap();
        assert_eq!(region.read(pos).unwrap().unwrap(), huge);
        let newer = noise(1_200_000, 5);
        region.stage(pos, ZLIB, &compress(&newer).unwrap()).unwrap();
        assert_eq!(RegionFile::open(&path, false).unwrap().unwrap().read(pos).unwrap().unwrap(), newer);
        // Small and at once huge again: the file is in use.
        region.stage(pos, ZLIB, &compress(&small).unwrap()).unwrap();
        region.stage(pos, ZLIB, &compress(&huge).unwrap()).unwrap();
        region.commit(Ok(())).unwrap();
        region.sync().unwrap();
        assert_eq!(region.read(pos).unwrap().unwrap(), huge);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_saves_are_kept_and_tried_again() {
        let dir = temp_dir("retry");
        let io = ChunkIo::start();
        let storage = WorldStorage::open(&dir, io.clone()).unwrap();
        let pos = ChunkPos::new(1, 1);
        let player = uuid::Uuid::from_u128(5);
        // Directories where files should be: nothing can be written.
        let blocked = [dir.join("region/r.0.0.mca"), dir.join("entities/r.0.0.mca"), dir.join("playerdata/00000000-0000-0000-0000-000000000005.dat"), dir.join("level.dat")];
        for path in &blocked {
            std::fs::create_dir_all(path.join("in the way")).unwrap();
        }
        storage.save_chunk(marked_chunk(pos, "minecraft:gold_block"));
        let cow = vec![Compound::new().with("id", Tag::String("minecraft:cow".into()))];
        storage.save_entities(pos, cow.clone());
        storage.save_player(player, Compound::new().with("Score", Tag::Int(3)));
        io.write_file(dir.join("level.dat"), vec![1, 2, 3]);
        assert!(!io.flush(), "it is told that saving failed");
        assert!(!io.flush(), "still");
        assert_eq!(mark_of(&storage, pos), Some("minecraft:gold_block"), "in memory");
        for path in &blocked {
            std::fs::remove_dir_all(path).unwrap();
        }
        assert!(io.flush());
        assert!(storage.pending.lock().is_empty() && storage.pending_entities.lock().is_empty() && storage.pending_players.lock().is_empty());
        assert_eq!(std::fs::read(dir.join("level.dat")).unwrap(), [1, 2, 3]);
        drop(storage);
        let storage = WorldStorage::open(&dir, io.clone()).unwrap();
        assert_eq!(mark_of(&storage, pos), Some("minecraft:gold_block"));
        assert_eq!(storage.load_entities(pos).unwrap(), cow);
        assert_eq!(storage.read_player(player).unwrap().unwrap().i32("Score"), Some(3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Blocks as 26.3 writes them, and as older versions did.
    #[test]
    fn block_states_are_saved_as_vanilla_does() {
        let text = |s: &str| Tag::String(s.to_owned());
        assert_eq!(state_nbt(blocks::default_state("minecraft:grass_block").unwrap()), text("minecraft:grass_block"));
        let slab = blocks::with_property(blocks::default_state("minecraft:oak_slab").unwrap(), "type", "top").unwrap();
        let properties = Compound::new().with("type", text("top")).with("waterlogged", text("false"));
        assert_eq!(state_nbt(slab), Tag::Compound(Compound::new().with("id", text("minecraft:oak_slab")).with("properties", Tag::Compound(properties.clone()))));
        assert_eq!(state_from_nbt(&state_nbt(slab)), Some(slab));
        assert_eq!(state_from_nbt(&Tag::Compound(Compound::new().with("Name", text("minecraft:oak_slab")).with("Properties", Tag::Compound(properties)))), Some(slab));

        // Both kinds in one list, which has values of one type only.
        let mut section = Section::filled(slab, 0);
        section.set(0, 0, 0, blocks::default_state("minecraft:stone").unwrap());
        let saved = block_states_nbt(&section);
        let palette = saved.list("palette").unwrap();
        assert!(palette.iter().all(|t| t.as_compound().is_some()));
        assert!(palette.contains(&Tag::Compound(Compound::new().with("", text("minecraft:stone")))));
        let mut unknown = 0;
        assert_eq!(Section { blocks: read_block_states(&saved, &mut unknown).unwrap(), ..section }.get(0, 0, 0), blocks::default_state("minecraft:stone").unwrap());
        assert_eq!(unknown, 0);

        // A chunk this server wrote in the old form is written anew.
        let pos = ChunkPos::new(0, 0);
        let mut nbt = chunk_to_nbt(&marked_chunk(pos, "minecraft:gold_block"));
        let load = |nbt: &Compound| chunk_from_nbt(nbt, pos, -64, 384, true).unwrap().unwrap();
        assert!(!load(&nbt).dirty);
        let Some(Tag::List(sections)) = nbt.get_mut("sections") else { panic!() };
        let section = sections.iter_mut().filter_map(Tag::as_compound_mut).find(|s| s.i32("Y") == Some(1)).unwrap();
        section.insert("block_states", Tag::Compound(Compound::new().with("palette", Tag::List(vec![Tag::Compound(Compound::new().with("Name", text("minecraft:stone")))]))));
        let old = load(&nbt);
        assert!(old.dirty);
        assert_eq!(old.get_block(0, 16, 0), blocks::default_state("minecraft:stone").unwrap());
    }

    #[test]
    fn chunks_with_unknown_blocks_are_copied_before_they_change() {
        let dir = temp_dir("unknown");
        let pos = ChunkPos::new(1, 1);
        let mut nbt = chunk_to_nbt(&marked_chunk(pos, "minecraft:gold_block"));
        let Some(Tag::List(sections)) = nbt.get_mut("sections") else { panic!() };
        let section = sections.iter_mut().filter_map(Tag::as_compound_mut).find(|s| s.i32("Y") == Some(1)).unwrap();
        section.insert("block_states", Tag::Compound(Compound::new().with("palette", Tag::List(vec![Tag::Compound(Compound::new().with("Name", Tag::String("mod:machine".into())))]))));
        let mut bytes = Vec::new();
        paper_nbt::write_named(&mut bytes, "", &nbt);
        std::fs::create_dir_all(dir.join("region")).unwrap();
        RegionFile::open(&dir.join("region/r.0.0.mca"), true).unwrap().unwrap().write(pos, &bytes).unwrap();

        let io = ChunkIo::start();
        let storage = WorldStorage::open(&dir, io.clone()).unwrap();
        assert_eq!(mark_of(&storage, pos), Some("minecraft:gold_block"));
        let copy = dir.join("originals/region/r.0.0.mca");
        assert!(!copy.exists(), "nothing is lost yet");
        for block in ["minecraft:stone", "minecraft:dirt"] {
            storage.save_chunk(marked_chunk(pos, block));
            io.flush();
            assert_eq!(mark_of(&storage, pos), Some(block));
            assert!(RegionFile::open(&copy, false).unwrap().unwrap().read(pos).unwrap().unwrap() == bytes, "the chunk as it was");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
