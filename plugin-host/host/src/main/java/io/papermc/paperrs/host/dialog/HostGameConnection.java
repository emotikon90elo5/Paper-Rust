package io.papermc.paperrs.host.dialog;

import com.destroystokyo.paper.ClientOption;
import io.papermc.paper.connection.PlayerGameConnection;
import io.papermc.paperrs.host.Unsupported;
import java.net.InetSocketAddress;
import java.net.SocketAddress;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import net.kyori.adventure.text.Component;
import org.bukkit.NamespacedKey;
import org.bukkit.ServerLinks;
import org.bukkit.entity.Player;
import org.bukkit.plugin.Plugin;
import org.jetbrains.annotations.Nullable;

/** A player's connection in play, as far as the player itself answers for it. */
public record HostGameConnection(Player getPlayer) implements PlayerGameConnection {
    @Override
    public void reenterConfiguration() {
        throw Unsupported.method("PlayerGameConnection#reenterConfiguration");
    }

    @Override
    public void sendReportDetails(final java.util.Map<String, String> details) {
        throw Unsupported.method("PlayerCommonConnection#sendReportDetails");
    }

    @Override
    public void sendLinks(final ServerLinks links) {
        this.getPlayer.sendLinks(links);
    }

    @Override
    public void transfer(final String host, final int port) {
        this.getPlayer.transfer(host, port);
    }

    @Override
    public <T> T getClientOption(final ClientOption<T> option) {
        return this.getPlayer.getClientOption(option);
    }

    @Override
    public @Nullable String getClientBrandName() {
        return this.getPlayer.getClientBrandName();
    }

    @Override
    public void sendPluginMessage(final Plugin source, final String channel, final byte[] message) {
        this.getPlayer.sendPluginMessage(source, channel, message);
    }

    @Override
    public Set<String> getListeningPluginChannels() {
        return this.getPlayer.getListeningPluginChannels();
    }

    @Override
    public void storeCookie(final NamespacedKey key, final byte[] value) {
        this.getPlayer.storeCookie(key, value);
    }

    @Override
    public CompletableFuture<byte[]> retrieveCookie(final NamespacedKey key) {
        return this.getPlayer.retrieveCookie(key);
    }

    @Override
    public void disconnect(final Component reason) {
        this.getPlayer.kick(reason);
    }

    @Override
    public boolean isConnected() {
        return this.getPlayer.isOnline();
    }

    @Override
    public boolean isTransferred() {
        return this.getPlayer.isTransferred();
    }

    @Override
    public SocketAddress getAddress() {
        return this.getClientAddress();
    }

    @Override
    public InetSocketAddress getClientAddress() {
        return this.getPlayer.getAddress();
    }

    @Override
    public @Nullable InetSocketAddress getVirtualHost() {
        return this.getPlayer.getVirtualHost();
    }

    @Override
    public @Nullable InetSocketAddress getHAProxyAddress() {
        return this.getPlayer.getHAProxyAddress();
    }
}
