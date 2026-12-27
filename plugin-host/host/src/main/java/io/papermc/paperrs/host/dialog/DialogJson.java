package io.papermc.paperrs.host.dialog;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import io.papermc.paper.dialog.Dialog;
import io.papermc.paper.registry.TypedKey;
import io.papermc.paper.registry.data.dialog.ActionButton;
import io.papermc.paper.registry.data.dialog.DialogBase;
import io.papermc.paper.registry.data.dialog.action.DialogAction;
import io.papermc.paper.registry.data.dialog.body.DialogBody;
import io.papermc.paper.registry.data.dialog.body.ItemDialogBody;
import io.papermc.paper.registry.data.dialog.body.PlainMessageDialogBody;
import io.papermc.paper.registry.data.dialog.input.BooleanDialogInput;
import io.papermc.paper.registry.data.dialog.input.DialogInput;
import io.papermc.paper.registry.data.dialog.input.NumberRangeDialogInput;
import io.papermc.paper.registry.data.dialog.input.SingleOptionDialogInput;
import io.papermc.paper.registry.data.dialog.input.TextDialogInput;
import io.papermc.paper.registry.data.dialog.type.ConfirmationType;
import io.papermc.paper.registry.data.dialog.type.DialogListType;
import io.papermc.paper.registry.data.dialog.type.DialogType;
import io.papermc.paper.registry.data.dialog.type.MultiActionType;
import io.papermc.paper.registry.data.dialog.type.NoticeType;
import io.papermc.paper.registry.data.dialog.type.ServerLinksType;
import io.papermc.paper.registry.set.RegistryKeySet;
import io.papermc.paper.registry.set.RegistrySet;
import io.papermc.paper.registry.set.RegistryValueSet;
import io.papermc.paper.registry.tag.Tag;
import io.papermc.paperrs.host.Unsupported;
import io.papermc.paperrs.host.item.HostItemStack;
import java.util.Map;
import java.util.Set;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.gson.GsonComponentSerializer;
import org.bukkit.inventory.ItemStack;
import org.jetbrains.annotations.Nullable;

/**
 * A dialog in the form of a dialog data file, which the server turns into the NBT clients
 * read. Free-form tags are written as SNBT strings.
 */
public final class DialogJson {
    private DialogJson() {
    }

    public static JsonObject of(final Dialog dialog) {
        if (!(dialog instanceof HostDialogs.Inline inline)) {
            throw new IllegalArgumentException("not a dialog made by this server: " + dialog);
        }
        final JsonObject out = new JsonObject();
        base(out, inline.base());
        type(out, inline.type());
        return out;
    }

    private static JsonElement text(final Component component) {
        return GsonComponentSerializer.gson().serializeToTree(component);
    }

    private static void base(final JsonObject out, final DialogBase base) {
        out.add("title", text(base.title()));
        if (base.externalTitle() != null) {
            out.add("external_title", text(base.externalTitle()));
        }
        out.addProperty("can_close_with_escape", base.canCloseWithEscape());
        out.addProperty("pause", base.pause());
        out.addProperty("after_action", DialogBase.DialogAfterAction.NAMES.key(base.afterAction()));
        if (!base.body().isEmpty()) {
            final JsonArray body = new JsonArray();
            base.body().forEach(part -> body.add(body(part)));
            out.add("body", body);
        }
        if (!base.inputs().isEmpty()) {
            final JsonArray inputs = new JsonArray();
            base.inputs().forEach(input -> inputs.add(input(input)));
            out.add("inputs", inputs);
        }
    }

    private static JsonObject message(final PlainMessageDialogBody message) {
        final JsonObject out = new JsonObject();
        out.add("contents", text(message.contents()));
        out.addProperty("width", message.width());
        return out;
    }

    private static JsonObject body(final DialogBody body) {
        final JsonObject out;
        switch (body) {
            case PlainMessageDialogBody message -> {
                out = message(message);
                out.addProperty("type", "minecraft:plain_message");
            }
            case ItemDialogBody item -> {
                out = new JsonObject();
                out.addProperty("type", "minecraft:item");
                out.add("item", item(item.item()));
                if (item.description() != null) {
                    out.add("description", message(item.description()));
                }
                out.addProperty("show_decorations", item.showDecorations());
                out.addProperty("show_tooltip", item.showTooltip());
                out.addProperty("width", item.width());
                out.addProperty("height", item.height());
            }
            default -> throw new IllegalArgumentException("not a dialog body made by this server: " + body);
        }
        return out;
    }

    /**
     * An item with its count, names and lore. Other components are kept in the bridge's own
     * form, which has no data file form to give a client here.
     */
    private static JsonObject item(final ItemStack stack) {
        final Map<String, Object> value = HostItemStack.toValue(stack);
        if (value == null) {
            throw new IllegalArgumentException("an item body needs an item");
        }
        final Set<String> known = Set.of("item", "count", "name", "item_name", "lore");
        for (final Map.Entry<String, Object> entry : value.entrySet()) {
            if (!known.contains(entry.getKey())) {
                throw Unsupported.feature("Dialog item bodies with item data other than names and lore (" + entry.getKey() + ")");
            }
        }
        final JsonObject out = new JsonObject();
        out.addProperty("id", (String) value.get("item"));
        out.addProperty("count", (Number) value.get("count"));
        final JsonObject components = new JsonObject();
        if (value.get("name") instanceof String name) {
            components.add("minecraft:custom_name", JsonParser.parseString(name));
        }
        if (value.get("item_name") instanceof String name) {
            components.add("minecraft:item_name", JsonParser.parseString(name));
        }
        if (value.get("lore") instanceof java.util.List<?> lines) {
            final JsonArray lore = new JsonArray();
            lines.forEach(line -> lore.add(JsonParser.parseString((String) line)));
            components.add("minecraft:lore", lore);
        }
        if (!components.isEmpty()) {
            out.add("components", components);
        }
        return out;
    }

    private static JsonObject input(final DialogInput input) {
        final JsonObject out = new JsonObject();
        out.addProperty("key", input.key());
        switch (input) {
            case BooleanDialogInput bool -> {
                out.addProperty("type", "minecraft:boolean");
                out.add("label", text(bool.label()));
                out.addProperty("initial", bool.initial());
                out.addProperty("on_true", bool.onTrue());
                out.addProperty("on_false", bool.onFalse());
            }
            case NumberRangeDialogInput range -> {
                out.addProperty("type", "minecraft:number_range");
                out.add("label", text(range.label()));
                out.addProperty("label_format", range.labelFormat());
                out.addProperty("width", range.width());
                out.addProperty("start", range.start());
                out.addProperty("end", range.end());
                if (range.initial() != null) {
                    out.addProperty("initial", range.initial());
                }
                if (range.step() != null) {
                    out.addProperty("step", range.step());
                }
            }
            case SingleOptionDialogInput choice -> {
                out.addProperty("type", "minecraft:single_option");
                out.add("label", text(choice.label()));
                out.addProperty("label_visible", choice.labelVisible());
                out.addProperty("width", choice.width());
                final JsonArray options = new JsonArray();
                for (final SingleOptionDialogInput.OptionEntry entry : choice.entries()) {
                    final JsonObject option = new JsonObject();
                    option.addProperty("id", entry.id());
                    if (entry.display() != null) {
                        option.add("display", text(entry.display()));
                    }
                    option.addProperty("initial", entry.initial());
                    options.add(option);
                }
                out.add("options", options);
            }
            case TextDialogInput text -> {
                out.addProperty("type", "minecraft:text");
                out.add("label", text(text.label()));
                out.addProperty("label_visible", text.labelVisible());
                out.addProperty("width", text.width());
                out.addProperty("initial", text.initial());
                out.addProperty("max_length", text.maxLength());
                if (text.multiline() != null) {
                    final JsonObject lines = new JsonObject();
                    if (text.multiline().maxLines() != null) {
                        lines.addProperty("max_lines", text.multiline().maxLines());
                    }
                    if (text.multiline().height() != null) {
                        lines.addProperty("height", text.multiline().height());
                    }
                    out.add("multiline", lines);
                }
            }
            default -> throw new IllegalArgumentException("not a dialog input made by this server: " + input);
        }
        return out;
    }

    private static JsonObject button(final ActionButton button) {
        final JsonObject out = new JsonObject();
        out.add("label", text(button.label()));
        if (button.tooltip() != null) {
            out.add("tooltip", text(button.tooltip()));
        }
        out.addProperty("width", button.width());
        if (button.action() != null) {
            out.add("action", action(button.action()));
        }
        return out;
    }

    private static void optional(final JsonObject out, final String key, final @Nullable ActionButton button) {
        if (button != null) {
            out.add(key, button(button));
        }
    }

    private static JsonObject action(final DialogAction action) {
        final JsonObject out = new JsonObject();
        switch (action) {
            case DialogAction.CommandTemplateAction command -> {
                out.addProperty("type", "minecraft:dynamic/run_command");
                out.addProperty("template", command.template());
            }
            case DialogAction.CustomClickAction custom -> {
                out.addProperty("type", "minecraft:dynamic/custom");
                out.addProperty("id", custom.id().asString());
                if (custom.additions() != null) {
                    out.addProperty("additions", custom.additions().string());
                }
            }
            case DialogAction.StaticAction fixed -> {
                // A click event in a text has the same fields, under "action" for "type".
                final JsonObject component = text(Component.text("").clickEvent(fixed.value())).getAsJsonObject();
                final JsonElement click = component.has("click_event") ? component.get("click_event") : component.get("clickEvent");
                if (click == null) {
                    throw Unsupported.feature("The click action " + fixed.value().action() + " in a dialog");
                }
                click.getAsJsonObject().entrySet().forEach(e -> out.add(e.getKey().equals("action") ? "type" : e.getKey(), e.getValue()));
            }
            default -> throw new IllegalArgumentException("not a dialog action made by this server: " + action);
        }
        return out;
    }

    private static JsonElement reference(final Dialog dialog) {
        if (dialog instanceof HostDialogs.Inline inline) {
            return inline.registeredKey() != null ? new com.google.gson.JsonPrimitive(inline.registeredKey().asString()) : of(inline);
        }
        return new com.google.gson.JsonPrimitive(dialog.getKey().asString());
    }

    private static JsonElement dialogs(final RegistrySet<Dialog> set) {
        if (set instanceof Tag<?> tag) {
            return new com.google.gson.JsonPrimitive("#" + tag.tagKey().key().asString());
        }
        final JsonArray out = new JsonArray();
        if (set instanceof RegistryKeySet<?> keys) {
            for (final Object key : keys.values()) {
                out.add(((TypedKey<?>) key).key().asString());
            }
        } else {
            ((RegistryValueSet<Dialog>) set).values().forEach(dialog -> out.add(reference(dialog)));
        }
        return out;
    }

    private static void type(final JsonObject out, final DialogType type) {
        switch (type) {
            case NoticeType notice -> {
                out.addProperty("type", "minecraft:notice");
                out.add("action", button(notice.action()));
            }
            case ConfirmationType confirmation -> {
                out.addProperty("type", "minecraft:confirmation");
                out.add("yes", button(confirmation.yesButton()));
                out.add("no", button(confirmation.noButton()));
            }
            case MultiActionType multi -> {
                out.addProperty("type", "minecraft:multi_action");
                final JsonArray actions = new JsonArray();
                multi.actions().forEach(b -> actions.add(button(b)));
                out.add("actions", actions);
                out.addProperty("columns", multi.columns());
                optional(out, "exit_action", multi.exitAction());
            }
            case ServerLinksType links -> {
                out.addProperty("type", "minecraft:server_links");
                out.addProperty("columns", links.columns());
                out.addProperty("button_width", links.buttonWidth());
                optional(out, "exit_action", links.exitAction());
            }
            case DialogListType list -> {
                out.addProperty("type", "minecraft:dialog_list");
                out.add("dialogs", dialogs(list.dialogs()));
                out.addProperty("columns", list.columns());
                out.addProperty("button_width", list.buttonWidth());
                optional(out, "exit_action", list.exitAction());
            }
            default -> throw new IllegalArgumentException("not a dialog type made by this server: " + type);
        }
    }
}
