// TEST: T-UIX-4
// REQ: UIX-4
//
// T-UIX-4 dark mode: the site follows the OS colour scheme by default and the
// header toggle pins the opposite one. Going back to the OS preference drops the
// override instead of storing a value that only happens to match it.
import { describe, expect, it, vi } from "vitest";
import { get } from "svelte/store";

type Meta = {
	content: string;
	setAttribute: (name: string, value: string) => void;
};

function metaEl(initial: string): Meta {
	return {
		content: initial,
		setAttribute(_name: string, value: string) {
			this.content = value;
		},
	};
}

let storage: Map<string, string>;
let media: { matches: boolean; listener: (() => void) | null };
let schemeMeta: Meta;
let themeBar: Meta;

function stubGlobals(systemDark: boolean): void {
	storage = new Map();
	media = { matches: systemDark, listener: null };
	schemeMeta = metaEl("light dark");
	themeBar = metaEl("#fffcf5");
	vi.stubGlobal("localStorage", {
		getItem: (key: string) => storage.get(key) ?? null,
		setItem: (key: string, value: string) => {
			storage.set(key, value);
		},
		removeItem: (key: string) => {
			storage.delete(key);
		},
	});
	vi.stubGlobal("window", {
		matchMedia: () => ({
			get matches() {
				return media.matches;
			},
			addEventListener: (_type: string, cb: () => void) => {
				media.listener = cb;
			},
		}),
		addEventListener: () => {},
	});
	vi.stubGlobal("document", {
		querySelector: (selector: string) => {
			if (selector.includes("color-scheme")) return schemeMeta;
			if (selector.includes("theme-color")) return themeBar;
			return null;
		},
	});
}

async function loadTheme() {
	vi.resetModules();
	return await import("../src/lib/theme");
}

describe("dark mode", () => {
	it("t_uix_4_dark_mode_follows_the_os_and_the_toggle_pins_a_scheme", async () => {
		stubGlobals(true);
		const theme = await loadTheme();
		theme.initTheme();
		// The OS is dark: the page is dark with no stored choice at all.
		expect(get(theme.themeShown)).toBe("dark");
		expect(schemeMeta.content).toBe("light dark");
		expect(themeBar.content).toBe("#191622");

		// Pinning light stores it and the meta follows.
		theme.toggleTheme();
		expect(get(theme.themeShown)).toBe("light");
		expect(storage.get("color-scheme")).toBe("light");
		expect(schemeMeta.content).toBe("light");
		expect(themeBar.content).toBe("#fffcf5");

		// Toggling back to dark matches the OS again, so the override is dropped.
		theme.toggleTheme();
		expect(storage.has("color-scheme")).toBe(false);
		expect(schemeMeta.content).toBe("light dark");
		expect(get(theme.themeShown)).toBe("dark");
	});

	it("t_uix_4_a_stored_choice_survives_an_os_change", async () => {
		stubGlobals(false);
		const theme = await loadTheme();
		theme.initTheme();
		expect(get(theme.themeShown)).toBe("light");

		// Light OS, user pins dark.
		theme.toggleTheme();
		expect(storage.get("color-scheme")).toBe("dark");
		expect(get(theme.themeShown)).toBe("dark");

		// The OS switches to dark later; the pin stays and the page stays dark.
		media.matches = true;
		media.listener?.();
		expect(storage.get("color-scheme")).toBe("dark");
		expect(schemeMeta.content).toBe("dark");
		expect(get(theme.themeShown)).toBe("dark");
	});

	it("t_uix_4_an_unpinned_page_follows_the_os_when_it_changes", async () => {
		stubGlobals(false);
		const theme = await loadTheme();
		theme.initTheme();
		expect(get(theme.themeShown)).toBe("light");

		media.matches = true;
		media.listener?.();
		expect(get(theme.themeShown)).toBe("dark");
		expect(schemeMeta.content).toBe("light dark");
		expect(themeBar.content).toBe("#191622");
	});
});
