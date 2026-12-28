// Checkers board geometry (T7.4).
//
// Placement only: this file says which cells are playable and what square number
// each carries. It never says what may move — the checkers crate does that, and
// the client hands the result to the board (UIX-9, T-UIX-3).
//
// Checkers uses 32 playable squares, the dark half of an 8x8 grid, numbered
// `row * 4 + file / 2`. That is the checkers crate's own numbering: `row_of`
// divides by 4 and `column_of` is `2 * (square % 4) + (square / 4) % 2`.

export const RANKS: readonly number[] = [0, 1, 2, 3, 4, 5, 6, 7];
export const FILES: readonly number[] = [0, 1, 2, 3, 4, 5, 6, 7];

/** The ranks one seat paints, top row first.
 *
 * Red is seat 0 and the crate starts its men on rows 0 to 2, crowning them on
 * row 7 (`KING_ROW`, `crates/games/checkers/src/state.rs`), so Red plays upward
 * and reads its own home row at the bottom: seat 0 paints rows downward from 7
 * and seat 1 sees the board turned round.
 */
export function orderFor(mySeat: number | null): readonly number[] {
	return mySeat === 1 ? RANKS : [...RANKS].reverse();
}

/** The files one seat paints, left column first: seat 1 sees them reversed. */
export function filesFor(mySeat: number | null): readonly number[] {
	return mySeat === 1 ? [...FILES].reverse() : FILES;
}

/** The playable square at `rank`/`file`, or `null` for a light cell. */
export function squareOf(rank: number, file: number): number | null {
	if (file % 2 !== rank % 2) return null;
	return rank * 4 + (file - (file % 2)) / 2;
}
