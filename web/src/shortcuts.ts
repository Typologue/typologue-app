import defaults from "../../shared/configs/default_settings.json";

export type Shortcut = keyof typeof defaults.typing.shortcuts;
export type Bindings = Record<Shortcut, string>;

export const defaultBindings = defaults.typing.shortcuts;
export const shortcutActions = {
  retrySentence: "retry_sentence",
  speakSentence: "read_sentence",
  speakWord: "read_word",
  toggleTranslation: "show_translation",
  skipWord: "skip_word",
} as const satisfies Record<Shortcut, string>;
export const shortcuts = Object.keys(shortcutActions) as Shortcut[];

const reserved = /^(?:Alt\+KeyD|(?:Control|Meta)\+Key[ABCEFHJKLMNOPQRSTUVWXYZ]|(?:Control|Meta)\+Shift\+Key[BDEIJKNPQSTWZ]|(?:Control|Meta)\+(?:Shift\+)?Digit[0-9])$/;

function usable(binding: unknown): binding is string {
  return typeof binding === "string" && (binding === "Tab" ||
    (/^(Control|Alt|Meta)\+(Shift\+)?(?:Key[A-Z]|Digit[0-9])$/.test(binding) && !reserved.test(binding)));
}

export function loadBindings(value: unknown): Bindings {
  const bindings = {...defaultBindings};
  if (typeof value === "object" && value) {
    for (const action of shortcuts) {
      const binding = (value as Record<string, unknown>)[action];
      if (usable(binding)) bindings[action] = binding;
    }
  }
  return new Set(Object.values(bindings)).size === shortcuts.length ? bindings : {...defaultBindings};
}

export function chord(event: KeyboardEvent) {
  if (event.isComposing || event.getModifierState("AltGraph") ||
      ["Alt", "AltGraph", "Control", "Meta", "Shift"].includes(event.key)) return;
  const modifiers = [event.ctrlKey && "Control", event.altKey && "Alt", event.metaKey && "Meta", event.shiftKey && "Shift"];
  return [...modifiers.filter(Boolean), event.code || event.key].join("+");
}

export function bindingError(action: Shortcut, candidate: string, bindings: Bindings) {
  if (!usable(candidate)) return "settings.shortcuts.reserved";
  if (shortcuts.some((other) => other !== action && bindings[other] === candidate)) return "settings.shortcuts.conflict";
}

export function bindingLabel(binding: string, translate: (key: string) => string) {
  return binding.split("+").map((key) => {
    if (/^(Key|Digit)[A-Z0-9]$/.test(key)) return key.replace(/^(Key|Digit)/, "");
    return ["Alt", "Control", "Meta", "Shift", "Tab", "Escape"].includes(key)
      ? translate(`keyboard.key.${key.toLowerCase()}`) : key;
  }).join("+");
}
