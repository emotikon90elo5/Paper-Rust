package io.papermc.paperrs.host.dialog;

import io.papermc.paper.dialog.DialogResponseView;
import io.papermc.paper.registry.data.dialog.action.DialogActionCallback;
import java.time.Instant;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.logging.Level;
import java.util.logging.Logger;
import net.kyori.adventure.audience.Audience;
import net.kyori.adventure.key.Key;
import net.kyori.adventure.text.event.ClickCallback;
import org.jetbrains.annotations.Nullable;

/**
 * The functions behind {@code DialogAction.customClick(callback, options)}: each gets a key
 * of its own, which the client sends back when the button is clicked.
 */
public final class DialogCallbacks {
    private static final String PREFIX = "click_callback/";
    private static final Map<String, Pending> CALLBACKS = new ConcurrentHashMap<>();

    private static final class Pending {
        private final DialogActionCallback callback;
        private final Instant expires;
        private int uses;

        private Pending(final DialogActionCallback callback, final ClickCallback.Options options) {
            this.callback = callback;
            this.expires = Instant.now().plus(options.lifetime());
            this.uses = options.uses();
        }
    }

    private DialogCallbacks() {
    }

    static Key register(final DialogActionCallback callback, final ClickCallback.Options options) {
        final Instant now = Instant.now();
        CALLBACKS.values().removeIf(pending -> pending.expires.isBefore(now));
        final String id = UUID.randomUUID().toString();
        CALLBACKS.put(id, new Pending(callback, options));
        return Key.key("paper", PREFIX + id);
    }

    /** Runs the callback of {@code key}, if it is one and may still be used. */
    public static void run(final Key key, final @Nullable DialogResponseView response, final Audience audience) {
        if (!key.namespace().equals("paper") || !key.value().startsWith(PREFIX)) {
            return;
        }
        final String id = key.value().substring(PREFIX.length());
        final Pending pending = CALLBACKS.get(id);
        if (pending == null || pending.expires.isBefore(Instant.now())) {
            CALLBACKS.remove(id);
            return;
        }
        // A negative number of uses is no limit (ClickCallback.UNLIMITED_USES).
        if (pending.uses > 0 && --pending.uses == 0) {
            CALLBACKS.remove(id);
        }
        try {
            pending.callback.accept(response == null ? HostResponseView.EMPTY : response, audience);
        } catch (Throwable t) {
            Logger.getLogger("Dialog").log(Level.WARNING, "A dialog callback failed", t);
        }
    }
}
