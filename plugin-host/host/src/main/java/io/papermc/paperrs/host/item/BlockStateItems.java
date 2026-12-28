package io.papermc.paperrs.host.item;

import io.papermc.paperrs.host.Components;
import io.papermc.paperrs.host.HostProxies;
import io.papermc.paperrs.host.data.HostData;
import io.papermc.paperrs.host.world.HostBlockState;
import java.util.ArrayList;
import java.util.List;
import org.bukkit.Material;
import org.bukkit.block.BlockState;
import org.bukkit.inventory.ItemStack;

/**
 * {@code BlockStateMeta}: the block entity an item holds. As in vanilla, it is spread over the
 * item's components: the items of a container, a banner's patterns and the custom name have
 * their own, and the rest is {@code minecraft:block_entity_data}.
 */
final class BlockStateItems {
    private static final String BLOCK_ENTITY_DATA = "minecraft:block_entity_data";
    private static final String BANNER_PATTERNS = "minecraft:banner_patterns";

    private BlockStateItems() {
    }

    static boolean has(final ItemComponents components) {
        return components.has(BLOCK_ENTITY_DATA) || components.has(ItemComponents.CONTAINER) || components.has(BANNER_PATTERNS);
    }

    static void clear(final ItemComponents components) {
        components.unset(BLOCK_ENTITY_DATA);
        components.unset(ItemComponents.CONTAINER);
        components.unset(BANNER_PATTERNS);
    }

    /** The block entity type of a block item (vanilla's names where they differ). */
    private static String entityType(final Material type) {
        final String key = type.getKey().getKey();
        if (key.endsWith("shulker_box")) {
            return "minecraft:shulker_box";
        }
        if (key.endsWith("_banner")) {
            return "minecraft:banner";
        }
        return "minecraft:" + switch (key) {
            case "spawner" -> "mob_spawner";
            case "bee_nest" -> "beehive";
            case "soul_campfire" -> "campfire";
            default -> key;
        };
    }

    static BlockState get(final Material type, final ItemComponents components) {
        Nbt.Compound tile = new Nbt.Compound();
        final byte[] data = components.raw(BLOCK_ENTITY_DATA);
        if (data != null) {
            final ItemComponents.In in = new ItemComponents.In(data);
            in.varInt();
            tile = Nbt.readCompound(java.util.Arrays.copyOfRange(data, in.position(), data.length));
        }
        final byte[] patterns = components.raw(BANNER_PATTERNS);
        if (patterns != null) {
            tile.put("patterns", patternTags(patterns));
        }
        final List<ItemStack> contents = new ArrayList<>(components.containerSlots());
        return HostBlockState.detached(type, tile, Components.fromJson(components.nameJson()), contents);
    }

    static void set(final Material type, final ItemComponents components, final BlockState state) {
        final HostBlockState source = HostProxies.implOf(state, HostBlockState.class);
        if (source == null) {
            throw new IllegalArgumentException("not a block state made by Paper-RS: " + state);
        }
        final List<HostItemStack> slots = new ArrayList<>();
        for (final ItemStack item : source.exportContents()) {
            slots.add(HostItemStack.copyOf(item));
        }
        final Nbt.Compound tile = source.exportTile();
        final Object patterns = tile.remove("patterns");
        for (final String key : new String[] {"id", "x", "y", "z", "Items", "CustomName"}) {
            tile.remove(key);
        }
        components.setContainerSlots(slots);
        setPatterns(components, patterns instanceof Nbt.NbtList list ? list : null);
        final net.kyori.adventure.text.Component name = source.customName();
        if (name != null) {
            components.setNameJson(Components.toJson(name));
        }
        if (tile.isEmpty()) {
            components.unset(BLOCK_ENTITY_DATA);
            return;
        }
        final int id = HostData.get().registry("minecraft:block_entity_type").indexOf(entityType(type));
        if (id < 0) {
            throw new IllegalArgumentException(type + " has no block entity");
        }
        final ItemComponents.Out out = new ItemComponents.Out();
        out.varInt(id);
        out.raw(Nbt.writeCompound(tile));
        components.setRaw(BLOCK_ENTITY_DATA, out.toByteArray());
    }

    /** {@code banner_patterns}: a count, then each layer's pattern (registry id plus one) and dye. */
    private static Nbt.NbtList patternTags(final byte[] bytes) {
        final Nbt.NbtList out = new Nbt.NbtList(Nbt.COMPOUND);
        final ItemComponents.In in = new ItemComponents.In(bytes);
        final List<String> ids = HostData.get().registry("minecraft:banner_pattern");
        for (int i = in.varInt(); i > 0; i--) {
            final int pattern = in.varInt() - 1;
            if (pattern < 0 || pattern >= ids.size()) {
                throw io.papermc.paperrs.host.Unsupported.feature("Banner patterns defined inline");
            }
            final Nbt.Compound layer = new Nbt.Compound();
            layer.put("pattern", ids.get(pattern));
            layer.put("color", org.bukkit.DyeColor.values()[in.varInt()].name().toLowerCase(java.util.Locale.ROOT));
            out.add(layer);
        }
        return out;
    }

    private static void setPatterns(final ItemComponents components, final Nbt.@org.jetbrains.annotations.Nullable NbtList list) {
        if (list == null || list.isEmpty()) {
            components.unset(BANNER_PATTERNS);
            return;
        }
        final List<String> ids = HostData.get().registry("minecraft:banner_pattern");
        final ItemComponents.Out out = new ItemComponents.Out();
        out.varInt(list.size());
        for (final Object entry : list) {
            final Nbt.Compound layer = (Nbt.Compound) entry;
            out.varInt(ids.indexOf(String.valueOf(layer.get("pattern"))) + 1);
            out.varInt(org.bukkit.DyeColor.valueOf(String.valueOf(layer.get("color")).toUpperCase(java.util.Locale.ROOT)).ordinal());
        }
        components.setRaw(BANNER_PATTERNS, out.toByteArray());
    }
}
