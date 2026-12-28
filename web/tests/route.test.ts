// TEST: T7.3 done-when ("match playable with a fake board") via the phase rule
// REQ: UIX-4, UIX-6, UIX-7, PRO-14
//
// The match and results screens are chosen from the mirror's phase alone. These
// tests pin that rule, so a phase the server sends always lands somewhere and a
// reconnect (which arrives as `Resync`) lands where a live session would.
import { describe, expect, it } from "vitest";
import { screenFor, shouldFollow } from "../src/lib/route";
import type { LobbyView, Snapshot } from "../src/lib/types";

function frame(overrides: Partial<Snapshot>): Snapshot {
	return {
		playerId: "p",
		phase: null,
		meSeat: null,
		lobby: null,
		lobbyCode: null,
		publicLobbies: [],
		queue: { state: "idle", waitedSecs: 0 },
		matchFound: null,
		countdown: null,
		round: null,
		totals: [],
		ranking: [],
		presence: [],
		rttMs: null,
		lastError: null,
		lobbyClosed: null,
		premove: null,
		...overrides,
	};
}

const lobby: LobbyView = {
	lobbyId: "l",
	host: "p",
	private: false,
	settingsLocked: false,
	seats: [],
	config: {
		rounds: 3,
		roundTimeLimitSecs: 360,
		maxAbsentRoundStarts: 3,
		filterKind: "ban_list",
		filterGames: [],
	},
};

describe("match routing", () => {
	it("t_uix_4_a_round_in_progress_is_the_match_screen", () => {
		expect(screenFor(frame({ phase: "in_round", lobby }))).toBe("match");
	});

	it("t_uix_6_round_and_match_results_are_the_results_screen", () => {
		expect(screenFor(frame({ phase: "round_finished", lobby }))).toBe(
			"results",
		);
		expect(screenFor(frame({ phase: "match_finished", lobby }))).toBe(
			"results",
		);
	});

	it("t_uix_4_a_countdown_before_the_first_round_is_the_match_screen", () => {
		// PRO-22, RND-15: the countdown precedes round 0 and must not be lost to
		// the lobby room the match already left.
		expect(
			screenFor(
				frame({
					phase: "starting",
					lobby,
					countdown: { roundIndex: 0, startsInSecs: 5 },
				}),
			),
		).toBe("match");
	});

	it("t_uix_6_the_break_between_rounds_keeps_the_results_overlay", () => {
		expect(
			screenFor(
				frame({
					phase: "starting",
					lobby,
					countdown: { roundIndex: 1, startsInSecs: 5 },
					round: {
						index: 0,
						gameId: "chess",
						gameName: "Chess",
						timeLimitSecs: 60,
						isParticipant: true,
						participants: [],
						clocksMs: null,
						sideToMove: null,
						isMyTurn: null,
						firstMovePending: null,
						mySeat: null,
						lastControl: null,
						placements: [],
						points: [],
						forfeit: [],
						skip: null,
					},
				}),
			),
		).toBe("results");
	});

	it("t_uix_7_a_resync_lands_on_the_same_screen_as_a_live_session", () => {
		// A reconnect reports its phase through `Resync` (PRO-14), so the same frame
		// shape must route the same way.
		expect(screenFor(frame({ phase: "in_round", lobby }))).toBe("match");
	});

	it("t_uix_1_the_lobby_list_is_not_pulled_away_by_a_handler_frame", () => {
		// UIX-2: refreshing the list must not bounce the player back home.
		expect(shouldFollow("lobbies", frame({}))).toBe(false);
		// A lobby the player joined does take them to the room.
		expect(shouldFollow("lobbies", frame({ lobby }))).toBe(true);
	});

	it("t_uix_3_an_empty_mirror_is_the_home_screen", () => {
		// A frame that only carries a queue status leaves the player on `home`.
		expect(screenFor(frame({ phase: "lobby", lobby }))).toBe("room");
		expect(screenFor(frame({}))).toBe("home");
	});
});
