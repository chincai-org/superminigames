<script lang="ts">
// The xiangqi board (T7.4, UIX-4).
//
// The host does no game reasoning. What stands on an intersection, where a
// selection may go and the movement bytes all come from the client crate, which
// asks the xiangqi crate (UIX-9, T-UIX-3). This component only decides where to
// paint them: intersection `n` sits at file `n % 9`, rank `n / 9`
// (`crates/games/xiangqi/src/state.rs`), and the second seat sees the board
// turned round so its own pieces are at the bottom.

import type { BoardProps, BoardPiece } from "../_host/contract";
import BoardFooter from "../_host/BoardFooter.svelte";
import {
	FILES as BOARD_FILES,
	RANKS as BOARD_RANKS,
	filesFor,
	orderFor,
	squareOf,
} from "./geometry";

let {
	round,
	mySeat,
	isMyTurn,
	selected,
	targets,
	pieces,
	terrain,
	onSquare,
}: BoardProps = $props();

const ranks = $derived(orderFor(mySeat));
const files = $derived(filesFor(mySeat));

// Xiangqi writes the two sides' pieces with different characters (XQ-1), so the
// glyph table is per seat. A kind is still the xiangqi crate's own name
// (`general`, `chariot`, …); this only picks the character, never a rule (UIX-9).
const RED_GLYPHS: Record<string, string> = {
	general: "帥",
	advisor: "仕",
	elephant: "相",
	horse: "傌",
	chariot: "俥",
	cannon: "炮",
	soldier: "兵",
};

const BLACK_GLYPHS: Record<string, string> = {
	general: "將",
	advisor: "士",
	elephant: "象",
	horse: "馬",
	chariot: "車",
	cannon: "砲",
	soldier: "卒",
};

function glyph(piece: BoardPiece): string {
	const table = piece.seat === 0 ? RED_GLYPHS : BLACK_GLYPHS;
	return table[piece.kind] ?? "?";
}

const bySquare = $derived(
	new Map<number, BoardPiece>(pieces.map((piece) => [piece.square, piece])),
);
const terrainAt = $derived(
	new Map<number, string>(terrain.map((entry) => [entry.square, entry.kind])),
);
</script>

<div class="frame" data-game={round.gameId}>
	<div class="board" role="grid" aria-label="xiangqi board">
		<!-- XQ-1: nine verticals and ten horizontals at one even spacing, the seven
		     inner verticals stopping at the river and each palace carrying its
		     diagonals. The lines sit under the buttons and take no click (UIX-9). -->
		<svg class="grid" viewBox="0 0 9 10" preserveAspectRatio="none" aria-hidden="true">
			<rect class="edge" x="0.5" y="0.5" width="8" height="9" />
			{#each BOARD_RANKS as rank (rank)}
				<line x1="0.5" y1={rank + 0.5} x2="8.5" y2={rank + 0.5} />
			{/each}
			{#each BOARD_FILES as file (file)}
				<line x1={file + 0.5} y1="0.5" x2={file + 0.5} y2="4.5" />
				<line x1={file + 0.5} y1="5.5" x2={file + 0.5} y2="9.5" />
			{/each}
			<line x1="3.5" y1="0.5" x2="5.5" y2="2.5" />
			<line x1="5.5" y1="0.5" x2="3.5" y2="2.5" />
			<line x1="3.5" y1="7.5" x2="5.5" y2="9.5" />
			<line x1="5.5" y1="7.5" x2="3.5" y2="9.5" />
		</svg>
		{#each ranks as rank (rank)}
			{#each files as file (file)}
				{@const square = squareOf(rank, file)}
				{@const piece = bySquare.get(square)}
				<button
					class="square"
					class:palace={terrainAt.get(square) === "palace"}
					class:selected={selected === square}
					class:target={targets.includes(square)}
					data-square={square}
					data-kind={piece?.kind}
					data-side={piece?.seat}
					aria-label={piece ? `${piece.kind} on square ${square}` : `square ${square}`}
					onclick={() => onSquare(square)}
				>
					{#if piece}
						<span class="piece" aria-hidden="true">{glyph(piece)}</span>
					{/if}
				</button>
			{/each}
		{/each}
		<!-- The river between the two halves (XQ-1), written the traditional way:
		     one cell tall, inside the grid, so no extra band is added. -->
		<div class="river-label" aria-hidden="true"><span>楚河</span><span>漢界</span></div>
	</div>
</div>

<BoardFooter {round} {isMyTurn} />

<style>
	.frame {
		/* No width cap here: the match shell fits the board to the space it
		   has, so a desktop window uses the room instead of a fixed ceiling. */
		width: 100%;
		margin: 0 auto;
	}

	/* A light wooden board, the colour of a printed xiangqi set. */
	.board {
		position: relative;
		display: grid;
		grid-template-columns: repeat(9, 1fr);
		grid-template-rows: repeat(10, 1fr);
		/* Nine cells wide by ten tall: the 8 x 9 grid of squares drawn by the
		   lines plus half a cell of wood on every side, the traditional inset. */
		aspect-ratio: 9 / 10;
		border-radius: 0.5rem;
		background:
			repeating-linear-gradient(94deg, rgb(90 60 25 / 7%) 0 2px, transparent 2px 6px),
			linear-gradient(in oklab, #d9b37c, #c39c62);
		box-shadow:
			0 14px 30px rgb(0 0 0 / 45%),
			inset 0 0 0 2px rgb(90 60 25 / 40%);
	}

	.square {
		position: relative;
		z-index: 1;
		padding: 0;
		display: flex;
		align-items: center;
		justify-content: center;
		border: none;
		border-radius: 0;
		background: transparent;
		font-size: clamp(0.9rem, 3.2vw, 1.45rem);
		line-height: 1;
	}

	/* The lines of the grid (XQ-1): one even spacing, the inner verticals cut at
	   the river, the outer frame continuous. */
	.grid {
		position: absolute;
		inset: 0;
		width: 100%;
		height: 100%;
		z-index: 0;
		pointer-events: none;
	}

	.grid line,
	.grid .edge {
		fill: none;
		stroke: rgb(60 40 15 / 70%);
		stroke-width: 0.03;
	}

	.grid .edge {
		stroke-width: 0.05;
	}

	/* The palace is the game's own terrain, so the board only tints it (XQ-1). */
	.square.palace {
		background: rgb(90 60 25 / 10%);
	}

	.square.selected {
		outline: 3px solid var(--accent);
		outline-offset: -3px;
	}

	/* Legal move to an empty square: the familiar Lichess dot. */
	.square.target:not([data-kind])::after {
		content: "";
		position: absolute;
		inset: 0;
		margin: auto;
		width: 26%;
		aspect-ratio: 1;
		border-radius: 50%;
		background: rgb(24 84 40 / 45%);
	}

	/* Legal capture: a ring around the enemy piece, not a dot on its square. */
	.square.target[data-kind]::after {
		content: "";
		position: absolute;
		inset: 4%;
		z-index: 2;
		border: 0.2rem solid rgb(24 84 40 / 60%);
		border-radius: 50%;
		background: transparent;
		box-shadow: 0 0 0 2px rgb(255 255 255 / 22%);
	}

	.river-label {
		position: absolute;
		z-index: 1;
		inset-inline: 12%;
		top: 50%;
		translate: 0 -50%;
		display: flex;
		justify-content: space-between;
		pointer-events: none;
		font-size: clamp(0.75rem, 2.6vw, 1.05rem);
		letter-spacing: 0.35em;
		color: #6b4a22;
	}

	/* Wooden discs, red characters for seat 0 and black for seat 1 (XQ-1). */
	.piece {
		display: grid;
		place-items: center;
		width: 86%;
		aspect-ratio: 1;
		border-radius: 50%;
		background: radial-gradient(circle at 34% 28%, #fbf0d6, #e2c391 68%, #cfae78);
		font-weight: 600;
	}

	.square[data-side="0"] .piece {
		color: #b3241f;
		box-shadow:
			0 2px 3px rgb(60 40 15 / 45%),
			inset 0 0 0 2px rgb(179 36 31 / 55%);
	}

	.square[data-side="1"] .piece {
		color: #1e1710;
		box-shadow:
			0 2px 3px rgb(60 40 15 / 45%),
			inset 0 0 0 2px rgb(30 23 16 / 55%);
	}
</style>
