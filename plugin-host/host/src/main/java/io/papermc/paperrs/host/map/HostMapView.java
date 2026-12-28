package io.papermc.paperrs.host.map;

import io.papermc.paperrs.host.bridge.Values;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import org.bukkit.World;
import org.bukkit.entity.Player;
import org.bukkit.map.MapRenderer;
import org.bukkit.map.MapView;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;

/**
 * A map ({@code CraftMapView}). Its settings live in the server; the renderers and what they
 * drew live here. A map starts with the vanilla renderer, which the server draws itself, so
 * nothing is asked of this host while no plugin adds one.
 */
public final class HostMapView implements MapView {
    private final HostMaps maps;
    private final int id;
    private final List<MapRenderer> renderers = new ArrayList<>(List.of(new Vanilla()));
    /** One canvas per renderer, per player for contextual ones (null: everyone's). */
    private final Map<MapRenderer, Map<UUID, HostMapCanvas>> canvases = new HashMap<>();
    /** What each player was last answered, to say when nothing changed. */
    private final Map<UUID, List<Object>> sent = new HashMap<>();

    /** Stands for the picture the server draws from the world. */
    private static final class Vanilla extends MapRenderer {
        @Override
        public void render(final @NotNull MapView map, final org.bukkit.map.@NotNull MapCanvas canvas, final @NotNull Player player) {
        }
    }

    HostMapView(final HostMaps maps, final int id) {
        this.maps = maps;
        this.id = id;
    }

    private Map<String, Object> info() {
        return Values.map(this.maps.call("map.info", Values.of("id", this.id)));
    }

    private void set(final String key, final Object value) {
        this.maps.call("map.set", Values.of("id", this.id, key, value));
    }

    byte[] base() {
        return (byte[]) this.maps.call("map.colors", Values.of("id", this.id));
    }

    @Override
    public int getId() {
        return this.id;
    }

    @Override
    public boolean isVirtual() {
        return !this.renderers.isEmpty() && !(this.renderers.get(0) instanceof Vanilla);
    }

    @Override
    public @NotNull Scale getScale() {
        return Scale.values()[Values.i32(this.info(), "scale", 0)];
    }

    @Override
    public void setScale(final @NotNull Scale scale) {
        this.set("scale", scale.ordinal());
    }

    @Override
    public int getCenterX() {
        return Values.i32(this.info(), "x", 0);
    }

    @Override
    public int getCenterZ() {
        return Values.i32(this.info(), "z", 0);
    }

    @Override
    public void setCenterX(final int x) {
        this.set("x", x);
    }

    @Override
    public void setCenterZ(final int z) {
        this.set("z", z);
    }

    @Override
    public @Nullable World getWorld() {
        final String world = Values.str(this.info(), "world", null);
        return world == null ? null : this.maps.world(world);
    }

    @Override
    public void setWorld(final @NotNull World world) {
        this.set("world", world.getName());
    }

    @Override
    public boolean isTrackingPosition() {
        return Values.bool(this.info(), "tracking", false);
    }

    @Override
    public void setTrackingPosition(final boolean tracking) {
        this.set("tracking", tracking);
    }

    @Override
    public boolean isUnlimitedTracking() {
        return Values.bool(this.info(), "unlimited", false);
    }

    @Override
    public void setUnlimitedTracking(final boolean unlimited) {
        this.set("unlimited", unlimited);
    }

    @Override
    public boolean isLocked() {
        return Values.bool(this.info(), "locked", false);
    }

    @Override
    public void setLocked(final boolean locked) {
        this.set("locked", locked);
    }

    @Override
    public @NotNull List<MapRenderer> getRenderers() {
        return new ArrayList<>(this.renderers);
    }

    @Override
    public void addRenderer(final @NotNull MapRenderer renderer) {
        if (!this.renderers.contains(renderer)) {
            this.renderers.add(renderer);
            this.canvases.put(renderer, new HashMap<>());
            renderer.initialize(this);
            this.publish();
        }
    }

    @Override
    public boolean removeRenderer(final @Nullable MapRenderer renderer) {
        if (!this.renderers.remove(renderer)) {
            return false;
        }
        this.canvases.remove(renderer);
        this.publish();
        return true;
    }

    /** Tells the server whether to ask here, and whether its own picture still shows. */
    private void publish() {
        this.sent.clear();
        final boolean vanilla = this.renderers.stream().anyMatch(r -> r instanceof Vanilla);
        final boolean plugins = this.renderers.stream().anyMatch(r -> !(r instanceof Vanilla));
        this.maps.call("map.renderers", Values.of("id", this.id, "vanilla", vanilla, "plugins", plugins));
    }

    /** Runs the plugins' renderers for a player and answers what they show. */
    Map<String, Object> render(final Player player, final boolean full) {
        final byte[] pixels = new byte[HostMapCanvas.PIXELS];
        java.util.Arrays.fill(pixels, HostMapCanvas.UNSET);
        final List<Object> cursors = new ArrayList<>();
        for (final MapRenderer renderer : new ArrayList<>(this.renderers)) {
            if (renderer instanceof Vanilla) {
                continue;
            }
            final Map<UUID, HostMapCanvas> per = this.canvases.computeIfAbsent(renderer, r -> new HashMap<>());
            final HostMapCanvas canvas = per.computeIfAbsent(renderer.isContextual() ? player.getUniqueId() : null, k -> new HostMapCanvas(this));
            canvas.newDrawing();
            try {
                renderer.render(this, canvas, player);
            } catch (final Throwable t) {
                org.bukkit.Bukkit.getLogger().log(java.util.logging.Level.SEVERE, "A map renderer failed for map " + this.id, t);
            }
            canvas.paint(pixels, cursors);
        }
        final List<Object> now = List.of(java.util.Arrays.hashCode(pixels), cursors.toString());
        if (!full && now.equals(this.sent.get(player.getUniqueId()))) {
            return Values.of("unchanged", true);
        }
        this.sent.put(player.getUniqueId(), now);
        return Values.of("pixels", pixels, "cursors", cursors);
    }

    void forget(final UUID player) {
        this.sent.remove(player);
        this.canvases.values().forEach(per -> per.remove(player));
    }
}
