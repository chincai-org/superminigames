// TEST: T-UIX-3
// REQ: UIX-9
//
// T-UIX-3: the web client contains no game-rule code of its own and uses the
// game crates compiled to WASM (UIX-9). So the boards only place squares: this
// checks every board covers its grid exactly once and agrees with the game
// crate's own square numbering, and that an unknown game id keeps the
// placeholder. Nothing here says what may move — that comes from
// `ClientSession.hint_targets`, which the Rust side replays through the crate.
import { describe, expect, it } from "vitest";
import { boardFor } from "../src/boards/index";
import FakeBoard from "../src/boards/_host/FakeBoard.svelte";
import CheckersBoard from "../src/boards/checkers/CheckersBoard.svelte";
import ChessBoard from "../src/boards/chess/ChessBoard.svelte";
import DoushouqiBoard from "../src/boards/doushouqi/DoushouqiBoard.svelte";
import ShogiBoard from "../src/boards/shogi/ShogiBoard.svelte";
import XiangqiBoard from "../src/boards/xiangqi/XiangqiBoard.svelte";
import * as checkers from "../src/boards/checkers/geometry";
import * as chess from "../src/boards/chess/geometry";
import * as doushouqi from "../src/boards/doushouqi/geometry";
import * as shogi from "../src/boards/shogi/geometry";
import * as xiangqi from "../src/boards/xiangqi/geometry";

describe("board placement", () => {
	it("t_uix_3_chess_covers_all_64_squares_once", () => {
		const seen: number[] = [];
		for (const rank of chess.RANKS) {
			for (const file of chess.FILES) {
				seen.push(chess.squareOf(rank, file));
			}
		}
		expect(seen).toHaveLength(64);
		expect(new Set(seen).size).toBe(64);
		expect(Math.min(...seen)).toBe(0);
		expect(Math.max(...seen)).toBe(63);
	});

	it("t_uix_3_checkers_paints_the_32_dark_squares_once", () => {
		const seen: number[] = [];
		for (const rank of checkers.RANKS) {
			for (const file of checkers.FILES) {
				const square = checkers.squareOf(rank, file);
				if (square !== null) seen.push(square);
			}
		}
		expect(seen).toHaveLength(32);
		expect(new Set(seen).size).toBe(32);
		expect(Math.min(...seen)).toBe(0);
		expect(Math.max(...seen)).toBe(31);
	});

	// The checkers crate numbers a square `row * 4 + file / 2` and reads it back with
	// `row_of = square / 4` and `column_of = 2 * (square % 4) + (square / 4) % 2`.
	// Painting has to invert that exactly, or a hint would land on a wrong cell.
	it("t_uix_3_checkers_agrees_with_the_crate_numbering", () => {
		for (let square = 0; square < 32; square += 1) {
			const row = Math.floor(square / 4);
			const column = 2 * (square % 4) + (Math.floor(square / 4) % 2);
			expect(checkers.squareOf(row, column)).toBe(square);
		}
	});

	it("t_uix_3_the_second_seat_sees_the_board_turned_round", () => {
		for (const geometry of [chess, checkers, doushouqi]) {
			// Seat 0's home is the low row indices (crate numbering), so seat 0 paints
			// the ranks downward and seat 1 sees the board turned round.
			expect(geometry.orderFor(0)).toEqual([...geometry.RANKS].reverse());
			expect(geometry.orderFor(1)).toEqual(geometry.RANKS);
			expect(geometry.orderFor(null)).toEqual(geometry.orderFor(0));
		}
		for (const geometry of [xiangqi, shogi]) {
			// These crates put seat 0's home at the high row indices, so seat 0 paints
			// the ranks upward and seat 1 sees the board turned round.
			expect(geometry.orderFor(0)).toEqual(geometry.RANKS);
			expect(geometry.orderFor(1)).toEqual([...geometry.RANKS].reverse());
			expect(geometry.orderFor(null)).toEqual(geometry.orderFor(0));
		}
	});

	// A player always reads their own pieces along the bottom edge: the last rank
	// painted is that seat's home rank (CHS-3, CHK-3, DSQ-5, XQ-3, SHG-3).
	it("t_uix_3_each_seat_paints_its_own_home_at_the_bottom", () => {
		type Grid = {
			RANKS: readonly number[];
			FILES: readonly number[];
			orderFor: (seat: number | null) => readonly number[];
			filesFor: (seat: number | null) => readonly number[];
		};
		const homes: { name: string; geometry: Grid; home: [number, number] }[] = [
			{ name: "chess", geometry: chess, home: [0, 7] },
			{ name: "checkers", geometry: checkers, home: [0, 7] },
			{ name: "doushouqi", geometry: doushouqi, home: [0, 8] },
			{ name: "xiangqi", geometry: xiangqi, home: [9, 0] },
			{ name: "shogi", geometry: shogi, home: [8, 0] },
		];
		for (const { name, geometry, home } of homes) {
			const ranks0 = geometry.orderFor(0);
			const ranks1 = geometry.orderFor(1);
			expect(ranks0[ranks0.length - 1], `${name} seat 0 bottom`).toBe(home[0]);
			expect(ranks1[ranks1.length - 1], `${name} seat 1 bottom`).toBe(home[1]);
			// A turned board also turns the files, so each seat's left edge is its own.
			expect(geometry.filesFor(0)[0], `${name} seat 0 left`).toBe(0);
			expect(geometry.filesFor(1)[geometry.FILES.length - 1], `${name} seat 1 left`).toBe(0);
		}
	});

	// The three remaining boards number their squares the way their crates do
	// (`rank * files + file` in `crates/games/<game>/src/state.rs`), so a hint
	// never lands on a wrong cell (UIX-9).
	it("t_uix_3_every_board_covers_its_own_grid_once", () => {
		const grids = [
			{ name: "xiangqi", geometry: xiangqi, files: 9, ranks: 10 },
			{ name: "shogi", geometry: shogi, files: 9, ranks: 9 },
			{ name: "doushouqi", geometry: doushouqi, files: 7, ranks: 9 },
		];
		for (const grid of grids) {
			const seen: number[] = [];
			for (const rank of grid.geometry.RANKS) {
				for (const file of grid.geometry.FILES) {
					seen.push(grid.geometry.squareOf(rank, file));
				}
			}
			expect(seen).toHaveLength(grid.files * grid.ranks);
			expect(new Set(seen).size).toBe(grid.files * grid.ranks);
			expect(Math.min(...seen)).toBe(0);
			expect(Math.max(...seen)).toBe(grid.files * grid.ranks - 1);
			// The crate reads a square back with `square % files` and `square / files`.
			for (const square of seen) {
				const file = square % grid.files;
				const rank = Math.floor(square / grid.files);
				expect(grid.geometry.squareOf(rank, file)).toBe(square);
			}
		}
	});

	it("t_uix_3_all_five_games_have_a_board_and_unknown_keeps_the_placeholder", () => {
		expect(boardFor("chess")).toBe(ChessBoard);
		expect(boardFor("checkers")).toBe(CheckersBoard);
		expect(boardFor("xiangqi")).toBe(XiangqiBoard);
		expect(boardFor("shogi")).toBe(ShogiBoard);
		expect(boardFor("doushouqi")).toBe(DoushouqiBoard);
		expect(boardFor("unknown")).toBe(FakeBoard);
	});
});
