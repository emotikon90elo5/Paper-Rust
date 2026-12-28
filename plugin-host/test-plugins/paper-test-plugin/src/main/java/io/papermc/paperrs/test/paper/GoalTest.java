package io.papermc.paperrs.test.paper;

import com.destroystokyo.paper.entity.Pathfinder;
import com.destroystokyo.paper.entity.ai.Goal;
import com.destroystokyo.paper.entity.ai.GoalKey;
import com.destroystokyo.paper.entity.ai.GoalType;
import com.destroystokyo.paper.entity.ai.MobGoals;
import com.destroystokyo.paper.entity.ai.VanillaGoal;
import io.papermc.paper.command.brigadier.BasicCommand;
import io.papermc.paper.command.brigadier.CommandSourceStack;
import java.util.EnumSet;
import net.kyori.adventure.text.Component;
import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.NamespacedKey;
import org.bukkit.entity.Cow;
import org.bukkit.entity.Husk;
import org.bukkit.entity.Mob;
import org.bukkit.entity.Pig;
import org.bukkit.entity.Player;

/** {@code /goaltest}: goals of the plugin's own on mobs, and their pathfinder. */
public final class GoalTest implements BasicCommand {
    private static final GoalKey<Mob> WALK = GoalKey.of(Mob.class, new NamespacedKey("papertest", "walk"));
    private static final GoalKey<Mob> HOLD = GoalKey.of(Mob.class, new NamespacedKey("papertest", "hold"));
    private static final GoalKey<Mob> HUNT = GoalKey.of(Mob.class, new NamespacedKey("papertest", "hunt"));
    private Pig pig;
    private Husk hunter;
    private int starts;
    private int stops;
    private int ticks;

    private abstract static class Named implements Goal<Mob> {
        private final GoalKey<Mob> key;
        private final EnumSet<GoalType> types;

        private Named(final GoalKey<Mob> key, final EnumSet<GoalType> types) {
            this.key = key;
            this.types = types;
        }

        @Override
        public boolean shouldActivate() {
            return true;
        }

        @Override
        public GoalKey<Mob> getKey() {
            return this.key;
        }

        @Override
        public EnumSet<GoalType> getTypes() {
            return this.types;
        }
    }

    private static Location at(final Player player, final double x, final double z) {
        return player.getLocation().add(x, 0, z);
    }

    @Override
    public void execute(final CommandSourceStack source, final String[] args) {
        final Player player = (Player) source.getSender();
        final MobGoals goals = Bukkit.getMobGoals();
        switch (args[0]) {
            case "walk" -> {
                this.pig = player.getWorld().spawn(at(player, 3, 0), Pig.class);
                final Location to = at(player, 3, 8);
                goals.addGoal(this.pig, 3, new Named(WALK, EnumSet.of(GoalType.MOVE, GoalType.LOOK)) {
                    @Override
                    public void start() {
                        GoalTest.this.starts++;
                    }

                    @Override
                    public void stop() {
                        GoalTest.this.stops++;
                        GoalTest.this.pig.getPathfinder().stopPathfinding();
                    }

                    @Override
                    public void tick() {
                        GoalTest.this.ticks++;
                        final Pathfinder pathfinder = GoalTest.this.pig.getPathfinder();
                        if (!pathfinder.hasPath()) {
                            pathfinder.moveTo(to);
                        }
                    }
                });
                player.sendMessage(Component.text("pig " + this.pig.getEntityId()));
            }
            case "hold" -> goals.addGoal(this.pig, 1, new Named(HOLD, EnumSet.of(GoalType.MOVE)) {
            });
            case "release" -> goals.removeGoal(this.pig, HOLD);
            case "state" -> {
                String vanilla = "listed";
                try {
                    goals.hasGoal(this.pig, VanillaGoal.FLOAT);
                } catch (UnsupportedOperationException e) {
                    vanilla = "refused";
                }
                player.sendMessage(Component.text("goals " + goals.getAllGoals(this.pig).size() + " running "
                    + String.join(",", goals.getRunningGoals(this.pig).stream().map(goal -> goal.getKey().getNamespacedKey().getKey()).toList())
                    + " starts " + this.starts + " stops " + this.stops + " ticked " + (this.ticks > 0) + " vanilla " + vanilla));
            }
            case "still" -> {
                final Husk husk = player.getWorld().spawn(at(player, -6, 0), Husk.class);
                goals.removeAllGoals(husk);
                player.sendMessage(Component.text("husk " + husk.getEntityId()));
            }
            case "hunt" -> {
                final Cow cow = player.getWorld().spawn(at(player, 0, -10), Cow.class);
                this.hunter = player.getWorld().spawn(at(player, 0, -6), Husk.class);
                goals.addGoal(this.hunter, 1, new Named(HUNT, EnumSet.of(GoalType.TARGET)) {
                    @Override
                    public void start() {
                        GoalTest.this.hunter.setTarget(cow);
                    }
                });
                player.sendMessage(Component.text("hunt " + this.hunter.getEntityId() + " " + cow.getEntityId()));
            }
            default -> player.sendMessage("?");
        }
    }
}
