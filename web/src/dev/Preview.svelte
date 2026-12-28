<script lang="ts">
// Throwaway harness: paints one board from a position copied out of the game
// crate, so the look can be screenshotted without a server round. `?board=`
// picks which of the five (`chess`, `checkers`, `xiangqi`, `shogi`,
// `doushouqi`, the default).
import DoushouqiBoard from "../boards/doushouqi/DoushouqiBoard.svelte";
import CheckersBoard from "../boards/checkers/CheckersBoard.svelte";
import ChessBoard from "../boards/chess/ChessBoard.svelte";
import ShogiBoard from "../boards/shogi/ShogiBoard.svelte";
import XiangqiBoard from "../boards/xiangqi/XiangqiBoard.svelte";
import type { BoardPiece, BoardTerrain } from "../boards/_host/contract";
import type { RoundView } from "../lib/types";

type Seat = number;
type Start = [Seat, string, number][];

// crates/games/doushouqi/src/state.rs `Position::start`.
const DOUSHOUQI: Start = [
	[0, "tiger", 0],
	[0, "lion", 6],
	[0, "cat", 8],
	[0, "dog", 12],
	[0, "elephant", 14],
	[0, "wolf", 16],
	[0, "leopard", 18],
	[0, "rat", 20],
	[1, "lion", 56],
	[1, "tiger", 62],
	[1, "dog", 50],
	[1, "cat", 54],
	[1, "rat", 42],
	[1, "leopard", 44],
	[1, "wolf", 46],
	[1, "elephant", 48],
];

// crates/games/chess/src/state.rs `Position::start`: square = rank * 8 + file.
const CHESS_BACK = [
	"rook",
	"knight",
	"bishop",
	"queen",
	"king",
	"bishop",
	"knight",
	"rook",
];
const CHESS: Start = [];
for (let file = 0; file < 8; file += 1) {
	CHESS.push([0, CHESS_BACK[file], file]);
	CHESS.push([0, "pawn", 8 + file]);
	CHESS.push([1, "pawn", 48 + file]);
	CHESS.push([1, CHESS_BACK[file], 56 + file]);
}

// checkers: 32 dark squares, `row * 4 + file / 2` (CHK-1).
const CHECKERS: Start = [];
for (let i = 0; i < 8; i += 1) CHECKERS.push([0, "man", i]);
for (let i = 24; i < 28; i += 1) CHECKERS.push([1, "man", i]);
CHECKERS.push([0, "king", 8]);
CHECKERS.push([1, "king", 23]);

// xiangqi: 90 intersections, `rank * 9 + file` (XQ-1).
const XIANGQI_BACK = [
	"chariot",
	"horse",
	"elephant",
	"advisor",
	"general",
	"advisor",
	"elephant",
	"horse",
	"chariot",
];
const XIANGQI: Start = [];
for (let file = 0; file < 9; file += 1) {
	XIANGQI.push([0, XIANGQI_BACK[file], file]);
	XIANGQI.push([1, XIANGQI_BACK[file], 81 + file]);
}
XIANGQI.push(
	[0, "cannon", 7],
	[0, "cannon", 19],
	[1, "cannon", 70],
	[1, "cannon", 82],
);
for (const file of [0, 2, 4, 6, 8]) {
	XIANGQI.push([0, "soldier", 27 + file]);
	XIANGQI.push([1, "soldier", 54 + file]);
}

// shogi: 81 cells, `rank * 9 + file` (SHG-1).
const SHOGI: Start = [
	[0, "king", 40],
	[0, "rook", 47],
	[0, "bishop", 38],
	[0, "gold", 39],
	[0, "pawn", 36],
	[1, "king", 4],
	[1, "rook", 0],
	[1, "bishop", 6],
	[1, "gold", 5],
	[1, "pawn", 3],
];

const STARTS: Record<Seat | string, Start> = {
	doushouqi: DOUSHOUQI,
	chess: CHESS,
	checkers: CHECKERS,
	xiangqi: XIANGQI,
	shogi: SHOGI,
};

const NAMES: Record<string, string> = {
	doushouqi: "Doushouqi",
	chess: "Chess",
	checkers: "Checkers",
	xiangqi: "Xiangqi",
	shogi: "Shogi",
};

const boardId =
	new URLSearchParams(window.location.search).get("board") ?? "doushouqi";
const pieces: BoardPiece[] = (STARTS[boardId] ?? DOUSHOUQI).map(
	([seat, kind, square]) => ({
		square,
		seat,
		kind,
	}),
);

// Terrain is the game crate's own rule data (UIX-9): only the two games with
// terrain on the board have entries here.
const terrain: BoardTerrain[] = [];
if (boardId === "doushouqi") {
	for (let square = 0; square < 63; square += 1) {
		const rank = Math.floor(square / 7);
		const file = square % 7;
		if (square === 3 || square === 59) terrain.push({ square, kind: "den" });
		else if ([2, 4, 10, 58, 52, 60].includes(square))
			terrain.push({ square, kind: "trap" });
		else if (rank >= 3 && rank <= 5 && [1, 2, 4, 5].includes(file))
			terrain.push({ square, kind: "water" });
	}
}
if (boardId === "xiangqi") {
	for (let rank = 0; rank < 10; rank += 1) {
		for (let file = 3; file <= 5; file += 1) {
			if (rank <= 2 || rank >= 7)
				terrain.push({ square: rank * 9 + file, kind: "palace" });
		}
	}
}

const round: RoundView = {
	index: 0,
	gameId: boardId,
	gameName: NAMES[boardId] ?? "Doushouqi",
	timeLimitSecs: 300,
	isParticipant: true,
	participants: ["alice", "bob"],
	clocksMs: [148000, 152000],
	sideToMove: 0,
	isMyTurn: true,
	firstMovePending: false,
	mySeat: 0,
	lastControl: null,
	placements: [],
	points: [],
	forfeit: [],
	skip: null,
};

const BOARD = $derived(
	{
		chess: ChessBoard,
		checkers: CheckersBoard,
		xiangqi: XiangqiBoard,
		shogi: ShogiBoard,
		doushouqi: DoushouqiBoard,
	}[boardId] ?? DoushouqiBoard,
);
</script>

<BOARD
	{round}
	mySeat={0}
	isMyTurn={true}
	selected={null}
	targets={[]}
	{pieces}
	{terrain}
	onSquare={() => {}}
/>
