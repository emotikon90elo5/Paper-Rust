package io.papermc.paperrs.host.dialog;

import io.papermc.paper.dialog.Dialog;
import io.papermc.paper.registry.RegistryBuilderFactory;
import io.papermc.paper.registry.RegistryKey;
import io.papermc.paper.registry.TypedKey;
import io.papermc.paper.registry.data.InlinedRegistryBuilderProvider;
import io.papermc.paper.registry.data.InstrumentRegistryEntry;
import io.papermc.paper.registry.data.TrimMaterialRegistryEntry;
import io.papermc.paper.registry.data.TrimPatternRegistryEntry;
import io.papermc.paper.registry.data.dialog.ActionButton;
import io.papermc.paper.registry.data.dialog.DialogBase;
import io.papermc.paper.registry.data.dialog.DialogInstancesProvider;
import io.papermc.paper.registry.data.dialog.DialogRegistryEntry;
import io.papermc.paper.registry.data.dialog.action.DialogAction;
import io.papermc.paper.registry.data.dialog.action.DialogActionCallback;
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
import io.papermc.paper.registry.set.RegistrySet;
import io.papermc.paper.registry.set.RegistryValueSet;
import io.papermc.paper.registry.set.RegistryValueSetBuilder;
import io.papermc.paperrs.host.Unsupported;
import java.util.ArrayList;
import java.util.List;
import java.util.function.Consumer;
import java.util.regex.Pattern;
import net.kyori.adventure.key.Key;
import net.kyori.adventure.nbt.api.BinaryTagHolder;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.event.ClickCallback;
import net.kyori.adventure.text.event.ClickEvent;
import org.bukkit.MusicInstrument;
import org.bukkit.NamespacedKey;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.trim.TrimMaterial;
import org.bukkit.inventory.meta.trim.TrimPattern;
import org.jetbrains.annotations.Nullable;

/**
 * The dialog builders of the API: plain records, turned into the form of a dialog data file
 * by {@link DialogJson}. The limits checked here are those of vanilla's codecs, so that a
 * plugin's mistake is an exception here and not a client that disconnects.
 *
 * <p>The API finds this class through {@code META-INF/services}.
 */
public final class HostDialogs implements DialogInstancesProvider, InlinedRegistryBuilderProvider {
    private static final Pattern VARIABLE = Pattern.compile("[a-zA-Z0-9_]+");

    private static <T> T required(final @Nullable T value, final String what) {
        if (value == null) {
            throw new IllegalArgumentException(what + " is required");
        }
        return value;
    }

    private static int range(final int value, final int min, final int max, final String what) {
        if (value < min || value > max) {
            throw new IllegalArgumentException(what + " must be between " + min + " and " + max + ", not " + value);
        }
        return value;
    }

    private static int width(final int value) {
        return range(value, 1, 1024, "width");
    }

    private static int positive(final int value, final String what) {
        return range(value, 1, Integer.MAX_VALUE, what);
    }

    private static String inputKey(final String key) {
        if (!VARIABLE.matcher(required(key, "key")).matches()) {
            throw new IllegalArgumentException("an input key may only hold letters, digits and _, not " + key);
        }
        return key;
    }

    // --- the dialogs ------------------------------------------------------------------------

    /** A dialog made by a plugin: one shown as it is, or an entry it adds to the registry. */
    public record Inline(@Nullable NamespacedKey registeredKey, DialogBase base, DialogType type) implements Dialog {
        @Override
        public NamespacedKey getKey() {
            if (this.registeredKey == null) {
                throw new IllegalStateException("this dialog is not in the registry, so it has no key");
            }
            return this.registeredKey;
        }
    }

    public static final class Builder implements DialogRegistryEntry.Builder {
        private @Nullable DialogBase base;
        private @Nullable DialogType type;

        @Override
        public DialogBase base() {
            return required(this.base, "base");
        }

        @Override
        public DialogType type() {
            return required(this.type, "type");
        }

        @Override
        public Builder base(final DialogBase base) {
            this.base = base;
            return this;
        }

        @Override
        public Builder type(final DialogType type) {
            this.type = type;
            return this;
        }

        @Override
        public RegistryValueSetBuilder<Dialog, DialogRegistryEntry.Builder> registryValueSet() {
            final List<Dialog> values = new ArrayList<>();
            return new RegistryValueSetBuilder<Dialog, DialogRegistryEntry.Builder>() {
                @Override
                public RegistryValueSetBuilder<Dialog, DialogRegistryEntry.Builder> add(final Consumer<RegistryBuilderFactory<Dialog, ? extends DialogRegistryEntry.Builder>> consumer) {
                    values.add(HostDialogs.build(null, consumer));
                    return this;
                }

                @Override
                public RegistryValueSet<Dialog> build() {
                    return RegistrySet.valueSet(RegistryKey.DIALOG, values);
                }
            };
        }

        public Inline toDialog(final @Nullable NamespacedKey key) {
            return new Inline(key, this.base(), this.type());
        }
    }

    /** Runs a plugin's builder code. */
    public static Inline build(final @Nullable NamespacedKey key, final Consumer<RegistryBuilderFactory<Dialog, ? extends DialogRegistryEntry.Builder>> consumer) {
        final Builder[] made = new Builder[1];
        consumer.accept(new RegistryBuilderFactory<Dialog, Builder>() {
            @Override
            public Builder empty() {
                return made[0] = new Builder();
            }

            @Override
            public Builder copyFrom(final TypedKey<Dialog> from) {
                final Dialog dialog = io.papermc.paper.registry.RegistryAccess.registryAccess().getRegistry(RegistryKey.DIALOG).get(from.key());
                if (!(dialog instanceof Inline inline)) {
                    throw Unsupported.feature("Copying the dialog " + from.key() + " (only dialogs plugins added can be copied)");
                }
                return made[0] = (Builder) new Builder().base(inline.base()).type(inline.type());
            }
        });
        return required(made[0], "a builder from the factory").toDialog(key);
    }

    @Override
    public Dialog createDialog(final Consumer<RegistryBuilderFactory<Dialog, ? extends DialogRegistryEntry.Builder>> consumer) {
        return build(null, consumer);
    }

    @Override
    public MusicInstrument createInstrument(final Consumer<RegistryBuilderFactory<MusicInstrument, ? extends InstrumentRegistryEntry.Builder>> consumer) {
        throw Unsupported.method("MusicInstrument.create");
    }

    @Override
    public TrimMaterial createTrimMaterial(final Consumer<RegistryBuilderFactory<TrimMaterial, ? extends TrimMaterialRegistryEntry.Builder>> consumer) {
        throw Unsupported.method("TrimMaterial.create");
    }

    @Override
    public TrimPattern createTrimPattern(final Consumer<RegistryBuilderFactory<TrimPattern, ? extends TrimPatternRegistryEntry.Builder>> consumer) {
        throw Unsupported.method("TrimPattern.create");
    }

    // --- base -------------------------------------------------------------------------------

    record Base(Component title, @Nullable Component externalTitle, boolean canCloseWithEscape, boolean pause,
                DialogBase.DialogAfterAction afterAction, List<DialogBody> body, List<DialogInput> inputs) implements DialogBase {
        Base {
            required(title, "title");
            required(afterAction, "afterAction");
            if (pause && afterAction == DialogBase.DialogAfterAction.NONE) {
                throw new IllegalArgumentException("Dialogs that pause the game must use after_action values that unpause it after user action!");
            }
            body = List.copyOf(body);
            inputs = List.copyOf(inputs);
        }
    }

    @Override
    public DialogBase.Builder dialogBaseBuilder(final Component title) {
        return new DialogBase.Builder() {
            private @Nullable Component externalTitle;
            private boolean canClose = true;
            private boolean pause = true;
            private DialogBase.DialogAfterAction afterAction = DialogBase.DialogAfterAction.CLOSE;
            private List<? extends DialogBody> body = List.of();
            private List<? extends DialogInput> inputs = List.of();

            @Override
            public DialogBase.Builder externalTitle(final @Nullable Component value) {
                this.externalTitle = value;
                return this;
            }

            @Override
            public DialogBase.Builder canCloseWithEscape(final boolean value) {
                this.canClose = value;
                return this;
            }

            @Override
            public DialogBase.Builder pause(final boolean value) {
                this.pause = value;
                return this;
            }

            @Override
            public DialogBase.Builder afterAction(final DialogBase.DialogAfterAction value) {
                this.afterAction = value;
                return this;
            }

            @Override
            public DialogBase.Builder body(final List<? extends DialogBody> value) {
                this.body = value;
                return this;
            }

            @Override
            public DialogBase.Builder inputs(final List<? extends DialogInput> value) {
                this.inputs = value;
                return this;
            }

            @Override
            public DialogBase build() {
                return new Base(title, this.externalTitle, this.canClose, this.pause, this.afterAction, List.copyOf(this.body), List.copyOf(this.inputs));
            }
        };
    }

    // --- buttons and actions ----------------------------------------------------------------

    record Button(Component label, @Nullable Component tooltip, int width, @Nullable DialogAction action) implements ActionButton {
        Button {
            required(label, "label");
            HostDialogs.width(width);
        }
    }

    @Override
    public ActionButton.Builder actionButtonBuilder(final Component label) {
        return new ActionButton.Builder() {
            private @Nullable Component tooltip;
            private int width = 150;
            private @Nullable DialogAction action;

            @Override
            public ActionButton.Builder tooltip(final @Nullable Component value) {
                this.tooltip = value;
                return this;
            }

            @Override
            public ActionButton.Builder width(final int value) {
                this.width = value;
                return this;
            }

            @Override
            public ActionButton.Builder action(final @Nullable DialogAction value) {
                this.action = value;
                return this;
            }

            @Override
            public ActionButton build() {
                return new Button(label, this.tooltip, this.width, this.action);
            }
        };
    }

    record Custom(Key id, @Nullable BinaryTagHolder additions) implements DialogAction.CustomClickAction {
    }

    record Static(ClickEvent<?> value) implements DialogAction.StaticAction {
    }

    record Template(String template) implements DialogAction.CommandTemplateAction {
    }

    @Override
    public DialogAction.CustomClickAction register(final DialogActionCallback callback, final ClickCallback.Options options) {
        return new Custom(DialogCallbacks.register(callback, options), null);
    }

    @Override
    public DialogAction.StaticAction staticAction(final ClickEvent<?> value) {
        return new Static(required(value, "value"));
    }

    @Override
    public DialogAction.CommandTemplateAction commandTemplate(final String template) {
        return new Template(required(template, "template"));
    }

    @Override
    public DialogAction.CustomClickAction customClick(final Key id, final @Nullable BinaryTagHolder additions) {
        return new Custom(required(id, "id"), additions);
    }

    // --- body -------------------------------------------------------------------------------

    record Message(Component contents, int width) implements PlainMessageDialogBody {
        Message {
            required(contents, "contents");
            HostDialogs.width(width);
        }
    }

    record Item(ItemStack item, @Nullable PlainMessageDialogBody description, boolean showDecorations, boolean showTooltip,
                int width, int height) implements ItemDialogBody {
        Item {
            required(item, "item");
            if (item.getType().isAir()) {
                throw new IllegalArgumentException("an item body needs an item");
            }
            range(width, 1, 256, "width");
            range(height, 1, 256, "height");
        }
    }

    @Override
    public ItemDialogBody.Builder itemDialogBodyBuilder(final ItemStack item) {
        return new ItemDialogBody.Builder() {
            private @Nullable PlainMessageDialogBody description;
            private boolean decorations = true;
            private boolean tooltip = true;
            private int width = 16;
            private int height = 16;

            @Override
            public ItemDialogBody.Builder description(final @Nullable PlainMessageDialogBody value) {
                this.description = value;
                return this;
            }

            @Override
            public ItemDialogBody.Builder showDecorations(final boolean value) {
                this.decorations = value;
                return this;
            }

            @Override
            public ItemDialogBody.Builder showTooltip(final boolean value) {
                this.tooltip = value;
                return this;
            }

            @Override
            public ItemDialogBody.Builder width(final int value) {
                this.width = value;
                return this;
            }

            @Override
            public ItemDialogBody.Builder height(final int value) {
                this.height = value;
                return this;
            }

            @Override
            public ItemDialogBody build() {
                return new Item(item, this.description, this.decorations, this.tooltip, this.width, this.height);
            }
        };
    }

    @Override
    public PlainMessageDialogBody plainMessageDialogBody(final Component contents) {
        return new Message(contents, 200);
    }

    @Override
    public PlainMessageDialogBody plainMessageDialogBody(final Component contents, final int width) {
        return new Message(contents, width);
    }

    // --- inputs -----------------------------------------------------------------------------

    record Bool(String key, Component label, boolean initial, String onTrue, String onFalse) implements BooleanDialogInput {
        Bool {
            inputKey(key);
            required(label, "label");
        }
    }

    record Range(String key, int width, Component label, String labelFormat, float start, float end, @Nullable Float initial,
                 @Nullable Float step) implements NumberRangeDialogInput {
        Range {
            inputKey(key);
            required(label, "label");
            required(labelFormat, "labelFormat");
            HostDialogs.width(width);
            if (step != null && !(step > 0)) {
                throw new IllegalArgumentException("step must be positive");
            }
            if (initial != null && (initial < Math.min(start, end) || initial > Math.max(start, end))) {
                throw new IllegalArgumentException("initial must be in the range");
            }
        }
    }

    record Option(String id, @Nullable Component display, boolean initial) implements SingleOptionDialogInput.OptionEntry {
        Option {
            required(id, "id");
        }
    }

    record Choice(String key, int width, List<SingleOptionDialogInput.OptionEntry> entries, Component label,
                  boolean labelVisible) implements SingleOptionDialogInput {
        Choice {
            inputKey(key);
            required(label, "label");
            HostDialogs.width(width);
            entries = List.copyOf(entries);
            if (entries.isEmpty()) {
                throw new IllegalArgumentException("a single option input needs options");
            }
            if (entries.stream().filter(SingleOptionDialogInput.OptionEntry::initial).count() > 1) {
                throw new IllegalArgumentException("Multiple initial values");
            }
        }
    }

    record Lines(@Nullable Integer maxLines, @Nullable Integer height) implements TextDialogInput.MultilineOptions {
        Lines {
            if (maxLines != null) {
                positive(maxLines, "maxLines");
            }
            if (height != null) {
                range(height, 1, 512, "height");
            }
        }
    }

    record Text(String key, int width, Component label, boolean labelVisible, String initial, int maxLength,
                TextDialogInput.@Nullable MultilineOptions multiline) implements TextDialogInput {
        Text {
            inputKey(key);
            required(label, "label");
            required(initial, "initial");
            HostDialogs.width(width);
            positive(maxLength, "maxLength");
            if (initial.length() > maxLength) {
                throw new IllegalArgumentException("Default text length exceeds allowed size");
            }
        }
    }

    @Override
    public BooleanDialogInput.Builder booleanBuilder(final String key, final Component label) {
        return new BooleanDialogInput.Builder() {
            private boolean initial;
            private String onTrue = "true";
            private String onFalse = "false";

            @Override
            public BooleanDialogInput.Builder initial(final boolean value) {
                this.initial = value;
                return this;
            }

            @Override
            public BooleanDialogInput.Builder onTrue(final String value) {
                this.onTrue = value;
                return this;
            }

            @Override
            public BooleanDialogInput.Builder onFalse(final String value) {
                this.onFalse = value;
                return this;
            }

            @Override
            public BooleanDialogInput build() {
                return new Bool(key, label, this.initial, this.onTrue, this.onFalse);
            }
        };
    }

    @Override
    public NumberRangeDialogInput.Builder numberRangeBuilder(final String key, final Component label, final float start, final float end) {
        return new NumberRangeDialogInput.Builder() {
            private int width = 200;
            private String format = "options.generic_value";
            private @Nullable Float initial;
            private @Nullable Float step;

            @Override
            public NumberRangeDialogInput.Builder width(final int value) {
                this.width = value;
                return this;
            }

            @Override
            public NumberRangeDialogInput.Builder labelFormat(final String value) {
                this.format = value;
                return this;
            }

            @Override
            public NumberRangeDialogInput.Builder initial(final @Nullable Float value) {
                this.initial = value;
                return this;
            }

            @Override
            public NumberRangeDialogInput.Builder step(final @Nullable Float value) {
                this.step = value;
                return this;
            }

            @Override
            public NumberRangeDialogInput build() {
                return new Range(key, this.width, label, this.format, start, end, this.initial, this.step);
            }
        };
    }

    @Override
    public SingleOptionDialogInput.Builder singleOptionBuilder(final String key, final Component label, final List<SingleOptionDialogInput.OptionEntry> entries) {
        return new SingleOptionDialogInput.Builder() {
            private int width = 200;
            private boolean labelVisible = true;

            @Override
            public SingleOptionDialogInput.Builder width(final int value) {
                this.width = value;
                return this;
            }

            @Override
            public SingleOptionDialogInput.Builder labelVisible(final boolean value) {
                this.labelVisible = value;
                return this;
            }

            @Override
            public SingleOptionDialogInput build() {
                return new Choice(key, this.width, entries, label, this.labelVisible);
            }
        };
    }

    @Override
    public SingleOptionDialogInput.OptionEntry singleOptionEntry(final String id, final @Nullable Component display, final boolean initial) {
        return new Option(id, display, initial);
    }

    @Override
    public TextDialogInput.Builder textBuilder(final String key, final Component label) {
        return new TextDialogInput.Builder() {
            private int width = 200;
            private boolean labelVisible = true;
            private String initial = "";
            private int maxLength = 32;
            private TextDialogInput.@Nullable MultilineOptions multiline;

            @Override
            public TextDialogInput.Builder width(final int value) {
                this.width = value;
                return this;
            }

            @Override
            public TextDialogInput.Builder labelVisible(final boolean value) {
                this.labelVisible = value;
                return this;
            }

            @Override
            public TextDialogInput.Builder initial(final String value) {
                this.initial = value;
                return this;
            }

            @Override
            public TextDialogInput.Builder maxLength(final int value) {
                this.maxLength = value;
                return this;
            }

            @Override
            public TextDialogInput.Builder multiline(final TextDialogInput.@Nullable MultilineOptions value) {
                this.multiline = value;
                return this;
            }

            @Override
            public TextDialogInput build() {
                return new Text(key, this.width, label, this.labelVisible, this.initial, this.maxLength, this.multiline);
            }
        };
    }

    @Override
    public TextDialogInput.MultilineOptions multilineOptions(final @Nullable Integer maxLines, final @Nullable Integer height) {
        return new Lines(maxLines, height);
    }

    // --- types ------------------------------------------------------------------------------

    record Confirmation(ActionButton yesButton, ActionButton noButton) implements ConfirmationType {
        Confirmation {
            required(yesButton, "yesButton");
            required(noButton, "noButton");
        }
    }

    record DialogList(RegistrySet<Dialog> dialogs, @Nullable ActionButton exitAction, int columns, int buttonWidth) implements DialogListType {
        DialogList {
            required(dialogs, "dialogs");
            positive(columns, "columns");
            HostDialogs.width(buttonWidth);
        }
    }

    record MultiAction(List<ActionButton> actions, @Nullable ActionButton exitAction, int columns) implements MultiActionType {
        MultiAction {
            actions = List.copyOf(actions);
            if (actions.isEmpty()) {
                throw new IllegalArgumentException("a multi action dialog needs actions");
            }
            positive(columns, "columns");
        }
    }

    record Notice(ActionButton action) implements NoticeType {
        Notice {
            required(action, "action");
        }
    }

    record ServerLinks(@Nullable ActionButton exitAction, int columns, int buttonWidth) implements ServerLinksType {
        ServerLinks {
            positive(columns, "columns");
            HostDialogs.width(buttonWidth);
        }
    }

    @Override
    public ConfirmationType confirmation(final ActionButton yes, final ActionButton no) {
        return new Confirmation(yes, no);
    }

    @Override
    public DialogListType.Builder dialogList(final RegistrySet<Dialog> dialogs) {
        return new DialogListType.Builder() {
            private @Nullable ActionButton exit;
            private int columns = 2;
            private int buttonWidth = 150;

            @Override
            public DialogListType.Builder exitAction(final @Nullable ActionButton value) {
                this.exit = value;
                return this;
            }

            @Override
            public DialogListType.Builder columns(final int value) {
                this.columns = value;
                return this;
            }

            @Override
            public DialogListType.Builder buttonWidth(final int value) {
                this.buttonWidth = value;
                return this;
            }

            @Override
            public DialogListType build() {
                return new DialogList(dialogs, this.exit, this.columns, this.buttonWidth);
            }
        };
    }

    @Override
    public MultiActionType.Builder multiAction(final List<ActionButton> actions) {
        return new MultiActionType.Builder() {
            private @Nullable ActionButton exit;
            private int columns = 2;

            @Override
            public MultiActionType.Builder exitAction(final @Nullable ActionButton value) {
                this.exit = value;
                return this;
            }

            @Override
            public MultiActionType.Builder columns(final int value) {
                this.columns = value;
                return this;
            }

            @Override
            public MultiActionType build() {
                return new MultiAction(actions, this.exit, this.columns);
            }
        };
    }

    @Override
    public NoticeType notice() {
        // Vanilla's default button.
        return new Notice(new Button(Component.translatable("gui.ok"), null, 150, null));
    }

    @Override
    public NoticeType notice(final ActionButton action) {
        return new Notice(action);
    }

    @Override
    public ServerLinksType serverLinks(final @Nullable ActionButton exit, final int columns, final int buttonWidth) {
        return new ServerLinks(exit, columns, buttonWidth);
    }
}
