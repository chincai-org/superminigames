<script lang="ts">
// The doushouqi board (T7.4, UIX-4).
//
// The host does no game reasoning. What stands on a square, where a selection
// may go and the movement bytes all come from the client crate, which asks the
// doushouqi crate (UIX-9, T-UIX-3). This component only decides where to paint
// them: square `n` sits at file `n % 7`, rank `n / 7`
// (`crates/games/doushouqi/src/state.rs`), and the second seat sees the board
// turned round so its own pieces are at the bottom. The water, dens and traps are
// the crate's rule data and arrive as `terrain`, so this grid does not restate
// them (UIX-9).
//
// The look follows a printed Jungle board: a jungle ground with two rivers, a
// lair in the middle of each back row and three traps around each lair, each
// labelled the way the traditional set labels them (獸穴 lair, 陷阱 trap, 河
// river). The labels are decoration only; the terrain kinds already say what
// each square is.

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
	terrain,
	onSquare,
}: BoardProps = $props();

const ranks = $derived(orderFor(mySeat));
const files = $derived(filesFor(mySeat));

// A piece kind is the doushouqi crate's own animal name (`rat`, `lion`, …), so
// this table only picks a character and the rank it is worth; it never decides
// what may capture what (UIX-9).
const GLYPHS: Record<string, string> = {
	rat: "鼠",
	cat: "貓",
	dog: "狗",
	wolf: "狼",
	leopard: "豹",
	tiger: "虎",
	lion: "獅",
	elephant: "象",
};

const RANK: Record<string, number> = {
	rat: 1,
	cat: 2,
	dog: 3,
	wolf: 4,
	leopard: 5,
	tiger: 6,
	lion: 7,
	elephant: 8,
};

/** The faint character a traditional set prints on a special square. */
const MARKS: Record<string, string> = {
	den: "獸穴",
	trap: "陷",
	water: "河",
};

const bySquare = $derived(
	new Map<number, BoardPiece>(pieces.map((piece) => [piece.square, piece])),
);
const terrainAt = $derived(
	new Map<number, string>(terrain.map((entry) => [entry.square, entry.kind])),
);
</script>

<div class="frame" data-game={round.gameId}>
	<div class="board" role="grid" aria-label="doushouqi board">
		{#each ranks as rank (rank)}
			{#each files as file (file)}
				{@const square = squareOf(rank, file)}
				{@const piece = bySquare.get(square)}
				{@const kind = terrainAt.get(square)}
				<button
					class="square"
					class:water={kind === "water"}
					class:trap={kind === "trap"}
					class:den={kind === "den"}
					class:selected={selected === square}
					class:target={targets.includes(square)}
					data-square={square}
					data-kind={piece?.kind}
					data-side={piece?.seat}
					aria-label={piece ? `${piece.kind} on square ${square}` : `square ${square}`}
					onclick={() => onSquare(square)}
				>
					{#if kind}
						<span class="mark" aria-hidden="true">{MARKS[kind] ?? ""}</span>
					{/if}
					{#if piece}
						<span class="piece" aria-hidden="true">
							{GLYPHS[piece.kind] ?? "?"}
							<small>{RANK[piece.kind] ?? "?"}</small>
						</span>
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
		padding: 0.5rem;
		border-radius: 0.7rem;
		/* A plain wooden tray, as a printed Jungle set is pasted into. */
		background: linear-gradient(in oklab, #7b5327 0%, #5c3c1b 55%, #432a11 100%);
		box-shadow:
			0 16px 34px rgb(0 0 0 / 50%),
			0 2px 0 rgb(255 255 255 / 12%) inset,
			0 -2px 0 rgb(0 0 0 / 35%) inset;
	}

	/* The jungle: a dark canopy ground with lighter clearings behind the grid. */
	.board {
		position: relative;
		isolation: isolate;
		display: grid;
		/* Both tracks are explicit and equal: with implicit auto rows a row holding a
		   piece grows and an empty row shrinks, so the 7x9 grid came out uneven. */
		grid-template-columns: repeat(7, minmax(0, 1fr));
		grid-template-rows: repeat(9, minmax(0, 1fr));
		gap: 3px;
		padding: 3px;
		aspect-ratio: 7 / 9;
		border-radius: 0.45rem;
		background:
			radial-gradient(60% 45% at 22% 18%, rgb(126 178 96 / 32%), transparent 70%),
			radial-gradient(55% 40% at 82% 74%, rgb(104 164 92 / 26%), transparent 72%),
			radial-gradient(70% 60% at 50% 50%, transparent 40%, rgb(0 0 0 / 34%) 100%),
			linear-gradient(in oklab, #3a6b3c, #244a2a 70%, #1d3d22);
		box-shadow: 0 0 0 2px rgb(0 0 0 / 30%) inset;
	}

	.square {
		position: relative;
		padding: 0;
		min-width: 0;
		min-height: 0;
		display: flex;
		align-items: center;
		justify-content: center;
		border: none;
		border-radius: 0.15rem;
		overflow: hidden;
		/* Land: a mossy clearing, lightly translucent so the canopy shows. */
		background:
			radial-gradient(120% 90% at 30% 20%, rgb(255 255 255 / 10%), transparent 60%),
			linear-gradient(in oklab, rgb(94 142 78 / 82%), rgb(66 112 60 / 82%));
		box-shadow: 0 0 0 1px rgb(0 0 0 / 18%) inset;
	}

	/* The rivers: two darker channels with drifting ripples. */
	.square.water {
		background:
			repeating-linear-gradient(
				105deg,
				rgb(255 255 255 / 12%) 0 2px,
				transparent 2px 9px
			),
			repeating-linear-gradient(
				-15deg,
				rgb(255 255 255 / 6%) 0 1px,
				transparent 1px 14px
			),
			linear-gradient(in oklab, #2f6f9e, #1d4a6d 75%);
		box-shadow: 0 0 0 1px rgb(0 0 0 / 25%) inset;
	}

	/* A trap around a lair: bare sand with a snare ring. */
	.square.trap {
		background:
			repeating-linear-gradient(
				45deg,
				rgb(0 0 0 / 12%) 0 2px,
				transparent 2px 6px
			),
			linear-gradient(in oklab, #bf8d3c, #97702c);
		box-shadow:
			0 0 0 1px rgb(0 0 0 / 25%) inset,
			0 0 0 3px rgb(191 141 60 / 22%) inset;
	}

	/* A lair: the dark hollow at the end of the board. */
	.square.den {
		background:
			radial-gradient(circle at 50% 45%, #7a5220 0 26%, #4b3316 62%, #2f200d 100%),
			linear-gradient(in oklab, #6b4a22, #38260f);
		box-shadow:
			0 0 0 2px rgb(214 168 96 / 45%) inset,
			0 0 0 1px rgb(0 0 0 / 35%) inset;
	}

	.mark {
		position: absolute;
		font-size: clamp(0.4rem, 1.6vw, 0.6rem);
		letter-spacing: 0.08em;
		line-height: 1;
		pointer-events: none;
		user-select: none;
	}

	.square.water .mark {
		color: rgb(226 244 255 / 34%);
		font-size: clamp(0.62rem, 2.4vw, 0.9rem);
	}

	.square.trap .mark {
		color: rgb(60 36 8 / 40%);
	}

	.square.den .mark {
		color: rgb(236 196 126 / 55%);
		bottom: 6%;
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
		box-shadow: 0 0 0 2px rgb(255 255 255 / 20%);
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

	/* Wooden discs, the animal and the rank it is worth (DSQ-3). */
	.piece {
		position: relative;
		z-index: 1;
		display: grid;
		place-items: center;
		width: 86%;
		aspect-ratio: 1;
		border-radius: 50%;
		background:
			radial-gradient(circle at 34% 26%, #fdf3dc, #e3c692 62%, #c9a469 100%);
		color: #2a1c0e;
		font-size: clamp(0.68rem, 3vw, 1.05rem);
		font-weight: 600;
		line-height: 1;
		box-shadow:
			0 2px 3px rgb(0 0 0 / 45%),
			0 0 0 2px rgb(120 82 32 / 55%),
			0 0 0 4px rgb(255 246 224 / 28%) inset;
	}

	.piece small {
		font-size: 0.52em;
		font-weight: 500;
		opacity: 0.7;
	}

	/* The second seat's pieces: dark wood with a light cut. */
	.square[data-side="1"] .piece {
		background:
			radial-gradient(circle at 34% 26%, #6f563a, #40301d 62%, #2a1e10 100%);
		color: #f6e8ca;
		box-shadow:
			0 2px 3px rgb(0 0 0 / 55%),
			0 0 0 2px rgb(20 12 4 / 60%),
			0 0 0 4px rgb(255 232 190 / 14%) inset;
	}
</style>
