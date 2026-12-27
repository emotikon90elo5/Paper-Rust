package io.papermc.paperrs.host.world;

import java.util.LinkedHashMap;
import java.util.Map;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;

/**
 * {@code BlockData#rotate} and {@code #mirror}: what a turned or mirrored block's properties
 * become, as vanilla's {@code Block#rotate} and {@code #mirror} overrides have it. Checked
 * against the 26.3 server for every block state.
 */
final class HostBlockTransforms {
    private static final String[] HORIZONTAL = {"north", "east", "south", "west"};

    private HostBlockTransforms() {
    }

    /** A direction turned {@code quarters} times clockwise, seen from above; up and down stay. */
    private static String turn(final String direction, final int quarters) {
        for (int i = 0; i < HORIZONTAL.length; i++) {
            if (HORIZONTAL[i].equals(direction)) {
                return HORIZONTAL[(i + quarters) % 4];
            }
        }
        return direction;
    }

    /** {@code LEFT_RIGHT} swaps north and south, {@code FRONT_BACK} east and west. */
    private static String flip(final String direction, final Mirror mirror) {
        return switch (direction) {
            case "north" -> mirror == Mirror.LEFT_RIGHT ? "south" : direction;
            case "south" -> mirror == Mirror.LEFT_RIGHT ? "north" : direction;
            case "east" -> mirror == Mirror.FRONT_BACK ? "west" : direction;
            case "west" -> mirror == Mirror.FRONT_BACK ? "east" : direction;
            default -> direction;
        };
    }

    /** A rail's shape with its directions mapped, named as vanilla does (north or south first). */
    private static String rail(final String shape, final java.util.function.UnaryOperator<String> map) {
        if (shape.startsWith("ascending_")) {
            return "ascending_" + map.apply(shape.substring(10));
        }
        final int split = shape.indexOf('_');
        final String a = map.apply(shape.substring(0, split));
        final String b = map.apply(shape.substring(split + 1));
        return switch (a) {
            case "north" -> b.equals("south") ? "north_south" : "north_" + b;
            case "south" -> b.equals("north") ? "north_south" : "south_" + b;
            default -> b.equals("north") || b.equals("south") ? b + "_" + a : "east_west";
        };
    }

    /** The properties naming directions, mapped: facings, sides, rail shapes, orientations. */
    private static void map(final Map<String, String> values, final java.util.function.UnaryOperator<String> map) {
        final Map<String, String> before = new LinkedHashMap<>(values);
        for (final String side : HORIZONTAL) {
            if (before.containsKey(side)) {
                values.put(map.apply(side), before.get(side));
            }
        }
        values.computeIfPresent("facing", (k, v) -> map.apply(v));
        values.computeIfPresent("orientation", (k, v) -> {
            final int split = v.indexOf('_');
            return map.apply(v.substring(0, split)) + "_" + map.apply(v.substring(split + 1));
        });
        values.computeIfPresent("shape", (k, v) -> v.startsWith("ascending_") || v.contains("north") || v.contains("south") || v.equals("east_west") ? rail(v, map) : v);
    }

    /** Blocks with sides that vanilla neither turns nor mirrors. */
    private static boolean fixed(final String block) {
        return block.equals("minecraft:fire") || block.equals("minecraft:chorus_plant");
    }

    static void rotate(final String block, final Map<String, String> values, final StructureRotation rotation) {
        final int quarters = switch (rotation) {
            case NONE -> 0;
            case CLOCKWISE_90 -> 1;
            case CLOCKWISE_180 -> 2;
            case COUNTERCLOCKWISE_90 -> 3;
        };
        if (quarters == 0 || fixed(block)) {
            return;
        }
        map(values, d -> turn(d, quarters));
        if (quarters != 2) {
            values.computeIfPresent("axis", (k, v) -> v.equals("x") ? "z" : v.equals("z") ? "x" : v);
        }
        values.computeIfPresent("rotation", (k, v) -> Integer.toString((Integer.parseInt(v) + 4 * quarters) % 16));
    }

    static void mirror(final String block, final Map<String, String> values, final Mirror mirror) {
        // Anvils are turned but not mirrored.
        if (mirror == Mirror.NONE || fixed(block) || block.endsWith("anvil")) {
            return;
        }
        // Stairs mirrored across the way they face turn their corners the other way; vanilla
        // leaves inner corners as they were when mirroring front to back.
        final String facing = values.get("facing");
        if (facing != null && !facing.equals(flip(facing, mirror))) {
            values.computeIfPresent("shape", (k, v) -> mirror == Mirror.FRONT_BACK && v.startsWith("inner_") ? v
                : v.endsWith("_left") ? v.replace("_left", "_right") : v.replace("_right", "_left"));
        }
        map(values, d -> flip(d, mirror));
        // Sixteenths of a turn from south.
        values.computeIfPresent("rotation", (k, v) -> Integer.toString(((mirror == Mirror.LEFT_RIGHT ? 24 : 16) - Integer.parseInt(v)) % 16));
        values.computeIfPresent("hinge", (k, v) -> v.equals("left") ? "right" : "left");
    }
}
