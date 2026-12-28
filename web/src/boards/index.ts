// The board each game paints (T7.4, UIX-9).
//
// The match screen asks for one by the round's game id (GME-1). Every game crate
// in the workspace has a board here; a game id this client does not know keeps
// the placeholder.

import type { Component } from "svelte";
import type { BoardProps } from "./_host/contract";
import FakeBoard from "./_host/FakeBoard.svelte";
import CheckersBoard from "./checkers/CheckersBoard.svelte";
import ChessBoard from "./chess/ChessBoard.svelte";
import DoushouqiBoard from "./doushouqi/DoushouqiBoard.svelte";
import ShogiBoard from "./shogi/ShogiBoard.svelte";
import XiangqiBoard from "./xiangqi/XiangqiBoard.svelte";

const BOARDS: Record<string, Component<BoardProps>> = {
	chess: ChessBoard,
	checkers: CheckersBoard,
	xiangqi: XiangqiBoard,
	shogi: ShogiBoard,
	doushouqi: DoushouqiBoard,
};

/** The board for `gameId`, or the placeholder when it has none (T7.4). */
export function boardFor(gameId: string): Component<BoardProps> {
	return BOARDS[gameId] ?? FakeBoard;
}
