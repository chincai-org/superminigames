<script lang="ts">
// The shogi board (T7.4, UIX-4).
//
// The host does no game reasoning. What stands on a square, where a selection
// may go (including a drop onto an empty square, SHG-2) and the movement bytes
// all come from the client crate, which asks the shogi crate (UIX-9, T-UIX-3).
// This component only decides where to paint them: square `n` sits at file
// `n % 9`, rank `n / 9` (`crates/games/shogi/src/state.rs`), and the second seat
// sees the board turned round so its own pieces are at the bottom.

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

// A piece kind is the shogi crate's own name, with the promoted names it reports
// separately (`promoted_rook`, …), so this table only picks a glyph; it never
// decides what may move (UIX-9).
const GLYPHS: Record<string, string> = {
	pawn: "歩",
	lance: "香",
	knight: "桂",
	silver: "銀",
	gold: "金",
	bishop: "角",
	rook: "飛",
	king: "王",
	promoted_pawn: "と",
	promoted_lance: "成香",
	promoted_knight: "成桂",
	promoted_silver: "成銀",
	promoted_bishop: "馬",
	promoted_rook: "龍",
};

const bySquare = $derived(
	new Map<number, BoardPiece>(pieces.map((piece) => [piece.square, piece])),
);
</script>

<div class="frame" data-game={round.gameId}>
	<div class="board" role="grid" aria-label="shogi board">
		{#each ranks as rank (rank)}
			{#each files as file (file)}
				{@const square = squareOf(rank, file)}
				{@const piece = bySquare.get(square)}
				<button
					class="square"
					class:selected={selected === square}
					class:target={targets.includes(square)}
					class:promoted={(piece?.kind ?? "").startsWith("promoted_")}
					class:theirs={mySeat !== null && piece !== undefined && piece.seat !== mySeat}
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
</div>

<BoardFooter {round} {isMyTurn} />

<style>
	.frame {
		/* No width cap here: the match shell fits the board to the space it
		   has, so a desktop window uses the room instead of a fixed ceiling. */
		width: 100%;
		margin: 0 auto;
	}

	/* Honey kaya wood with a dark ink line grid, like a real shogi board. */
	.board {
		position: relative;
		display: grid;
		grid-template-columns: repeat(9, 1fr);
		/* Explicit equal rows: implicit auto rows size to the koma and burst the
		   cell height the moment a piece lands on a square. */
		grid-template-rows: repeat(9, 1fr);
		gap: 1px;
		padding: 0.5rem;
		/* A koma cell is 1.1 times taller than wide (3.86 x 3.52 cm). */
		aspect-ratio: 9 / 9.9;
		border-radius: 0.4rem;
		background: #3a2a16;
		box-shadow:
			0 14px 30px rgb(0 0 0 / 45%),
			inset 0 0 0 2px rgb(20 12 4 / 55%);
	}

	/* The four star points, at the promotion-zone intersections. */
	.board::after {
		content: "";
		position: absolute;
		inset: 0.5rem;
		pointer-events: none;
		background-image:
			radial-gradient(circle 2.5px at 33.33% 33.33%, #2a1d0d 98%, transparent 100%),
			radial-gradient(circle 2.5px at 66.67% 33.33%, #2a1d0d 98%, transparent 100%),
			radial-gradient(circle 2.5px at 33.33% 66.67%, #2a1d0d 98%, transparent 100%),
			radial-gradient(circle 2.5px at 66.67% 66.67%, #2a1d0d 98%, transparent 100%);
	}

	.square {
		position: relative;
		padding: 0;
		display: flex;
		align-items: center;
		justify-content: center;
		border: none;
		border-radius: 0;
		background: linear-gradient(135deg, #dcb069, #cf9f55);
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

	/* A koma is a five-sided wedge that points at its owner's opponent (SHG-2). */
	.piece {
		display: grid;
		place-items: center;
		width: 78%;
		aspect-ratio: 0.86;
		clip-path: polygon(50% 0, 100% 26%, 100% 100%, 0 100%, 0 26%);
		background: linear-gradient(in oklab, #f9e8bd, #e7c98e);
		color: #1e1509;
		filter: drop-shadow(0 1px 0.5px rgb(40 25 8 / 45%));
		font-size: clamp(0.7rem, 2.6vw, 1.1rem);
		font-weight: 600;
		line-height: 1;
	}

	/* The opponent's pieces face the other way and read upside down, as on a set. */
	.square.theirs .piece {
		rotate: 180deg;
	}

	/* A promoted piece keeps the promoted name the crate reports, in red. */
	.square.promoted .piece {
		color: #a31f1a;
	}
</style>
