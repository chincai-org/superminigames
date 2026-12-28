<script lang="ts">
import { onDestroy, onMount } from "svelte";
import type { Snapshot } from "../lib/types";

let {
	snapshot,
	onBack,
	onRefresh,
	onJoinLobby,
	onJoinCode,
}: {
	snapshot: Snapshot | null;
	onBack: () => void;
	onRefresh: () => void;
	onJoinLobby: (lobbyId: string) => void;
	onJoinCode: (code: string) => void;
} = $props();

let code = $state("");
let codeError = $state<string | null>(null);
let timer: ReturnType<typeof setInterval> | null = null;

// UIX-2: refresh every 3 s while the list is open. The server rate-limits it
// (SEC-9), so the interval is the whole client-side policy.
onMount(() => {
	onRefresh();
	timer = setInterval(onRefresh, 3_000);
});
onDestroy(() => {
	if (timer !== null) clearInterval(timer);
});

// LOB-3/TYP-1: the six `A-Z`/`0-9` check is the client crate's, so the screen
// only reports what it threw.
function joinByCode(): void {
	codeError = null;
	try {
		onJoinCode(code.trim().toUpperCase());
	} catch (problem) {
		codeError = problem instanceof Error ? problem.message : "invalid code";
	}
}
</script>

<section class="card">
  <div class="row" style="justify-content: space-between">
    <h2>Public lobbies</h2>
    <div class="row">
      <button onclick={onRefresh}>Refresh</button>
      <button onclick={onBack}>Back</button>
    </div>
  </div>

  {#if (snapshot?.publicLobbies.length ?? 0) === 0}
    <p class="empty">No public lobbies are open right now.</p>
  {:else}
<div class="table-wrap">
    <table>
      <thead>
        <tr>
          <th>Host</th>
          <th>Seats</th>
          <th>Rounds</th>
          <th>Time per round</th>
          <th></th>
        </tr>
      </thead>
      <tbody>
        {#each snapshot?.publicLobbies ?? [] as lobby (lobby.lobbyId)}
          <tr>
            <td>{lobby.hostName}</td>
            <td>{lobby.seatsTaken}/{lobby.maxSeats}</td>
            <td>{lobby.rounds}</td>
            <td>{Math.round(lobby.roundTimeLimitSecs / 60)} min</td>
            <td>
              <button data-lobby={lobby.lobbyId} onclick={() => onJoinLobby(lobby.lobbyId)}>
                Join
              </button>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
</div>
  {/if}
</section>

<section class="card">
  <h2>Join by code</h2>
  <div class="row">
    <input id="code" placeholder="ABC123" maxlength="6" bind:value={code} />
    <button onclick={joinByCode}>Join private lobby</button>
  </div>
  {#if codeError}
    <p class="bad" role="alert">{codeError}</p>
  {/if}
</section>
