// The two sides of each board, by seat (T7.4, UIX-4).
//
// Seat `0` is the first mover, so these names say which side that is per game:
// xiangqi's Red, chess's White, shogi's Sente. A board paints a side name and a
// side-to-move dot from here; the rules still come from the game crate (UIX-9).

const NAMES: Record<string, readonly [string, string]> = {
	chess: ["White", "Black"],
	checkers: ["Red", "White"],
	xiangqi: ["Red", "Black"],
	shogi: ["Sente", "Gote"],
	doushouqi: ["White", "Black"],
};

const COLOURS: Record<string, readonly [string, string]> = {
	chess: ["#f5efdf", "#20201d"],
	checkers: ["#c0392b", "#f4e9d2"],
	xiangqi: ["#b3241f", "#1e1710"],
	shogi: ["#e6c98f", "#8a6f4a"],
	doushouqi: ["#f4e9d2", "#3a2c1c"],
};

/** The two side names of `gameId`, seat `0` first. */
export function sidesOf(gameId: string): readonly [string, string] {
	return NAMES[gameId] ?? ["First", "Second"];
}

/** The colour a board paints `seat`'s pieces and side dot with. */
export function sideColour(gameId: string, seat: number): string {
	const pair = COLOURS[gameId] ?? ["#e8eef4", "#93a3b3"];
	return seat === 1 ? pair[1] : pair[0];
}
