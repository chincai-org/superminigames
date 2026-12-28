<script lang="ts">
import { onMount, tick } from "svelte";
import { ClientSession } from "./lib/wire";
import { Connection, initWasm } from "./lib/wire";
import { api, ApiError } from "./lib/api";
import { screenFor, shouldFollow } from "./lib/route";
import { connection, notice, screen, snapshot, show } from "./lib/store";
import { themeShown, toggleTheme } from "./lib/theme";
import type { Screen } from "./lib/store";
import type { Snapshot } from "./lib/types";
import type { BoardPiece } from "./boards/_host/contract";
import Auth from "./screens/Auth.svelte";
import Home from "./screens/Home.svelte";
import LobbyList from "./screens/LobbyList.svelte";
import LobbyRoom from "./screens/LobbyRoom.svelte";
import Match from "./screens/Match.svelte";
import Results from "./screens/Results.svelte";

let link = $state<Connection | null>(null);
let booting = $state(true);
let playerName = $state("");

// UIX-1: Sign out and Change password live in the header account menu, so
// nothing overlaps the home entries (SEC-22).
let menuOpen = $state(false);
let changingPassword = $state(false);
let currentPassword = $state("");
let newPassword = $state("");
let passwordBusy = $state(false);
let passwordError = $state<string | null>(null);
let currentPasswordInput = $state<HTMLInputElement | undefined>(undefined);

// UIX-6, UIX-7: both constants come from the client crate, so the UI counts
// down with the server's own numbers instead of a copy (RND-15, DEC-64). They
// are read after `initWasm` below: a WASM export cannot be called before the
// module is instantiated, and the boot screen needs no countdown anyway.
let graceSecs = $state(0);
let breakSecs = $state(0);

// UIX-4: a raw transport word is not an indicator a player can read.
const connectionLabel = $derived(
	$connection === "open" ? "Connected" : $connection === "lost" ? "Reconnecting" : "",
);

onMount(() => {
	void boot();
	return () => link?.close();
});

async function boot(): Promise<void> {
	await initWasm();
	graceSecs = ClientSession.reconnect_grace_secs();
	breakSecs = ClientSession.round_break_secs();
	try {
		const me = await api.me();
		playerName = me.username;
		attach(me.player_id);
	} catch {
		// No session: the auth screen is the only entry (UIX-1).
		show("auth");
		booting = false;
	}
}

let retryTimer: ReturnType<typeof setTimeout> | null = null;

function stopRetries(): void {
	if (retryTimer !== null) {
		clearTimeout(retryTimer);
		retryTimer = null;
	}
}

/**
 * UIX-7: "Reconnecting" must mean it is actually reconnecting. A dropped socket
 * re-dials with backoff, and the server answers the new connection with a
 * `Resync` (PRO-14), so the mirror and the screen come back on their own.
 */
function scheduleRetry(playerId: string, attempt: number): void {
	stopRetries();
	const delay = Math.min(1000 * 2 ** Math.min(attempt, 3), 8000);
	retryTimer = setTimeout(() => {
		retryTimer = null;
		void retry(playerId, attempt + 1);
	}, delay);
}

async function retry(playerId: string, attempt: number): Promise<void> {
	// SEC-22: a revoked session must land on the auth screen, not spin forever.
	try {
		await api.me();
	} catch (problem) {
		if (problem instanceof ApiError && problem.status === 401) {
			snapshot.set(null);
			connection.set("offline");
			show("auth");
			return;
		}
	}
	attach(playerId, attempt);
}

/** Open the gateway for `playerId` and paint every frame it delivers. */
function attach(playerId: string, attempt = 0): void {
	link?.close();
	const next = new Connection(playerId);
	link = next;
	next.open(
		(frame) => {
			if (link !== next) return;
			snapshot.set(frame);
			connection.set("open");
			if (booting) {
				// UIX-7: a reconnect resync already names the lobby or the round, so
				// route from the first frame instead of flashing the home screen.
				booting = false;
				show(screenFor(frame));
			} else {
				follow(frame);
			}
		},
		(reason) => {
			// A superseded connection (sign out, sign in again) says nothing.
			if (link !== next) return;
			connection.set("lost");
			if (booting) {
				booting = false;
				show("home");
			}
			if (reason.startsWith("unreadable")) {
				notice.set(reason);
				return;
			}
			scheduleRetry(playerId, attempt);
		},
	);
}

/**
 * The phase decides the screen (PRO-14). `Resync` carries it after a reconnect,
 * so the same rule works for a fresh session and a returning one (UIX-7). The
 * rule itself lives in `lib/route.ts`, which is what its tests pin.
 */
function follow(frame: Snapshot): void {
	let current: Screen = "home";
	const unsubscribe = screen.subscribe((value) => (current = value));
	unsubscribe();
	if (shouldFollow(current, frame)) show(screenFor(frame));
}

async function onSignedIn(playerId: string, username: string): Promise<void> {
	playerName = username;
	attach(playerId);
	// The auth screen never follows a frame (lib/route.ts), so a fresh sign-in
	// names its own destination; a resync frame can still override it below.
	show("home");
}

async function signOut(): Promise<void> {
	menuOpen = false;
	changingPassword = false;
	stopRetries();
	link?.close();
	link = null;
	try {
		await api.logout();
	} finally {
		snapshot.set(null);
		connection.set("offline");
		show("auth");
	}
}

async function openChangePassword(): Promise<void> {
	menuOpen = false;
	passwordError = null;
	currentPassword = "";
	newPassword = "";
	changingPassword = true;
	await tick();
	currentPasswordInput?.focus();
}

function closeChangePassword(): void {
	changingPassword = false;
	currentPassword = "";
	newPassword = "";
	passwordError = null;
}

/**
 * SEC-22/SEC-4: the change endpoint throttles like login, so a 401 is an
 * ambiguous "current password wrong". A weak new password is 400 weak_password
 * with the server's own sentence naming the unmet rule (too short, too long or
 * breached), so the dialog shows that instead of guessing.
 */
function passwordProblem(problem: unknown): string {
	if (!(problem instanceof ApiError)) return "Could not reach the server";
	if (problem.status === 401) return "Your current password is incorrect.";
	return problem.message;
}

async function submitPasswordChange(event: SubmitEvent): Promise<void> {
	event.preventDefault();
	passwordBusy = true;
	passwordError = null;
	try {
		await api.changePassword(currentPassword, newPassword);
		closeChangePassword();
		// SEC-22: every other session is revoked; this one stays signed in.
		notice.set("Password changed. Other sessions were signed out.");
	} catch (problem) {
		passwordError = passwordProblem(problem);
	} finally {
		passwordBusy = false;
	}
}

function handleKey(event: KeyboardEvent): void {
	if (event.key === "Escape" && changingPassword) closeChangePassword();
}

function send(frame: Uint8Array | null | undefined): void {
	if (frame) link?.send(frame);
}

/**
 * UIX-4, LOB-17: leaving the room clears the lobby from the mirror before going
 * home, because the server answers `LeaveLobby` with nothing. Without this the
 * next frame would still carry the lobby and send the shell back to the room.
 */
function leaveLobby(): void {
	const session = link?.session;
	if (!session) return;
	send(session.cmd_leave_lobby());
	session.left_lobby();
	snapshot.set(session.snapshot() as Snapshot);
	show("home");
}

/**
 * UIX-6: the server removes the lobby when a match ends and sends nothing more,
 * so the shell forgets the finished match itself before going home. Without
 * this the mirror keeps the finished phase, and the next frame routes the
 * player straight back to the results screen. No command is sent: the lobby is
 * already gone, and `LeaveLobby` would only answer with an error.
 */
function backHome(): void {
	show("home");
	const session = link?.session;
	if (!session) return;
	session.left_lobby();
	snapshot.set(session.snapshot() as Snapshot);
}

function createLobby(rounds: number, minutes: number): void {
	const session = link?.session;
	if (!session) return;
	send(
		session.cmd_create_lobby(
			Math.max(1, Math.round(rounds)),
			Math.max(1, Math.round(minutes * 60)),
			3,
			false,
			[],
			false,
		),
	);
}
</script>

<svelte:window onkeydown={handleKey} />

<main class:wide={$screen === 'match'}>
  <header class="row bar" class:centred={$screen === 'auth'}>
    <h1>
      <span class="mark" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="24" height="24" focusable="false">
          <rect x="2" y="2" width="20" height="20" rx="7" fill="#ff6b35" />
          <circle cx="8.5" cy="8.5" r="1.7" fill="#fffcf5" />
          <circle cx="15.5" cy="15.5" r="1.7" fill="#fffcf5" />
          <circle cx="12" cy="12" r="1.7" fill="#ffb800" />
        </svg>
      </span>
      SuperMiniGames
    </h1>
    <div class="row">
      <button
        type="button"
        class="theme"
        data-testid="theme-toggle"
        aria-label={$themeShown === 'dark' ? 'Switch to light theme' : 'Switch to dark theme'}
        title={$themeShown === 'dark' ? 'Switch to light theme' : 'Switch to dark theme'}
        onclick={toggleTheme}
      >
        {#if $themeShown === 'dark'}
          <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" focusable="false">
            <circle cx="12" cy="12" r="5" fill="currentColor" />
            <path
              d="M12 2v2.5M12 19.5V22M2 12h2.5M19.5 12H22M4.9 4.9l1.8 1.8M17.3 17.3l1.8 1.8M19.1 4.9l-1.8 1.8M6.7 17.3l-1.8 1.8"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
            />
          </svg>
        {:else}
          <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" focusable="false">
            <path
              d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5Z"
              fill="currentColor"
            />
          </svg>
        {/if}
      </button>
      {#if connectionLabel}
        <span class="row muted" data-testid="connection" data-state={$connection}>
          <span
            class="dot"
            class:live={$connection === 'open'}
            class:lost={$connection === 'lost'}
            aria-hidden="true"
          ></span>
          <span class="conn-text">{connectionLabel}{$snapshot?.rttMs != null ? ` · ${$snapshot.rttMs} ms` : ''}</span>
        </span>
      {/if}
      {#if $screen !== 'auth' && playerName}
        <details class="account" bind:open={menuOpen}>
          <summary aria-label="Account menu">{playerName}</summary>
          <div class="menu">
            <button type="button" onclick={openChangePassword}>Change password</button>
            <button type="button" onclick={signOut}>Sign out</button>
          </div>
        </details>
      {/if}
    </div>
  </header>

  {#if $notice}
    <p class="bad" role="alert">{$notice}</p>
  {/if}

  {#if booting}
    <p class="muted loading" role="status"><span class="die" aria-hidden="true"></span>Checking your session…</p>
  {:else if $screen === 'auth'}
    <Auth onSignedIn={onSignedIn} />
  {:else}
    {#if $snapshot?.lastError}
      <p class="bad" role="alert">{$snapshot.lastError.message}</p>
    {/if}
    {#if $snapshot?.lobbyClosed}
      <p class="muted">Lobby closed: {$snapshot.lobbyClosed}</p>
    {/if}

    {#if $screen === 'home'}
      <Home
        playerName={playerName}
        snapshot={$snapshot}
        onBrowse={() => show('lobbies')}
        onPlay={() => send(link?.session.cmd_join_queue())}
        onLeaveQueue={() => send(link?.session.cmd_leave_queue())}
        onCreateLobby={createLobby}
      />
    {:else if $screen === 'lobbies'}
      <LobbyList
        snapshot={$snapshot}
        onBack={() => show('home')}
        onRefresh={() => send(link?.session.cmd_list_public_lobbies())}
        onJoinLobby={(lobbyId) => send(link?.session.cmd_join_lobby_by_id(lobbyId))}
        onJoinCode={(code) => send(link?.session.cmd_join_lobby_by_code(code))}
      />
    {:else if $screen === 'room'}
      <LobbyRoom
        snapshot={$snapshot}
        onReady={(ready) => send(link?.session.cmd_set_ready(ready))}
        onStart={() => send(link?.session.cmd_start_match())}
        onLeave={leaveLobby}
      />
    {:else if $screen === 'match'}
      <Match
        snapshot={$snapshot}
        {graceSecs}
        clockOf={(elapsedMs) => link?.session.displayed_clocks_ms(elapsedMs) as number[]}
        hintTargets={(from) => link?.session.hint_targets(from) ?? new Uint8Array()}
        hintActions={(from, to) => link?.session.hint_actions_to(from, to) as Uint8Array[]}
        piecesOf={() => (link?.session.board_pieces() ?? []) as BoardPiece[]}
        controls={() => (link?.session.control_actions() as { kind: string; action: Uint8Array }[]) ?? []}
        onAction={(action) => send(link?.session.cmd_game_input(action))}
        terrainOf={() => (link?.session.terrain() ?? []) as { square: number; kind: string }[]}
        drawOffer={() => link?.session.draw_offer()}
        onLeave={leaveLobby}
        onBackHome={backHome}
      />
    {:else if $screen === 'results'}
      <Results snapshot={$snapshot} {breakSecs} onBackHome={backHome} />
    {/if}
  {/if}
</main>

{#if changingPassword}
  <div class="overlay">
    <div
      class="dialog"
      role="dialog"
      aria-modal="true"
      aria-labelledby="change-password-title"
    >
      <h2 id="change-password-title">Change password</h2>
      <form onsubmit={submitPasswordChange}>
        <div class="field">
          <label for="current-password">Current password</label>
          <input
            id="current-password"
            type="password"
            autocomplete="current-password"
            bind:value={currentPassword}
            bind:this={currentPasswordInput}
            required
          />
        </div>
        <div class="field">
          <label for="new-password">New password</label>
          <input
            id="new-password"
            type="password"
            autocomplete="new-password"
            bind:value={newPassword}
            aria-describedby="new-password-hint"
            required
          />
          <p class="hint muted" id="new-password-hint">
            Use 10–128 characters. No numbers or symbols required.
          </p>
        </div>
        <div class="messages" aria-live="polite">
          {#if passwordError}<p class="bad" role="alert">{passwordError}</p>{/if}
        </div>
        <div class="row">
          <button class="primary" type="submit" disabled={passwordBusy}>
            {passwordBusy ? 'Saving…' : 'Save password'}
          </button>
          <button type="button" onclick={closeChangePassword}>Cancel</button>
        </div>
      </form>
    </div>
  </div>
{/if}

<style>
	.bar {
		position: sticky;
		top: 0;
		z-index: 15;
		justify-content: space-between;
		gap: 0.75rem;
		margin: 0 calc(var(--pad, 1.25rem) * -1) 1.5rem;
		padding: 0.7rem var(--pad, 1.25rem);
		background: var(--glass-strong);
		border-bottom: 2px solid var(--border);
		backdrop-filter: blur(8px);
	}

	.bar.centred {
		justify-content: center;
	}

	.bar h1 {
		display: flex;
		align-items: center;
		gap: 0.55rem;
		min-width: 0;
		overflow: hidden;
		color: var(--coral);
		white-space: nowrap;
		text-overflow: ellipsis;
	}

	.mark {
		display: grid;
		place-items: center;
		width: 2.15rem;
		height: 2.15rem;
		border-radius: 12px;
		background: var(--lavender);
	}

	.mark svg {
		display: block;
		width: 1.35rem;
		height: 1.35rem;
	}

	.dot {
		display: inline-block;
		width: 0.55rem;
		height: 0.55rem;
		border-radius: 50%;
		background: var(--grey);
	}

	.dot.live {
		background: var(--green);
	}

	.dot.lost {
		background: var(--amber);
	}

	/* The colour-scheme toggle: one button that switches between the two
	   schemes and keeps the OS preference as the default. */
	.theme {
		display: grid;
		place-items: center;
		width: 2.35rem;
		height: 2.35rem;
		padding: 0;
		border-radius: 20px;
		background: var(--card);
		border-color: var(--border);
		color: var(--purple);
	}

	.account {
		position: relative;
	}

	.account summary {
		list-style: none;
		max-width: 12rem;
		padding: 0.5rem 0.85rem;
		overflow: hidden;
		border: 2px solid var(--border);
		border-radius: 20px;
		background: var(--card);
		font-weight: 700;
		color: var(--ink);
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.account summary:hover {
		background: var(--lavender);
		border-color: var(--purple);
		color: var(--purple);
	}

	.account summary::-webkit-details-marker {
		display: none;
	}

	.account summary::after {
		content: ' ▾';
		color: var(--grey);
	}

	.account[open] summary {
		border-color: var(--coral);
		color: var(--coral-dark);
	}

	.menu {
		position: absolute;
		right: 0;
		top: calc(100% + 0.4rem);
		display: grid;
		gap: 0.25rem;
		min-width: 11rem;
		padding: 0.4rem;
		background: var(--card);
		border: 2px solid var(--border);
		border-radius: 16px;
		box-shadow: var(--shadow-dialog);
		z-index: 10;
	}

	.menu button {
		width: 100%;
		text-align: left;
		background: none;
		border-color: transparent;
		color: var(--ink);
	}

	.menu button:hover:not(:disabled) {
		background: var(--lavender);
		color: var(--purple);
	}

	/* UIX-4: the match screen fills the window so the whole game fits on one
	   screen without scrolling. The other screens keep the readable column.
	   dvh (not vh) so mobile browser chrome cannot push the board off screen. */
	main.wide {
		--pad: 0.75rem;
		max-width: none;
		height: 100dvh;
		padding: max(0.5rem, env(safe-area-inset-top))
			max(var(--pad), env(safe-area-inset-right))
			max(0.5rem, env(safe-area-inset-bottom))
			max(var(--pad), env(safe-area-inset-left));
		display: flex;
		flex-direction: column;
		gap: 0.25rem;
	}

	main.wide .bar {
		position: static;
		margin-bottom: 0.25rem;
	}
	@media (max-width: 44rem) {
		.bar {
			flex-wrap: nowrap;
			gap: 0.4rem;
			margin-bottom: 1rem;
			padding: 0.45rem var(--pad, 1rem);
		}

		.bar h1 {
			flex: 1 1 auto;
			gap: 0.35rem;
			font-size: 1.08rem;
		}

		.mark {
			flex: 0 0 auto;
			width: 1.9rem;
			height: 1.9rem;
			border-radius: 10px;
		}

		.mark svg {
			width: 1.2rem;
			height: 1.2rem;
		}

		.bar > .row {
			flex: 0 0 auto;
			flex-wrap: nowrap;
			gap: 0.3rem;
		}

		.theme {
			width: 2.75rem;
			height: 2.75rem;
			flex: none;
		}

		.account summary {
			max-width: 7rem;
			padding: 0.4rem 0.6rem;
		}

		/* Keep the header to one line on a phone: the dot still reports state. */
		.conn-text {
			display: none;
		}

		.bar [data-testid="connection"] {
			gap: 0;
		}
	}

	@media (max-width: 22rem) {
		.mark {
			display: none;
		}

		.bar h1 {
			font-size: 1rem;
		}

		.account summary {
			max-width: 6rem;
		}
	}
	/* Short landscape phones scroll the match instead of squeezing the board. */
	@media (max-height: 34rem) and (max-width: 60rem) {
		main.wide {
			height: auto;
			min-height: 100dvh;
		}
	}
</style>
