// Which screen a frame belongs on (UIX-4, UIX-6, UIX-7).
//
// The rule is the mirror's phase and nothing else (PRO-14). `Resync` carries the
// phase, so a returning client lands on the same screen a fresh one would, which
// is what makes the reconnect banner meaningful.

import type { Screen } from "./store";
import type { Snapshot } from "./types";

/** The screen the mirror says this frame belongs on. */
export function screenFor(frame: Snapshot | null): Screen {
	if (frame === null) return "home";
	if (frame.phase === "in_round") return "match";
	if (frame.phase === "round_finished" || frame.phase === "match_finished")
		return "results";
	// PRO-22, RND-15, UIX-4, UIX-6: a slot's `ROUND_BREAK` countdown belongs to
	// the match screen before the first round and continues the results overlay
	// between rounds. Falling through to the lobby room here would drop the
	// player back into a room whose match has already started.
	if (frame.phase === "starting") return frame.round === null ? "match" : "results";
	if (frame.lobby !== null) return "room";
	return "home";
}

/**
 * Whether a frame should move the player off the screen they opened.
 *
 * `lobbies` is the only screen the player owns: a lobby list refresh or a queue
 * status must not pull them out of it (UIX-2).
 */
export function shouldFollow(current: Screen, frame: Snapshot | null): boolean {
	if (current === "auth" || current === "lobbies") {
		return current === "lobbies" && screenFor(frame) !== "home";
	}
	return current !== screenFor(frame);
}
