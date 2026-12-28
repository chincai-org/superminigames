// Colour scheme (design system, "dark mode"): the site follows the OS scheme by
// default, and the header toggle pins the opposite one when the player asks.
//
// Per the modern web guidance the scheme is a single source of truth in the
// document: `<meta name="color-scheme">` in index.html is `light dark` for
// "follow the system", or `light`/`dark` when pinned. app.css mirrors that meta
// onto `:root { color-scheme }`, so `light-dark()` tokens, native controls and
// scrollbars all follow without any per-component code.

import { writable } from "svelte/store";

/** What the user chose: follow the OS, or pin one scheme. */
export type ThemeChoice = "system" | "light" | "dark";

/** The scheme actually painted right now. */
export type ThemeShown = "light" | "dark";

const STORAGE_KEY = "color-scheme";

const dark = window.matchMedia("(prefers-color-scheme: dark)");

/** The scheme on screen, for the toggle's icon and label. */
export const themeShown = writable<ThemeShown>(systemShown());

function systemShown(): ThemeShown {
	return dark.matches ? "dark" : "light";
}

function readStored(): ThemeChoice {
	try {
		const value = localStorage.getItem(STORAGE_KEY);
		return value === "light" || value === "dark" ? value : "system";
	} catch {
		// Storage can be blocked (private mode); following the OS still works.
		return "system";
	}
}

let choice: ThemeChoice = readStored();

function apply(): void {
	const meta = document.querySelector('meta[name="color-scheme"]');
	if (meta !== null) {
		meta.setAttribute("content", choice === "system" ? "light dark" : choice);
	}
	const shown = choice === "system" ? systemShown() : choice;
	themeShown.set(shown);
	// The browser chrome (mobile address bar, PWA title bar) matches the page.
	const bar = document.querySelector('meta[name="theme-color"]');
	if (bar !== null) {
		bar.setAttribute("content", shown === "dark" ? "#191622" : "#fffcf5");
	}
}

/**
 * Applies the stored choice and keeps it in sync with the OS (the scheme can
 * change at any time, e.g. on a day/night schedule) and with other tabs.
 */
export function initTheme(): void {
	apply();
	dark.addEventListener("change", apply);
	window.addEventListener("storage", (event) => {
		if (event.key === STORAGE_KEY || event.key === null) {
			choice = readStored();
			apply();
		}
	});
}

/**
 * Two-state toggle: it switches to the opposite of what is painted right now,
 * and stores that value unless it already matches the OS preference, in which
 * case the override is dropped so the site follows the system again.
 */
export function toggleTheme(): void {
	const shown = choice === "system" ? systemShown() : choice;
	const target: ThemeShown = shown === "dark" ? "light" : "dark";
	choice = target === systemShown() ? "system" : target;
	try {
		if (choice === "system") localStorage.removeItem(STORAGE_KEY);
		else localStorage.setItem(STORAGE_KEY, choice);
	} catch {
		// Storage blocked: the choice still applies to this page.
	}
	apply();
}
