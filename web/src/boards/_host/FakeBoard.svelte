<script lang="ts">
import { FAKE_SQUARES, type BoardProps } from "./contract";

let {
	round,
	mySeat,
	isMyTurn,
	selected,
	targets,
	onSquare,
}: BoardProps = $props();

// T7.4 replaces this file with one board per game. The placeholder shows the
// square ids so a match is playable end to end, and it flips for the second
// seat the way the real boards will.
const squares = $derived(
	mySeat === 1 ? [...FAKE_SQUARES].reverse() : FAKE_SQUARES,
);
</script>

<div class="board" data-game={round.gameId}>
  {#each squares as square (square)}
    <button
      class="square"
      class:selected={selected === square}
      class:target={targets.includes(square)}
      data-square={square}
      aria-label={`square ${square}`}
      onclick={() => onSquare(square)}
    >
      {square}
    </button>
  {/each}
</div>

<p class="muted">
  {round.gameName}{#if isMyTurn === false}· waiting for the opponent{/if}
</p>

<style>
  .board {
    display: grid;
    grid-template-columns: repeat(8, 1fr);
    gap: 2px;
    width: min(88vw, 32rem);
    aspect-ratio: 1;
    margin: 0 auto;
  }

  .square {
    aspect-ratio: 1;
    padding: 0;
    font-size: 0.7rem;
    color: var(--muted);
    background: #222a33;
    border: 1px solid #2b3641;
    border-radius: 0.2rem;
  }

  .square.selected {
    outline: 2px solid var(--accent);
    color: var(--ink);
  }

  .square.target {
    background: #274a2f;
    color: var(--ink);
  }
</style>
