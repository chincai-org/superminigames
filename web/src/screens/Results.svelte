<script lang="ts">
import { onDestroy, onMount } from "svelte";
import type { Snapshot } from "../lib/types";

let {
	snapshot,
	breakSecs,
	onBackHome,
}: {
	snapshot: Snapshot | null;
	/** `ROUND_BREAK`, from the client crate (UIX-6, RND-15). */
	breakSecs: number;
	onBackHome: () => void;
} = $props();

const round = $derived(snapshot?.round ?? null);
const finished = $derived(snapshot?.phase === "match_finished");
const ranked = $derived(snapshot?.ranking ?? []);
const places = $derived(round?.placements ?? []);
const points = $derived(round?.points ?? []);
const endReason = $derived(
  round?.lastControl === 'accept_draw'
    ? 'Draw agreed — the round is drawn.'
    : round?.lastControl === 'resign'
      ? 'The round ended by resignation.'
      : null,
);

let left = $state(0);
let timer: ReturnType<typeof setInterval> | null = null;

// UIX-6: a short overlay with places and points, then a visible countdown that
// matches `ROUND_BREAK`, then the next round starts on its own (RND-15).
onMount(() => {
	timer = setInterval(() => {
		left = Math.max(0, left - 1);
	}, 1_000);
});
onDestroy(() => {
	if (timer !== null) clearInterval(timer);
});

// A new frame resets the countdown, so the overlay always shows a full break.
// PRO-22, RND-15: once the server's own `RoundCountdown` arrives it is the
// number to show, so the overlay and the match screen never disagree.
let countdownKey = "";
$effect(() => {
	const key =
		snapshot?.countdown == null
			? ""
			: `${snapshot.countdown.roundIndex}:${snapshot.countdown.startsInSecs}`;
	if (key === countdownKey) return;
	countdownKey = key;
	left = snapshot?.countdown?.startsInSecs ?? breakSecs;
});

function name(player: string): string {
	return (
		snapshot?.lobby?.seats.find((seat) => seat.player === player)?.name ??
		player.slice(0, 8)
	);
}
</script>

<section class="card" data-testid="results">
  {#if finished}
    <h2>Final standings</h2>
    {#if endReason}
      <p class="good" data-testid="round-end-reason">{endReason}</p>
    {/if}
<div class="table-wrap">
    <table>
      <thead>
        <tr>
          <th>Rank</th>
          <th>Player</th>
          <th>Points</th>
          <th>Standing</th>
        </tr>
      </thead>
      <tbody>
        {#each ranked as entry (entry.player)}
          <tr
            class:rank-1={entry.rank === 1}
            class:rank-2={entry.rank === 2}
            class:rank-3={entry.rank === 3}
          >
            <td>{entry.rank}{#if entry.rank === 1} 🏆{/if}</td>
            <td>{name(entry.player)}</td>
            <td>{entry.totalPoints}</td>
            <td class="muted">{entry.standing}</td>
          </tr>
        {/each}
      </tbody>
    </table>
</div>
    <div class="row" style="margin-top: 1rem">
      <button class="primary" onclick={onBackHome}>Back to home</button>
    </div>
  {:else}
    <h2>Round {round ? round.index + 1 : ''} result</h2>
    {#if endReason}
      <p class="good" data-testid="round-end-reason">{endReason}</p>
    {/if}
    {#if round?.skip}
      <p class="muted">Round skipped: {round.skip}</p>
    {:else}
<div class="table-wrap">
      <table>
        <thead>
          <tr>
            <th>Place</th>
            <th>Player</th>
            <th>Points</th>
          </tr>
        </thead>
        <tbody>
          {#each places as place (place.player)}
            <tr
              class:rank-1={place.place === 1}
              class:rank-2={place.place === 2}
              class:rank-3={place.place === 3}
            >
              <td>{place.place}{#if place.place === 1} 🏆{/if}</td>
              <td>{name(place.player)}</td>
              <td>{points.find((entry) => entry.player === place.player)?.points ?? 0}</td>
            </tr>
          {/each}
        </tbody>
      </table>
</div>
    {/if}
    {#if round?.forfeit.length}
      <p class="muted">Forfeited: {round.forfeit.map(name).join(', ')}</p>
    {/if}
    <p class="muted">Next round in {left}s</p>
  {/if}
</section>
