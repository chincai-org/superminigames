// The board host contract (UIX-4, UIX-9).
//
// T7.3 shipped a placeholder board so a whole match is playable; T7.4 adds one
// component per game under `boards/<game>/` and `boards/index.ts` picks it by the
// round's game id. Either way the host does no game reasoning: the squares that
// may be reached, the action bytes that move there, the pieces that stand on the
// board and the terrain the game marks all come from the client crate, which asks
// the game crate compiled to WASM (UIX-9, T-UIX-3).

import type { RoundView } from "../../lib/types";

/** The square indices the placeholder board paints. */
export const FAKE_SQUARES: number[] = Array.from(
	{ length: 64 },
	(_, index) => index,
);

/** One occupied square, as the game crate's own replay holds it (UIX-9). */
export interface BoardPiece {
	square: number;
	/** The seat that owns the piece. */
	seat: number;
	/** The game crate's `snake_case` piece name, e.g. `knight` or `man`. */
	kind: string;
}

/** One square the game crate marks as terrain (XQ-1, DSQ-2, DSQ-3). */
export interface BoardTerrain {
	square: number;
	/** The game crate's `snake_case` terrain name, e.g. `water` or `palace`. */
	kind: string;
}

export interface BoardProps {
	/** The round the server last described. */
	round: RoundView;
	/** The seat the player holds in this round, for orienting the board. */
	mySeat: number | null;
	/** `null` when the mirror cannot tell yet (LAT-8). */
	isMyTurn: boolean | null;
	/** The square whose selection is on screen. */
	selected: number | null;
	/** The squares the game allows from `selected` (UIX-9). */
	targets: number[];
	/** What stands where, from the game crate (UIX-9, T-UIX-3). */
	pieces: BoardPiece[];
	/** The terrain the game marks, from the game crate (UIX-9). */
	terrain: BoardTerrain[];
	/** The player picked a square. */
	onSquare: (square: number) => void;
}

/** A 0..=63 id for a square, or `null` when the grid has no such cell. */
export function squareAt(index: number): number | null {
	return FAKE_SQUARES.includes(index) ? index : null;
}
