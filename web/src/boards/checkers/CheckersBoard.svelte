<script lang="ts">
// The checkers board (T7.4, UIX-4).
//
// Checkers has 32 playable squares on the dark half of an 8x8 grid, numbered
// `row * 4 + file / 2` (the checkers crate's own numbering: `row_of` / `column_of`
// in `crates/games/checkers/src/state.rs`). Only the dark cells are buttons; the
// light ones stay empty so a click can never name a square the rules do not have.
// As with every board, the pieces and the reachable squares come from the client
// crate, which asks the checkers crate (UIX-9, T-UIX-3).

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

const bySquare = $derived(
	new Map<number, BoardPiece>(pieces.map((piece) => [piece.square, piece])),
);
</script>

<div class="frame" data-game={round.gameId}>
	<div class="board" role="grid" aria-label="checkers board">
		{#each ranks as rank (rank)}
			{#each files as file (file)}
				{@const square = squareOf(rank, file)}
				{#if square === null}
					<div class="square light" aria-hidden="true"></div>
				{:else}
					{@const piece = bySquare.get(square)}
					<button
						class="square"
						class:selected={selected === square}
						class:target={targets.includes(square)}
						class:king={piece?.kind === "king"}
						data-square={square}
						data-kind={piece?.kind}
						data-side={piece?.seat}
						aria-label={piece ? `${piece.kind} on square ${square}` : `square ${square}`}
						onclick={() => onSquare(square)}
					>
						{#if piece}
							<span class="piece" aria-hidden="true"></span>
						{/if}
					</button>
				{/if}
			{/each}
		{/each}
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

	/* A wooden draughts board: walnut playing squares, pale surround. */
	.board {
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
		border: none;
		border-radius: 0;
		background: #7a5230;
	}

	.square.light {
		background: #e7cfa7;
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
		width: 24%;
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

	/* Seat 0 is Red and seat 1 White, whatever seat the viewer holds. */
	.piece {
		width: 64%;
		aspect-ratio: 1;
		border-radius: 50%;
		box-shadow:
			inset 0 -2px 4px rgb(0 0 0 / 30%),
			inset 0 2px 3px rgb(255 255 255 / 35%),
			0 2px 4px rgb(0 0 0 / 40%);
	}

	.square[data-side="0"] .piece {
		background: radial-gradient(circle at 35% 30%, #d9534f, #a12a24 70%);
	}

	.square[data-side="1"] .piece {
		background: radial-gradient(circle at 35% 30%, #fbf3e2, #d8c7a5 70%);
	}

	/* CHK-1: a king wears a second ring, so the crown is painted, not implied. */
	.square.king .piece {
		box-shadow:
			inset 0 0 0 3px rgb(0 0 0 / 45%),
			inset 0 0 0 6px rgb(255 255 255 / 30%),
			0 2px 4px rgb(0 0 0 / 40%);
	}
</style>
