<script lang="ts">
// The chess board (T7.4, UIX-4).
//
// The host does no game reasoning. What stands on a square, where a selection may
// go and the movement bytes all come from the client crate, which asks the chess
// crate (UIX-9, T-UIX-3). This component only decides where to paint them: square
// `n` sits at rank `n / 8`, file `n % 8` (`crates/games/chess/src/state.rs`), and
// the second seat sees the board turned round so its own pieces are at the bottom.

import type { BoardProps, BoardPiece } from "../_host/contract";
import BoardFooter from "../_host/BoardFooter.svelte";
import { filesFor, orderFor, squareOf } from "./geometry";

let {
	round,
	mySeat,
	isMyTurn,
	selected,
	targets,
	pieces,
	onSquare,
}: BoardProps = $props();

const ranks = $derived(orderFor(mySeat));
const files = $derived(filesFor(mySeat));

// A piece kind is the chess crate's own name (`pawn`, `knight`, …), so this table
// only picks a glyph; it never decides what may move (UIX-9).
const GLYPHS: Record<string, string> = {
	pawn: "♟",
	knight: "♞",
	bishop: "♝",
	rook: "♜",
	queen: "♛",
	king: "♚",
};

const bySquare = $derived(
	new Map<number, BoardPiece>(pieces.map((piece) => [piece.square, piece])),
);

/** The rank a seat reads on its own bottom row: `1` nearest that seat. */
function rankLabel(rank: number): string {
	return String(rank + 1);
}

/** The file a seat reads on its own left: `a` nearest that seat. */
function fileLabel(file: number): string {
	return String.fromCharCode(97 + file);
}
</script>

<div class="frame" data-game={round.gameId}>
	<div class="ranks" aria-hidden="true">
		{#each ranks as rank (rank)}
			<span>{rankLabel(rank)}</span>
		{/each}
	</div>
	<div class="board" role="grid" aria-label="chess board">
		{#each ranks as rank (rank)}
			{#each files as file (file)}
				{@const square = squareOf(rank, file)}
				{@const piece = bySquare.get(square)}
				<button
					class="square"
					class:light={(rank + file) % 2 === 1}
					class:selected={selected === square}
					class:target={targets.includes(square)}
					data-square={square}
					data-kind={piece?.kind}
					data-side={piece?.seat}
					aria-label={piece ? `${piece.kind} on square ${square}` : `square ${square}`}
					onclick={() => onSquare(square)}
				>
					{#if piece}
						<span class="piece" aria-hidden="true">{GLYPHS[piece.kind] ?? "?"}</span>
					{/if}
				</button>
			{/each}
		{/each}
	</div>
	<div class="files" aria-hidden="true">
		{#each files as file (file)}
			<span>{fileLabel(file)}</span>
		{/each}
	</div>
</div>

<BoardFooter {round} {isMyTurn} />

<style>
	.frame {
		display: grid;
		grid-template-columns: auto 1fr;
		grid-template-rows: 1fr auto;
		gap: 0.25rem;
		/* No width cap here: the match shell fits the board to the space it
		   has, so a desktop window uses the room instead of a fixed ceiling. */
		width: 100%;
		margin: 0 auto;
		color: #d9c39a;
	}

	.ranks {
		grid-area: 1 / 1;
		display: grid;
		grid-template-rows: repeat(8, 1fr);
		align-items: center;
		font-size: 0.65rem;
		text-align: center;
	}

	.files {
		grid-area: 2 / 2;
		display: grid;
		grid-template-columns: repeat(8, 1fr);
		font-size: 0.65rem;
		text-align: center;
	}

	/* A wooden board with cream and walnut squares, like a real set. */
	.board {
		grid-area: 1 / 2;
		position: relative;
		display: grid;
		grid-template-columns: repeat(8, 1fr);
		aspect-ratio: 1;
		overflow: hidden;
		border-radius: 0.4rem;
		box-shadow:
			0 14px 30px rgb(0 0 0 / 45%),
			inset 0 0 0 3px #6b4a2b;
	}

	.square {
		position: relative;
		aspect-ratio: 1;
		padding: 0;
		display: flex;
		align-items: center;
		justify-content: center;
		font-size: clamp(1.1rem, 4.4vw, 2rem);
		line-height: 1;
		border: none;
		border-radius: 0;
		background: #b58863;
	}

	.square.light {
		background: #f0d9b5;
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

	.piece {
		filter: drop-shadow(0 1px 1px rgb(0 0 0 / 35%));
	}

	/* Seat 0 is White and seat 1 Black, whatever seat the viewer holds. */
	.square[data-side="0"] .piece {
		color: #fdf7ea;
		text-shadow:
			0 1px 0 #6b4a2b,
			0 0 2px #3a2413;
	}

	.square[data-side="1"] .piece {
		color: #241a12;
		text-shadow: 0 1px 0 rgb(255 255 255 / 45%);
	}
</style>
