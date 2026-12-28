// The shell's screen state. Everything authoritative lives in the WASM mirror
// (`Connection.snapshot`); this store only says which screen paints it.

import { writable } from "svelte/store";
import type { Snapshot } from "./types";

export type Screen =
	| "auth"
	| "home"
	| "lobbies"
	| "room"
	| "match"
	| "results";

export const screen = writable<Screen>("auth");
export const snapshot = writable<Snapshot | null>(null);
export const notice = writable<string | null>(null);
export const connection = writable<"offline" | "open" | "lost">("offline");

export function show(next: Screen): void {
	screen.set(next);
	notice.set(null);
}
