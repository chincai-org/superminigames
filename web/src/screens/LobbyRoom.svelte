<script lang="ts">
import type { Snapshot } from "../lib/types";

let {
	snapshot,
	onReady,
	onStart,
	onLeave,
}: {
	snapshot: Snapshot | null;
	onReady: (ready: boolean) => void;
	onStart: () => void;
	onLeave: () => void;
} = $props();

const lobby = $derived(snapshot?.lobby ?? null);
const me = $derived(lobby?.seats.find((seat) => seat.me) ?? null);
const iAmHost = $derived(me?.host === true);
const anyoneReady = $derived(lobby?.seats.some((seat) => seat.ready) ?? false);

// LOB-9: StartMatch needs at least two seats and every seated player Ready,
// the host included. `anyoneReady` above stays the settings lock (LOB-6).
const everyoneReady = $derived(
	(lobby?.seats.length ?? 0) >= 2 &&
		(lobby?.seats.every((seat) => seat.ready) ?? false),
);
const canStart = $derived(iAmHost && everyoneReady);
</script>

<section class="card">
  <div class="row" style="justify-content: space-between">
    <h2>{lobby?.private ? 'Private lobby' : 'Lobby'}</h2>
    <button onclick={onLeave}>Leave</button>
  </div>

  {#if !lobby}
    <p class="muted">Waiting for the lobby…</p>
  {:else}
    {#if lobby.private && snapshot?.lobbyCode}
      <p>
        <span class="muted">Join code</span>
        <strong data-testid="join-code">{snapshot.lobbyCode}</strong>
      </p>
    {/if}

<div class="table-wrap">
    <table>
      <thead>
        <tr>
          <th>Seat</th>
          <th>Player</th>
          <th>Ready</th>
        </tr>
      </thead>
      <tbody>
        {#each lobby.seats as seat, index (seat.player)}
          <tr>
            <td>{index + 1}</td>
            <td>
              {seat.name}{#if seat.host}<span class="muted"> (host)</span>{/if}{#if seat.me}<span
                  class="muted"> (you)</span
                >{/if}
            </td>
            <td class:good={seat.ready}>{seat.ready ? 'ready' : 'waiting'}</td>
          </tr>
        {/each}
      </tbody>
    </table>
</div>

    <p class="row" style="margin-top: 1rem">
      <button
        class="primary"
        disabled={me?.ready === true}
        onclick={() => onReady(true)}
      >
        Ready
      </button>
      <button disabled={me?.ready !== true} onclick={() => onReady(false)}>Not ready</button>
      {#if iAmHost}
        <button class="primary" disabled={!canStart} onclick={onStart}>Start</button>
      {/if}
    </p>

    {#if iAmHost}
      <!-- UIX-3, LOB-6: settings are shown to the host and locked while anyone
           is ready, so the fields are disabled rather than hidden. -->
      <div class="card" style="margin-top: 1rem">
        <h2>Settings</h2>
        <p class="row">
          <span class="muted">Rounds</span>
          <input
            type="number"
            value={lobby.config.rounds}
            disabled={anyoneReady || lobby.settingsLocked}
            readonly
          />
          <span class="muted">Time per round</span>
          <input
            type="number"
            value={Math.round(lobby.config.roundTimeLimitSecs / 60)}
            disabled={anyoneReady || lobby.settingsLocked}
            readonly
          />
          <span class="muted">minutes</span>
        </p>
        <p class="muted">
          Games: {lobby.config.filterGames.length === 0 ? 'all games' : `${lobby.config.filterKind === 'allow_list' ? 'only' : 'all but'} ${lobby.config.filterGames.join(', ')}`}
        </p>
      </div>
    {/if}
  {/if}
</section>
