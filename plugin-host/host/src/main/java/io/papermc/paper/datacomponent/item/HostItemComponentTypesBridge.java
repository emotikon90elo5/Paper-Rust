package io.papermc.paper.datacomponent.item;

import io.papermc.paperrs.host.item.HostComponentValues;
import io.papermc.paperrs.host.item.HostCustomModelData;
import io.papermc.paperrs.host.item.HostItemLore;

/**
 * Paper's builders of data component values ({@code CustomModelData.customModelData()},
 * {@code ItemLore.lore()}...), for the components the host supports; the others fail naming
 * the builder. In Paper's package because the bridge is package-private there.
 */
public final class HostItemComponentTypesBridge extends AbstractItemComponentTypesBridge {
    @Override
    public CustomModelData.Builder customModelData() {
        return new HostCustomModelData.Builder();
    }

    @Override
    public ItemLore.Builder lore() {
        return new HostItemLore.Builder();
    }

    @Override
    public MapId mapId(final int id) {
        return new HostComponentValues.HostMapId(id);
    }

    @Override
    public Enchantable enchantable(final int level) {
        return new HostComponentValues.HostEnchantable(level);
    }

    @Override
    public OminousBottleAmplifier ominousBottleAmplifier(final int amplifier) {
        return new HostComponentValues.HostOminousAmplifier(amplifier);
    }

    @Override
    public VillagerFood villagerFood(final int nutrition) {
        return new HostComponentValues.HostVillagerFood(nutrition);
    }

    @Override
    public DyedItemColor.Builder dyedItemColor() {
        return new HostComponentValues.HostDyedColor.Builder();
    }

    @Override
    public ItemEnchantments.Builder enchantments() {
        return new HostComponentValues.HostEnchantments.Builder();
    }

    @Override
    public ItemContainerContents.Builder itemContainerContents() {
        return new HostComponentValues.HostContainerContents.Builder();
    }

    @Override
    public BundleContents.Builder bundleContents() {
        return new HostComponentValues.HostBundleContents.Builder();
    }

    @Override
    public ChargedProjectiles.Builder chargedProjectiles() {
        return new HostComponentValues.HostChargedProjectiles.Builder();
    }

    @Override
    public UseRemainder useRemainder(final org.bukkit.inventory.ItemStack stack) {
        return new HostComponentValues.HostUseRemainder(stack.clone());
    }

    @Override
    public SulfurCubeContent sulfurCubeContent(final org.bukkit.inventory.ItemStack stack) {
        return new HostComponentValues.HostSulfurCubeContent(stack.clone());
    }

    @Override
    public Repairable repairable(final io.papermc.paper.registry.set.RegistryKeySet<org.bukkit.inventory.ItemType> types) {
        return new HostComponentValues.HostRepairable(types);
    }

    @Override
    public DamageResistant damageResistant(final io.papermc.paper.registry.set.RegistryKeySet<org.bukkit.damage.DamageType> types) {
        return new HostComponentValues.HostDamageResistant(types);
    }

    @Override
    public FoodProperties.Builder food() {
        return new HostComponentValues.HostFood.Builder();
    }

    @Override
    public UseCooldown.Builder useCooldown(final float seconds) {
        return new HostComponentValues.HostUseCooldown.Builder(seconds);
    }

    @Override
    public Weapon.Builder weapon() {
        return new HostComponentValues.HostWeapon.Builder();
    }

    @Override
    public UseEffects.Builder useEffects() {
        return new HostComponentValues.HostUseEffects.Builder();
    }

    @Override
    public SwingAnimation.Builder swingAnimation() {
        return new HostComponentValues.HostSwingAnimation.Builder();
    }

    @Override
    public AttackRange.Builder attackRange() {
        return new HostComponentValues.HostAttackRange.Builder();
    }

    @Override
    public Fireworks.Builder fireworks() {
        return new HostComponentValues.HostFireworks.Builder();
    }

    @Override
    public ItemArmorTrim.Builder itemArmorTrim(final org.bukkit.inventory.meta.trim.ArmorTrim trim) {
        return new HostComponentValues.HostArmorTrim.Builder(trim);
    }

    @Override
    public SuspiciousStewEffects.Builder suspiciousStewEffects() {
        return new HostComponentValues.HostStewEffects.Builder();
    }

    @Override
    public WritableBookContent.Builder writeableBookContent() {
        return new HostComponentValues.HostWritableBook.Builder();
    }

    @Override
    public WrittenBookContent.Builder writtenBookContent(final io.papermc.paper.text.Filtered<String> title, final String author) {
        return new HostComponentValues.HostWrittenBook.Builder(title, author);
    }
}
