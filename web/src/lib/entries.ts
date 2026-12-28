// UIX-1: the home screen offers exactly these three entries and no other way
// to join. T-UIX-1 asserts this list, so the screen renders from it instead of
// spelling the buttons out twice.
export const HOME_ENTRIES = [
	{ id: "play", label: "Play now", hint: "3 rounds, 3 min per player" },
	{
		id: "browse",
		label: "Browse lobbies",
		hint: "See the open public lobbies",
	},
	{
		id: "create",
		label: "Create lobby",
		hint: "Host a match with your settings",
	},
] as const;

export type HomeEntry = (typeof HOME_ENTRIES)[number];
