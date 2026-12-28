package io.papermc.paperrs.host.item;

import io.papermc.paperrs.host.HostVersions;
import io.papermc.paperrs.host.bridge.Values;
import java.util.LinkedHashMap;
import java.util.Map;
import org.bukkit.Bukkit;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.inventory.ItemStack;
import org.jetbrains.annotations.Nullable;

/**
 * Item stacks in vanilla's saved form. The server converts between it and the network bytes
 * the components are held in ({@code src/plugins/item_format}).
 */
final class ItemSerialization {
    private ItemSerialization() {
    }

    private static Object call(final String method, final Object... args) {
        return ((CraftServer) Bukkit.getServer()).call(method, Values.of(args));
    }

    /** Gzipped NBT with a {@code DataVersion}. */
    static byte[] toBytes(final HostItemStack stack) {
        com.google.common.base.Preconditions.checkArgument(!stack.isEmpty(), "air cannot be serialized");
        return (byte[]) call("item.to_bytes", "item", HostItemStack.toValue(stack));
    }

    static ItemStack fromBytes(final byte[] bytes) {
        return HostItemStack.fromValue(call("item.from_bytes", "bytes", bytes));
    }

    /** The map {@code ItemStack#serialize} returns, with each component as SNBT text. */
    static Map<String, Object> toMap(final HostItemStack stack) {
        final Map<String, Object> out = new LinkedHashMap<>();
        out.put("DataVersion", HostVersions.DATA_VERSION);
        if (stack.isEmpty()) {
            out.put("id", "minecraft:air");
        } else {
            final Map<String, Object> saved = Values.map(call("item.to_map", "item", HostItemStack.toValue(stack)));
            out.put("id", saved.get("id"));
            out.put("count", ((Number) saved.get("count")).intValue());
            for (String key : new String[] {"components", "paper-rs:raw"}) {
                if (saved.get(key) != null) {
                    out.put(key, new LinkedHashMap<>(Values.map(saved.get(key))));
                }
            }
        }
        out.put("schema_version", 1);
        return out;
    }

    static ItemStack fromMap(final Map<String, Object> args) {
        final Object id = args.get("id");
        com.google.common.base.Preconditions.checkArgument(id != null, "an item without an id");
        if ("minecraft:air".equals(id) || "air".equals(id)) {
            return HostItemStack.empty();
        }
        final Map<String, Object> saved = new LinkedHashMap<>();
        for (String key : new String[] {"DataVersion", "id", "count", "components", "paper-rs:raw"}) {
            final @Nullable Object value = args.get(key);
            if (value != null) {
                saved.put(key, value instanceof Number number ? number.intValue() : value);
            }
        }
        return HostItemStack.fromValue(call("item.from_map", "map", saved));
    }
}
