// Xiangqi board geometry (T7.4).
//
// Placement only: this file says where an intersection is drawn, never what may
// move there. The square index is the xiangqi crate's own (`rank * 9 + file`,
// `crates/games/xiangqi/src/state.rs`), and the pieces, the reachable points and
// the movement bytes all arrive from the WASM game crate (UIX-9, T-UIX-3).

/** The nine files and ten ranks, top-left first, as one seat sees them. */
export const FILES: readonly number[] = [0, 1, 2, 3, 4, 5, 6, 7, 8];
export const RANKS: readonly number[] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

/** The order one seat paints, which is the rotation for the second seat. */
export function orderFor(mySeat: number | null): readonly number[] {
	return mySeat === 1 ? [...RANKS].reverse() : RANKS;
}

/** The same rotation for the files. */
export function filesFor(mySeat: number | null): readonly number[] {
	return mySeat === 1 ? [...FILES].reverse() : FILES;
}

/** The intersection drawn at `rank`/`file`. */
export function squareOf(rank: number, file: number): number {
	return rank * 9 + file;
}
