package io.papermc.paperrs.host.entity;

import com.destroystokyo.paper.entity.Pathfinder;
import io.papermc.paperrs.host.Unsupported;
import io.papermc.paperrs.host.bridge.Values;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import org.bukkit.Location;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Mob;
import org.jetbrains.annotations.Nullable;

/** {@code Mob#getPathfinder}: the server's own path search and walking. */
public record HostPathfinder(CraftServer server, Mob getEntity) implements Pathfinder {
    private record Path(List<Location> getPoints, boolean canReachFinalPoint) implements PathResult {
        @Override
        public int getNextPointIndex() {
            // The points are those still ahead.
            return 0;
        }

        @Override
        public @Nullable Location getNextPoint() {
            return this.getPoints.isEmpty() ? null : this.getPoints.get(0).clone();
        }

        @Override
        public @Nullable Location getFinalPoint() {
            return this.getPoints.isEmpty() ? null : this.getPoints.get(this.getPoints.size() - 1).clone();
        }
    }

    private Object ask(final String method, final Object... kv) {
        final Map<String, Object> args = Values.of(kv);
        args.put("id", this.getEntity.getEntityId());
        return this.server.call(method, args);
    }

    private List<Location> points(final Object value) {
        final List<Location> out = new ArrayList<>();
        for (final Object point : Values.list(value)) {
            final List<Object> at = Values.list(point);
            out.add(new Location(this.getEntity.getWorld(), ((Number) at.get(0)).intValue(), ((Number) at.get(1)).intValue(), ((Number) at.get(2)).intValue()));
        }
        return out;
    }

    @Override
    public void stopPathfinding() {
        this.ask("mob.stop");
    }

    @Override
    public boolean hasPath() {
        return !Values.list(this.ask("mob.path")).isEmpty();
    }

    @Override
    public @Nullable PathResult getCurrentPath() {
        final List<Location> points = this.points(this.ask("mob.path"));
        return points.isEmpty() ? null : new Path(points, true);
    }

    @Override
    public @Nullable PathResult findPath(final Location location, final int reachRange) {
        if (location.getWorld() != null && !location.getWorld().equals(this.getEntity.getWorld())) {
            return null;
        }
        if (!(this.ask("mob.find_path", "x", location.getX(), "y", location.getY(), "z", location.getZ()) instanceof Map<?, ?> answer)) {
            return null;
        }
        final List<Location> points = this.points(answer.get("points"));
        boolean reaches = Values.bool(Values.map(answer), "reaches", false);
        if (!reaches && !points.isEmpty()) {
            final Location end = points.get(points.size() - 1);
            reaches = Math.abs(end.getBlockX() - location.getBlockX()) + Math.abs(end.getBlockY() - location.getBlockY())
                + Math.abs(end.getBlockZ() - location.getBlockZ()) <= reachRange;
        }
        return points.isEmpty() && !reaches ? null : new Path(points, reaches);
    }

    @Override
    public @Nullable PathResult findPath(final Entity target, final int reachRange) {
        return this.findPath(target.getLocation(), reachRange);
    }

    @Override
    public boolean moveTo(final PathResult path, final double speed) {
        final Location end = path.getFinalPoint();
        return end != null && Boolean.TRUE.equals(this.ask("mob.move_to", "x", end.getX() + 0.5, "y", end.getY(), "z", end.getZ() + 0.5, "speed", speed));
    }

    @Override
    public boolean canOpenDoors() {
        throw Unsupported.method("Pathfinder#canOpenDoors");
    }

    @Override
    public void setCanOpenDoors(final boolean canOpenDoors) {
        throw Unsupported.method("Pathfinder#setCanOpenDoors");
    }

    @Override
    public boolean canPassDoors() {
        throw Unsupported.method("Pathfinder#canPassDoors");
    }

    @Override
    public void setCanPassDoors(final boolean canPassDoors) {
        throw Unsupported.method("Pathfinder#setCanPassDoors");
    }

    @Override
    public boolean canFloat() {
        throw Unsupported.method("Pathfinder#canFloat");
    }

    @Override
    public void setCanFloat(final boolean canFloat) {
        throw Unsupported.method("Pathfinder#setCanFloat");
    }
}
