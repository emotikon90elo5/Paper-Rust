package io.papermc.paperrs.host.item;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.papermc.paperrs.host.bridge.Codec;
import io.papermc.paperrs.host.bridge.Values;
import java.util.Base64;
import java.util.List;
import java.util.Map;
import org.bukkit.Material;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

/**
 * Items written in Paper-RS's earlier forms still load, and unknown components with them. The
 * vanilla form needs the server, so the integration tests cover it.
 */
class ItemSerializationTest {
    private static Map<String, Object> value() {
        return Values.of("item", "minecraft:stick", "count", 3,
            "raw", List.of(List.of((long) ItemComponents.typeId(ItemComponents.DAMAGE), new byte[] {5}),
                List.of((long) ItemComponents.typeId("minecraft:creative_slot_lock"), new byte[0])));
    }

    @Test
    void earlierBytesAreRead() {
        final byte[] encoded = Codec.encodeValue(value());
        final byte[] bytes = new byte[4 + encoded.length];
        System.arraycopy(new byte[] {'P', 'R', 'S', 1}, 0, bytes, 0, 4);
        System.arraycopy(encoded, 0, bytes, 4, encoded.length);
        assertEquals(HostItemStack.fromValue(value()), HostItemStack.deserializeBytes(bytes));
    }

    @Test
    void earlierMapsAreRead() {
        final Map<String, Object> components = value();
        components.remove("item");
        components.remove("count");
        final ItemStack read = HostItemStack.deserialize(Values.of("DataVersion", 1, "id", "minecraft:stick", "count", 3,
            "paper-rs:components", Base64.getEncoder().encodeToString(Codec.encodeValue(components)), "schema_version", 1));
        assertEquals(Material.STICK, read.getType());
        assertEquals(3, read.getAmount());
        assertTrue(read.equals(HostItemStack.fromValue(value())));
    }
}
