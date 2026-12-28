// TEST: T-UIX-1
// REQ: UIX-1
//
// T-UIX-1: given the home screen, it offers exactly Play now, Browse lobbies
// and Create lobby, and no other way to join (UIX-1, JOIN-1).
import { describe, expect, it } from "vitest";
import { HOME_ENTRIES } from "../src/lib/entries";

describe("home entries", () => {
	it("t_uix_1_offers_exactly_three_ways_to_join", () => {
		expect(HOME_ENTRIES.map((entry) => entry.label)).toEqual([
			"Play now",
			"Browse lobbies",
			"Create lobby",
		]);
		expect(HOME_ENTRIES.map((entry) => entry.id)).toEqual([
			"play",
			"browse",
			"create",
		]);
	});

	it("t_uix_1_names_every_entry_once", () => {
		const ids = new Set(HOME_ENTRIES.map((entry) => entry.id));
		expect(ids.size).toBe(HOME_ENTRIES.length);
	});
});
