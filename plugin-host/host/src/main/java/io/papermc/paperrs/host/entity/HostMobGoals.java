package io.papermc.paperrs.host.entity;

import com.destroystokyo.paper.entity.ai.Goal;
import com.destroystokyo.paper.entity.ai.GoalKey;
import com.destroystokyo.paper.entity.ai.GoalType;
import com.destroystokyo.paper.entity.ai.MobGoals;
import io.papermc.paperrs.host.Unsupported;
import io.papermc.paperrs.host.bridge.Values;
import java.util.ArrayList;
import java.util.Collection;
import java.util.EnumSet;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Predicate;
import java.util.logging.Level;
import java.util.logging.Logger;
import org.bukkit.NamespacedKey;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.entity.Mob;

/**
 * Plugins' mob goals, selected as vanilla's goal selector does: a lower number goes first and
 * may stop running goals of higher numbers that claim the same control types. The server
 * asks every other tick ({@code mob.goals}) and holds the claimed types back from its own
 * behaviour. Vanilla's goals do not exist here, so only plugins' can be listed.
 */
public final class HostMobGoals implements MobGoals {
    private static final Logger LOGGER = Logger.getLogger("MobGoals");

    private static final class Entry {
        private final Goal<?> goal;
        private final int priority;
        /** As Paper: a goal claiming nothing claims {@code UNKNOWN_BEHAVIOR}. */
        private final EnumSet<GoalType> types;
        private boolean running;
        private boolean removed;

        private Entry(final Goal<?> goal, final int priority) {
            this.goal = goal;
            this.priority = priority;
            final EnumSet<GoalType> claimed = goal.getTypes();
            this.types = claimed.isEmpty() ? EnumSet.of(GoalType.UNKNOWN_BEHAVIOR) : EnumSet.copyOf(claimed);
        }
    }

    private final CraftServer server;
    /** By entity id, in the order added. */
    private final Map<Integer, List<Entry>> mobs = new HashMap<>();

    public HostMobGoals(final CraftServer server) {
        this.server = server;
    }

    private List<Entry> entries(final Mob mob) {
        if (!this.server.isPrimaryThread()) {
            throw new IllegalStateException("Mob goals can only be used on the main thread");
        }
        return this.mobs.getOrDefault(mob.getEntityId(), List.of());
    }

    private void control(final int id, final Object... change) {
        final Map<String, Object> args = Values.of(change);
        args.put("id", id);
        this.server.send("mob.control", args);
    }

    /** {@code mob.goals}: the mobs whose turn it is, answered with the types each holds. */
    public List<Object> run(final Map<String, Object> args) {
        for (final Object id : Values.list(args.get("gone"))) {
            this.mobs.remove(((Number) id).intValue());
        }
        final List<Object> held = new ArrayList<>();
        for (final Object id : Values.list(args.get("run"))) {
            held.add(this.tick(((Number) id).intValue()));
        }
        return held;
    }

    private int tick(final int id) {
        final List<Entry> entries = this.mobs.get(id);
        if (entries == null) {
            return 0;
        }
        // Goals may add and remove goals as they run.
        final List<Entry> now = List.copyOf(entries);
        for (final Entry entry : now) {
            if (entry.running && !entry.removed && !this.ask(entry, Goal::shouldStayActive)) {
                this.stop(entry);
            }
        }
        for (final Entry entry : now) {
            if (entry.running || entry.removed) {
                continue;
            }
            final List<Entry> holders = now.stream()
                .filter(other -> other.running && !other.removed && entry.types.stream().anyMatch(other.types::contains))
                .toList();
            if (holders.stream().anyMatch(other -> other.priority <= entry.priority) || !this.ask(entry, Goal::shouldActivate)) {
                continue;
            }
            holders.forEach(this::stop);
            entry.running = true;
            this.call(entry, Goal::start);
        }
        int held = 0;
        for (final Entry entry : now) {
            if (entry.running && !entry.removed) {
                this.call(entry, Goal::tick);
            }
        }
        for (final Entry entry : now) {
            if (entry.running && !entry.removed) {
                for (final GoalType type : entry.types) {
                    // MOVE 1, LOOK 2, JUMP 4, TARGET 8, as the server reads them.
                    if (type != GoalType.UNKNOWN_BEHAVIOR) {
                        held |= 1 << type.ordinal();
                    }
                }
            }
        }
        return held;
    }

    private boolean ask(final Entry entry, final Predicate<Goal<?>> question) {
        try {
            return question.test(entry.goal);
        } catch (Throwable t) {
            LOGGER.log(Level.SEVERE, "The goal " + entry.goal.getKey() + " failed", t);
            return false;
        }
    }

    private void call(final Entry entry, final java.util.function.Consumer<Goal<?>> method) {
        this.ask(entry, goal -> {
            method.accept(goal);
            return true;
        });
    }

    private void stop(final Entry entry) {
        if (entry.running) {
            entry.running = false;
            this.call(entry, Goal::stop);
        }
    }

    private void remove(final Mob mob, final Predicate<Entry> which) {
        final List<Entry> entries = this.entries(mob);
        final List<Entry> gone = entries.stream().filter(which).toList();
        if (gone.isEmpty()) {
            return;
        }
        entries.removeAll(gone);
        gone.forEach(entry -> {
            entry.removed = true;
            this.stop(entry);
        });
        if (entries.isEmpty() && this.mobs.remove(mob.getEntityId(), entries)) {
            this.control(mob.getEntityId(), "goals", false);
        }
    }

    @Override
    public <T extends Mob> void addGoal(final T mob, final int priority, final Goal<T> goal) {
        if (this.entries(mob).stream().anyMatch(entry -> entry.goal == goal)) {
            return;
        }
        final int id = mob.getEntityId();
        final boolean first = !this.mobs.containsKey(id);
        this.mobs.computeIfAbsent(id, key -> new ArrayList<>()).add(new Entry(goal, priority));
        if (first) {
            this.control(id, "goals", true);
        }
    }

    @Override
    public <T extends Mob> void removeGoal(final T mob, final Goal<T> goal) {
        this.remove(mob, entry -> entry.goal == goal);
    }

    @Override
    public <T extends Mob> void removeAllGoals(final T mob) {
        this.remove(mob, entry -> true);
        this.control(mob.getEntityId(), "removed", 0b1111);
    }

    @Override
    public <T extends Mob> void removeAllGoals(final T mob, final GoalType type) {
        this.remove(mob, entry -> entry.types.contains(type));
        if (type != GoalType.UNKNOWN_BEHAVIOR) {
            this.control(mob.getEntityId(), "removed", 1 << type.ordinal());
        }
    }

    private static void requirePlugins(final GoalKey<?> key) {
        if (key.getNamespacedKey().getNamespace().equals(NamespacedKey.MINECRAFT)) {
            throw Unsupported.feature("Vanilla mob goals (" + key.getNamespacedKey() + "): Paper-RS has only those plugins add");
        }
    }

    @Override
    public <T extends Mob> void removeGoal(final T mob, final GoalKey<T> key) {
        requirePlugins(key);
        this.remove(mob, entry -> entry.goal.getKey().equals(key));
    }

    @Override
    public <T extends Mob> boolean hasGoal(final T mob, final GoalKey<T> key) {
        return this.getGoal(mob, key) != null;
    }

    @Override
    public <T extends Mob> Goal<T> getGoal(final T mob, final GoalKey<T> key) {
        return this.getGoals(mob, key).stream().findFirst().orElse(null);
    }

    @SuppressWarnings("unchecked")
    private <T extends Mob> Collection<Goal<T>> goals(final T mob, final Predicate<Entry> which) {
        return this.entries(mob).stream().filter(which).map(entry -> (Goal<T>) entry.goal).toList();
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getGoals(final T mob, final GoalKey<T> key) {
        requirePlugins(key);
        return this.goals(mob, entry -> entry.goal.getKey().equals(key));
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getAllGoals(final T mob) {
        return this.goals(mob, entry -> true);
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getAllGoals(final T mob, final GoalType type) {
        return this.goals(mob, entry -> entry.types.contains(type));
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getAllGoalsWithout(final T mob, final GoalType type) {
        return this.goals(mob, entry -> !entry.types.contains(type));
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getRunningGoals(final T mob) {
        return this.goals(mob, entry -> entry.running);
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getRunningGoals(final T mob, final GoalType type) {
        return this.goals(mob, entry -> entry.running && entry.types.contains(type));
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getRunningGoalsWithout(final T mob, final GoalType type) {
        return this.goals(mob, entry -> entry.running && !entry.types.contains(type));
    }
}
