package io.papermc.paperrs.test.bukkit;

import java.awt.Color;
import java.util.ArrayList;
import java.util.List;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.command.Command;
import org.bukkit.command.CommandExecutor;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.server.MapInitializeEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.MapMeta;
import org.bukkit.map.MapCanvas;
import org.bukkit.map.MapCursor;
import org.bukkit.map.MapCursorCollection;
import org.bukkit.map.MapRenderer;
import org.bukkit.map.MapView;
import org.bukkit.map.MinecraftFont;
import org.jetbrains.annotations.NotNull;

/** Maps: {@code /maptest}, a renderer of a plugin's own and {@code MapInitializeEvent}. */
final class MapTests implements CommandExecutor, Listener {
    private final List<Integer> initialized = new ArrayList<>();
    private int renders;
    private MapView view;

    private final MapRenderer renderer = new MapRenderer() {
        @Override
        public void render(final @NotNull MapView map, final @NotNull MapCanvas canvas, final @NotNull Player player) {
            MapTests.this.renders++;
            canvas.setPixelColor(5, 5, new Color(255, 0, 0));
            canvas.drawText(20, 20, MinecraftFont.Font, "Hi");
            final MapCursorCollection cursors = new MapCursorCollection();
            cursors.addCursor(new MapCursor((byte) 10, (byte) -10, (byte) 4, MapCursor.Type.RED_X, true, "here"));
            canvas.setCursors(cursors);
        }
    };

    @EventHandler
    public void onMap(final MapInitializeEvent event) {
        this.initialized.add(event.getMap().getId());
    }

    @Override
    public boolean onCommand(final @NotNull CommandSender sender, final @NotNull Command command, final @NotNull String label, final String[] args) {
        final Player player = (Player) sender;
        switch (args[0]) {
            case "make" -> {
                this.view = Bukkit.createMap(player.getWorld());
                this.view.getRenderers().forEach(this.view::removeRenderer);
                this.view.addRenderer(this.renderer);
                this.view.setScale(MapView.Scale.CLOSE);
                final ItemStack item = new ItemStack(Material.FILLED_MAP);
                item.editMeta(MapMeta.class, meta -> meta.setMapView(this.view));
                player.getInventory().setItem(0, item);
                final MapMeta meta = (MapMeta) player.getInventory().getItem(0).getItemMeta();
                sender.sendMessage("made " + meta.getMapView().getId() + " " + this.initialized.contains(this.view.getId())
                    + " " + this.view.getScale() + " " + this.view.isVirtual() + " " + Bukkit.getMap(this.view.getId()).getRenderers().size()
                    + " " + (Bukkit.getMap(1000) == null));
            }
            case "renders" -> sender.sendMessage("renders " + this.renders);
            case "send" -> player.sendMap(this.view);
            case "default" -> this.view.removeRenderer(this.renderer);
            default -> {
                return false;
            }
        }
        return true;
    }
}
