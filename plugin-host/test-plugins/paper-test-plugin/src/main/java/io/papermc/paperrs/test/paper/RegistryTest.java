package io.papermc.paperrs.test.paper;

import io.papermc.paper.command.brigadier.BasicCommand;
import io.papermc.paper.command.brigadier.CommandSourceStack;
import io.papermc.paper.dialog.Dialog;
import io.papermc.paper.plugin.bootstrap.BootstrapContext;
import io.papermc.paper.plugin.lifecycle.event.types.LifecycleEvents;
import io.papermc.paper.registry.RegistryAccess;
import io.papermc.paper.registry.RegistryKey;
import io.papermc.paper.registry.TypedKey;
import io.papermc.paper.registry.data.EnchantmentRegistryEntry;
import io.papermc.paper.registry.data.dialog.DialogBase;
import io.papermc.paper.registry.data.dialog.type.DialogType;
import io.papermc.paper.registry.event.RegistryEvents;
import io.papermc.paper.registry.keys.DialogKeys;
import io.papermc.paper.registry.keys.EnchantmentKeys;
import io.papermc.paper.registry.keys.tags.EnchantmentTagKeys;
import io.papermc.paper.registry.keys.tags.ItemTypeTagKeys;
import java.util.ArrayList;
import java.util.List;
import net.kyori.adventure.key.Key;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.plain.PlainTextComponentSerializer;
import org.bukkit.Material;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.entity.Player;
import org.bukkit.inventory.EquipmentSlotGroup;
import org.bukkit.inventory.ItemStack;

/** An enchantment and a dialog added to the registries, and {@code /registrytest}. */
public final class RegistryTest implements BasicCommand {
    static final TypedKey<Enchantment> LIFESTEAL = EnchantmentKeys.create(Key.key("papertest:lifesteal"));
    static final TypedKey<Dialog> WELCOME = DialogKeys.create(Key.key("papertest:welcome"));
    /** Registries that refused a handler. */
    static final List<String> REFUSED = new ArrayList<>();

    static void bootstrap(final BootstrapContext context) {
        final var lifecycle = context.getLifecycleManager();
        lifecycle.registerEventHandler(RegistryEvents.ENCHANTMENT.compose(), event -> event.registry().register(LIFESTEAL, builder -> builder
            .description(Component.text("Lifesteal"))
            .supportedItems(event.getOrCreateTag(ItemTypeTagKeys.ENCHANTABLE_SWEEPING))
            .weight(2)
            .maxLevel(2)
            .minimumCost(EnchantmentRegistryEntry.EnchantmentCost.of(5, 8))
            .maximumCost(EnchantmentRegistryEntry.EnchantmentCost.of(25, 8))
            .anvilCost(4)
            .activeSlots(EquipmentSlotGroup.MAINHAND)));
        lifecycle.registerEventHandler(RegistryEvents.ENCHANTMENT.entryAdd().newHandler(event -> event.builder().maxLevel(3)).filter(LIFESTEAL));
        lifecycle.registerEventHandler(LifecycleEvents.TAGS.postFlatten(RegistryKey.ENCHANTMENT), event -> {
            event.registrar().addToTag(EnchantmentTagKeys.create(Key.key("exclusive_set/damage")), List.of(LIFESTEAL));
            event.registrar().addToTag(EnchantmentTagKeys.IN_ENCHANTING_TABLE, List.of(LIFESTEAL));
        });
        lifecycle.registerEventHandler(RegistryEvents.DIALOG.compose(), event -> event.registry().register(WELCOME, builder -> builder
            .base(DialogBase.builder(Component.text("Welcome")).build())
            .type(DialogType.notice())));
        try {
            lifecycle.registerEventHandler(RegistryEvents.PAINTING_VARIANT.compose(), event -> { });
        } catch (UnsupportedOperationException e) {
            REFUSED.add("painting");
        }
        try {
            lifecycle.registerEventHandler(LifecycleEvents.TAGS.postFlatten(RegistryKey.ITEM), event -> { });
        } catch (UnsupportedOperationException e) {
            REFUSED.add("item tags");
        }
    }

    @Override
    public void execute(final CommandSourceStack source, final String[] args) {
        final Player player = (Player) source.getSender();
        final var registry = RegistryAccess.registryAccess().getRegistry(RegistryKey.ENCHANTMENT);
        final Enchantment lifesteal = registry.getOrThrow(LIFESTEAL);
        switch (args[0]) {
            case "info" -> player.sendMessage(Component.text("max " + lifesteal.getMaxLevel()
                + " name " + PlainTextComponentSerializer.plainText().serialize(lifesteal.description())
                + " sharpness " + lifesteal.conflictsWith(Enchantment.SHARPNESS)
                + " sword " + lifesteal.canEnchantItem(new ItemStack(Material.IRON_SWORD))
                + " tagged " + registry.getTag(EnchantmentTagKeys.IN_ENCHANTING_TABLE).contains(LIFESTEAL)
                + " refused " + String.join(",", REFUSED)));
            case "give" -> {
                final ItemStack sword = new ItemStack(Material.IRON_SWORD);
                sword.addEnchantment(lifesteal, 3);
                player.getInventory().setItem(0, sword);
                player.sendMessage(Component.text("level " + player.getInventory().getItem(0).getEnchantmentLevel(lifesteal)));
            }
            case "dialog" -> player.showDialog(RegistryAccess.registryAccess().getRegistry(RegistryKey.DIALOG).getOrThrow(WELCOME));
            default -> player.sendMessage("?");
        }
    }
}
