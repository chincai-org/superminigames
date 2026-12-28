// Chess board geometry (T7.4).
//
// Placement only: this file says where a square is drawn, never what may move.
// The square index is the chess crate's own (`rank * 8 + file`), the pieces and
// the reachable squares arrive from the WASM game crate (UIX-9, T-UIX-3).

/** The eight ranks and files, as the crate numbers them. */
export const RANKS: readonly number[] = [0, 1, 2, 3, 4, 5, 6, 7];
export const FILES: readonly number[] = [0, 1, 2, 3, 4, 5, 6, 7];

/** The ranks one seat paints, top row first.
 *
 * White is seat 0 and the crate puts White's back rank at rank 0
 * (`crates/games/chess/src/state.rs`, `Position::start`), so seat 0 paints the
 * ranks downward from 7 and reads rank 1 on its own bottom row. Seat 1 is Black
 * and sees the same board turned round. Painting this the other way up shows a
 * player their opponent's side.
 */
export function orderFor(mySeat: number | null): readonly number[] {
	return mySeat === 1 ? RANKS : [...RANKS].reverse();
}

/** The files one seat paints, left column first: seat 1 sees them reversed. */
export function filesFor(mySeat: number | null): readonly number[] {
	return mySeat === 1 ? [...FILES].reverse() : FILES;
}

/** The square drawn at `rank`/`file`. */
export function squareOf(rank: number, file: number): number {
	return rank * 8 + file;
}
