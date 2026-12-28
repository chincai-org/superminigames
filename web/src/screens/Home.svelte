<script lang="ts">
import { onMount } from "svelte";
import { HOME_ENTRIES } from "../lib/entries";
import type { Snapshot } from "../lib/types";

let {
	playerName,
	snapshot,
	onBrowse,
	onPlay,
	onLeaveQueue,
	onCreateLobby,
}: {
	playerName: string;
	snapshot: Snapshot | null;
	onBrowse: () => void;
	onPlay: () => void;
	onLeaveQueue: () => void;
	onCreateLobby: (rounds: number, minutes: number) => void;
} = $props();

let rounds = $state(3);
let minutes = $state(5);
let creating = $state(false);

const queued = $derived(snapshot?.queue.state === "queued");
const inMatch = $derived(snapshot?.matchFound != null);

// The server reports how long the queue has waited in coarse steps, so showing
// `waitedSecs` raw would jump 0s, 6s, 12s. The display therefore runs its own
// stopwatch from the first queued snapshot, which is what a player expects a
// clock to do; a requeue starts it again from zero.
let waited = $state(0);
let startedAt = 0;

$effect(() => {
	const queue = snapshot?.queue;
	if (queue?.state !== "queued") {
		startedAt = 0;
		waited = 0;
		return;
	}
	if (startedAt === 0) {
		startedAt = Date.now() - queue.waitedSecs * 1000;
		waited = queue.waitedSecs;
	}
});

onMount(() => {
	const id = setInterval(() => {
		if (startedAt !== 0) waited = Math.max(waited, Math.floor((Date.now() - startedAt) / 1000));
	}, 250);
	return () => clearInterval(id);
});

// UIX-1: exactly Play now, Browse lobbies and Create lobby. Nothing else on
// this screen joins anything; a private code lives on the lobby list (UIX-2).
function entry(id: string): void {
	if (id === "play") onPlay();
	else if (id === "browse") onBrowse();
	else creating = true;
}
</script>

<section class="card">
  <h2>Welcome, {playerName}</h2>

  <div class="entries">
    {#each HOME_ENTRIES as item (item.id)}
      <button
        class="entry"
        class:primary={item.id === 'play'}
        class:fun={item.id === 'create'}
        data-entry={item.id}
        disabled={queued && item.id === 'play'}
        onclick={() => entry(item.id)}
      >
        {item.label}
        <small>{item.hint}</small>
      </button>
    {/each}
  </div>

  {#if queued}
    <p class="row" style="margin-top: 1rem">
      <span class="muted" data-testid="queue-wait">In the quick queue · {waited}s</span>
      <button onclick={onLeaveQueue}>Leave queue</button>
    </p>
  {/if}

  {#if inMatch}
    <p class="good">Match found — accept it from the lobby room.</p>
  {/if}

  {#if creating}
    <div class="card" style="margin-top: 1rem">
      <h2>New lobby</h2>
      <div class="row">
        <p>
          <label for="rounds">Rounds</label>
          <input id="rounds" type="number" min="1" max="100" bind:value={rounds} />
        </p>
        <p>
          <label for="minutes">Minutes per round</label>
          <input id="minutes" type="number" min="1" max="60" bind:value={minutes} />
        </p>
      </div>
      <p class="muted">A public lobby is listed; anyone may join from the list.</p>
      <div class="row">
        <button
          class="primary"
          onclick={() => {
            onCreateLobby(rounds, minutes);
            creating = false;
          }}
        >
          Create
        </button>
        <button onclick={() => (creating = false)}>Cancel</button>
      </div>
    </div>
  {/if}
</section>
