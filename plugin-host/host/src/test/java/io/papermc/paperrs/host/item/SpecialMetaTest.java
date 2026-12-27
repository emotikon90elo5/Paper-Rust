package io.papermc.paperrs.host.item;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.papermc.paperrs.host.Unsupported;
import io.papermc.paperrs.host.bridge.Codec;
import io.papermc.paperrs.host.bridge.Values;
import io.papermc.paperrs.host.data.HostData;
import io.papermc.paperrs.host.world.HostBlockData;
import java.util.List;
import java.util.Map;
import net.kyori.adventure.text.Component;
import org.bukkit.Material;
import org.bukkit.Registry;
import org.bukkit.block.data.Bisected;
import org.bukkit.block.data.type.Stairs;
import org.bukkit.entity.EntityType;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.ArmorMeta;
import org.bukkit.inventory.meta.BlockDataMeta;
import org.bukkit.inventory.meta.BundleMeta;
import org.bukkit.inventory.meta.CrossbowMeta;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.inventory.meta.SpawnEggMeta;
import org.bukkit.inventory.meta.trim.ArmorTrim;
import org.bukkit.inventory.meta.trim.TrimMaterial;
import org.bukkit.inventory.meta.trim.TrimPattern;
import org.junit.jupiter.api.Test;

/** Bundle, crossbow, armour, block data and spawn egg metas: meta to item to meta, and across the bridge. */
class SpecialMetaTest {
    /** The stack with {@code meta}, after a trip through the bridge's bytes. */
    private static HostItemStack sent(final Material type, final ItemMeta meta) {
        final HostItemStack stack = new HostItemStack(type, 1);
        assertTrue(stack.setItemMeta(meta));
        assertEquals(meta, stack.getItemMeta(), "meta to item to meta");
        final HostItemStack back = HostItemStack.fromValue(Codec.decodeValue(Codec.encodeValue(HostItemStack.toValue(stack))));
        assertEquals(stack, back, "across the bridge");
        assertEquals(stack.hashCode(), back.hashCode());
        assertEquals(meta, back.getItemMeta());
        return back;
    }

    private static ItemMeta meta(final Material type) {
        return HostItemFactory.INSTANCE.getItemMeta(type);
    }

    private static byte[] component(final ItemStack stack, final String type) {
        return ((HostItemStack) stack).components().raw(type);
    }

    /** A stack as the server sends one: its component as bytes, and nothing else. */
    private static HostItemStack fromServer(final String item, final String component, final byte[] bytes, final Map<String, Object> more) {
        final Map<String, Object> value = Values.of("item", item, "count", 1,
            "raw", List.of(List.of((long) ItemComponents.typeId(component), bytes)));
        value.putAll(more);
        return HostItemStack.fromValue(value);
    }

    @Test
    void bundles() {
        final BundleMeta meta = (BundleMeta) meta(Material.BUNDLE);
        assertFalse(meta.hasItems());
        assertEquals(List.of(), meta.getItems());

        final HostItemStack diamonds = new HostItemStack(Material.DIAMOND, 5);
        final ItemMeta named = diamonds.getItemMeta();
        named.displayName(Component.text("Shiny"));
        diamonds.setItemMeta(named);
        meta.addItem(diamonds);
        diamonds.setAmount(1);
        assertEquals(5, meta.getItems().getFirst().getAmount(), "the bundle holds its own copy");
        meta.getItems().getFirst().setAmount(2);
        assertEquals(5, meta.getItems().getFirst().getAmount(), "and hands out copies");
        assertThrows(UnsupportedOperationException.class, () -> meta.getItems().clear());

        final BundleMeta nested = (BundleMeta) meta(Material.BUNDLE);
        final HostItemStack inner = new HostItemStack(Material.RED_BUNDLE, 1);
        inner.setItemMeta(meta);
        nested.setItems(List.of(inner, new HostItemStack(Material.STICK, 3)));
        final BundleMeta back = (BundleMeta) sent(Material.BUNDLE, nested).getItemMeta();
        assertEquals(2, back.getItems().size());
        assertEquals(Component.text("Shiny"), ((BundleMeta) back.getItems().getFirst().getItemMeta()).getItems().getFirst().getItemMeta().displayName());

        assertThrows(IllegalArgumentException.class, () -> nested.addItem(null));
        assertThrows(IllegalArgumentException.class, () -> nested.addItem(HostItemStack.empty()));
        assertThrows(IllegalArgumentException.class, () -> nested.setItems(java.util.Arrays.asList(diamonds, HostItemStack.empty())));
        assertEquals(2, nested.getItems().size(), "a refused list changes nothing");

        final BundleMeta clone = (BundleMeta) nested.clone();
        clone.addItem(diamonds);
        assertEquals(2, nested.getItems().size());
        assertFalse(clone.equals(nested));
        nested.setItems(null);
        assertFalse(nested.hasItems());
        assertEquals(meta(Material.BUNDLE), nested);
    }

    @Test
    void itemsTheServerCannotDecodeAreNotCalledNone() {
        final HostItemStack unread = fromServer("minecraft:bundle", "minecraft:bundle_contents", new byte[] {1, 99}, Map.of());
        final BundleMeta meta = (BundleMeta) unread.getItemMeta();
        assertThrows(Unsupported.class, meta::getItems);
        assertEquals(unread, HostItemStack.fromValue(HostItemStack.toValue(unread)), "it goes back as it came");

        // With the server's reading of it beside the bytes, it is the same as one set here.
        final HostItemStack read = fromServer("minecraft:crossbow", "minecraft:charged_projectiles", new byte[] {1, 1, 1, 0, 0},
            Map.of("projectiles", List.of(Values.of("item", "minecraft:arrow", "count", 1))));
        final CrossbowMeta loaded = (CrossbowMeta) read.getItemMeta();
        assertEquals(List.of(new HostItemStack(Material.ARROW, 1)), loaded.getChargedProjectiles());
        final CrossbowMeta made = (CrossbowMeta) meta(Material.CROSSBOW);
        made.addChargedProjectile(new HostItemStack(Material.ARROW, 1));
        assertEquals(made, loaded);
    }

    @Test
    void crossbows() {
        final CrossbowMeta meta = (CrossbowMeta) meta(Material.CROSSBOW);
        assertFalse(meta.hasChargedProjectiles());
        assertThrows(IllegalArgumentException.class, () -> meta.addChargedProjectile(new HostItemStack(Material.STICK, 1)));
        assertThrows(IllegalArgumentException.class, () -> meta.addChargedProjectile(null));
        meta.setChargedProjectiles(List.of(new HostItemStack(Material.ARROW, 1), new HostItemStack(Material.FIREWORK_ROCKET, 1)));
        meta.addChargedProjectile(new HostItemStack(Material.SPECTRAL_ARROW, 1));
        final CrossbowMeta back = (CrossbowMeta) sent(Material.CROSSBOW, meta).getItemMeta();
        assertEquals(List.of(Material.ARROW, Material.FIREWORK_ROCKET, Material.SPECTRAL_ARROW),
            back.getChargedProjectiles().stream().map(ItemStack::getType).toList());
        back.setChargedProjectiles(null);
        assertFalse(back.hasChargedProjectiles());
        assertEquals(3, meta.getChargedProjectiles().size());
    }

    @Test
    void armourTrims() {
        final ArmorMeta meta = (ArmorMeta) meta(Material.IRON_CHESTPLATE);
        assertFalse(meta.hasTrim());
        assertNull(meta.getTrim());
        final ArmorTrim trim = new ArmorTrim(TrimMaterial.QUARTZ, TrimPattern.SENTRY);
        meta.setTrim(trim);
        final HostItemStack stack = sent(Material.IRON_CHESTPLATE, meta);
        assertEquals(trim, ((ArmorMeta) stack.getItemMeta()).getTrim());
        // A registry holder is its id plus one: material, then pattern.
        final int material = HostData.get().registry("minecraft:trim_material").indexOf("minecraft:quartz");
        final int pattern = HostData.get().registry("minecraft:trim_pattern").indexOf("minecraft:sentry");
        assertArrayEquals(new byte[] {(byte) (material + 1), (byte) (pattern + 1)}, component(stack, "minecraft:trim"));
        for (final TrimMaterial m : Registry.TRIM_MATERIAL) {
            for (final TrimPattern p : Registry.TRIM_PATTERN) {
                meta.setTrim(new ArmorTrim(m, p));
                assertEquals(new ArmorTrim(m, p), meta.getTrim());
            }
        }
        meta.setTrim(null);
        assertFalse(meta.hasTrim());
        // Leather armour can be trimmed and dyed.
        assertTrue(meta(Material.LEATHER_BOOTS) instanceof ArmorMeta);
        // A trim defined inline is not made into one of the registry's.
        final ArmorMeta inline = (ArmorMeta) fromServer("minecraft:iron_boots", "minecraft:trim", new byte[] {0, 0}, Map.of()).getItemMeta();
        assertTrue(inline.hasTrim());
        assertThrows(Unsupported.class, inline::getTrim);
    }

    @Test
    void blockData() {
        final BlockDataMeta meta = (BlockDataMeta) meta(Material.OAK_STAIRS);
        assertFalse(meta.hasBlockData());
        meta.setBlockData(HostBlockData.parse(null, "minecraft:oak_stairs[half=top]"));
        final HostItemStack stack = sent(Material.OAK_STAIRS, meta);
        final Stairs stairs = (Stairs) ((BlockDataMeta) stack.getItemMeta()).getBlockData(Material.OAK_STAIRS);
        assertEquals(Bisected.Half.TOP, stairs.getHalf());
        assertArrayEquals(new byte[] {1, 4, 'h', 'a', 'l', 'f', 3, 't', 'o', 'p'}, component(stack, "minecraft:block_state"));
        stairs.setHalf(Bisected.Half.BOTTOM);
        assertEquals(meta, stack.getItemMeta(), "what is read is a copy");
        meta.setBlockData(null);
        assertFalse(meta.hasBlockData());
    }

    @Test
    void spawnEggs() {
        final SpawnEggMeta meta = (SpawnEggMeta) meta(Material.PIG_SPAWN_EGG);
        assertNull(meta.getCustomSpawnedType());
        assertNull(meta.getSpawnedEntity());
        assertThrows(UnsupportedOperationException.class, meta::getSpawnedType);
        assertThrows(IllegalArgumentException.class, () -> meta.setCustomSpawnedType(EntityType.UNKNOWN));
        meta.setCustomSpawnedType(EntityType.ZOMBIE);
        final HostItemStack stack = sent(Material.PIG_SPAWN_EGG, meta);
        assertEquals(EntityType.ZOMBIE, ((SpawnEggMeta) stack.getItemMeta()).getCustomSpawnedType());
        // What vanilla 26.3 writes for {id: "minecraft:zombie"}: the type, then an empty compound.
        assertArrayEquals(new byte[] {(byte) 0x9a, 1, 10, 0}, component(stack, "minecraft:entity_data"));
        assertThrows(Unsupported.class, meta::getSpawnedEntity);
        meta.setCustomSpawnedType(null);
        assertNull(meta.getCustomSpawnedType());
        assertEquals(meta(Material.PIG_SPAWN_EGG), meta);

        // The entity's other data stays when its type is changed.
        final Nbt.Compound data = new Nbt.Compound();
        data.put("NoAI", (byte) 1);
        final SpawnEggMeta given = (SpawnEggMeta) fromServer("minecraft:pig_spawn_egg", "minecraft:entity_data",
            MetaCodecs.writeEntityData(new MetaCodecs.EntityData(154, data)), Map.of()).getItemMeta();
        given.setCustomSpawnedType(EntityType.COW);
        final HostItemStack changed = sent(Material.PIG_SPAWN_EGG, given);
        assertEquals((byte) 1, MetaCodecs.readEntityData(component(changed, "minecraft:entity_data")).data().get("NoAI"));
    }
}
