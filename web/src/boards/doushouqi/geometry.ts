// Doushouqi board geometry (T7.4).
//
// Placement only: this file says where a square is drawn, never what may move
// there, and it holds no terrain — the board is a plain grid and the terrain
// rules stay in the crate (UIX-9, T-UIX-3). The square index is the doushouqi
// crate's own (`rank * 7 + file`, `crates/games/doushouqi/src/state.rs`), and the
// pieces, the reachable squares and the movement bytes all arrive from the WASM
// game crate.

/** The seven files and nine ranks, as the crate numbers them. */
export const FILES: readonly number[] = [0, 1, 2, 3, 4, 5, 6];
export const RANKS: readonly number[] = [0, 1, 2, 3, 4, 5, 6, 7, 8];

/** The ranks one seat paints, top row first.
 *
 * White is seat 0 and the crate starts it on rank 1, the lower half, with its den
 * on `d1` and Black's on `d9` (`Position::start`, `den`), so White plays upward
 * and reads its own home rank at the bottom: seat 0 paints the ranks downward
 * from 8 and seat 1 sees the board turned round.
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
	return rank * 7 + file;
}
