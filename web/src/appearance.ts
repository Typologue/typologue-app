export const appearances = ["system", "light", "dark"] as const;
export type Appearance = (typeof appearances)[number];

export function appearance(value: unknown): Appearance {
  return value === "light" || value === "dark" ? value : "system";
}

const system = window.matchMedia("(prefers-color-scheme: dark)");
let preference: Appearance = "system";

function updateTheme() {
  document.documentElement.dataset.theme = preference === "system"
    ? system.matches ? "dark" : "light"
    : preference;
}

system.addEventListener("change", updateTheme);

export function applyAppearance(value: unknown) {
  preference = appearance(value);
  updateTheme();
}
