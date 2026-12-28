package io.papermc.paperrs.host.map;

import io.papermc.paperrs.host.bridge.Values;
import java.util.HashMap;
import java.util.Map;
import java.util.function.BiFunction;
import java.util.function.Function;
import org.bukkit.World;
import org.bukkit.entity.Player;
import org.bukkit.event.server.MapInitializeEvent;
import org.bukkit.map.MapView;
import org.jetbrains.annotations.Nullable;

/** The maps plugins were handed, and what the server asks of them. */
public final class HostMaps {
    private final BiFunction<String, Map<String, Object>, Object> server;
    private final Function<String, @Nullable World> worlds;
    private final Map<Integer, HostMapView> views = new HashMap<>();

    public HostMaps(final BiFunction<String, Map<String, Object>, Object> server, final Function<String, @Nullable World> worlds) {
        this.server = server;
        this.worlds = worlds;
    }

    Object call(final String method, final Map<String, Object> args) {
        return this.server.apply(method, args);
    }

    @Nullable World world(final String name) {
        return this.worlds.apply(name);
    }

    private HostMapView known(final int id) {
        return this.views.computeIfAbsent(id, i -> new HostMapView(this, i));
    }

    /** {@code Bukkit.getMap}: the map of a number, if there is one. */
    public @Nullable MapView view(final int id) {
        return this.views.containsKey(id) || this.call("map.info", Values.of("id", id)) != null ? this.known(id) : null;
    }

    /** {@code Bukkit.createMap}. */
    public MapView create(final World world) {
        return this.known(Values.i32(Values.map(this.call("map.create", Values.of("world", world.getName()))), "id", 0));
    }

    /** {@code event.map_init}: a map was made or read. */
    public Object initialize(final Map<String, Object> args) {
        new MapInitializeEvent(this.known(Values.i32(args, "id", 0))).callEvent();
        return Values.of();
    }

    /** {@code event.map_render}: a player looks at a map that has plugin renderers. */
    public Object render(final Player player, final Map<String, Object> args) {
        return this.known(Values.i32(args, "id", 0)).render(player, Values.bool(args, "full", false));
    }

    public void forget(final Player player) {
        this.views.values().forEach(view -> view.forget(player.getUniqueId()));
    }
}
