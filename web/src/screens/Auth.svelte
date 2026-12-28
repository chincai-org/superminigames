<script lang="ts">
import { api, ApiError } from "../lib/api";

let {
	onSignedIn,
}: {
	onSignedIn: (playerId: string, username: string) => void | Promise<void>;
} = $props();

type Mode = "login" | "register" | "forgot";

let mode = $state<Mode>("login");
let username = $state("");
let email = $state("");
let password = $state("");
let reveal = $state(false);
let busy = $state(false);
let error = $state<string | null>(null);
let info = $state<string | null>(null);

// SEC-20: the forgot endpoint answers the same way for every address, so this
// notice must never reveal whether an account exists.
const FORGOT_NOTICE = "If that email has an account, a reset link is on its way.";

function switchMode(next: Mode): void {
	mode = next;
	error = null;
	info = null;
	reveal = false;
}

async function submit(event: SubmitEvent): Promise<void> {
	event.preventDefault();
	busy = true;
	error = null;
	info = null;
	try {
		if (mode === "register") {
			await api.register(username, email, password);
			info = "Check your email for the confirmation link, then sign in.";
			mode = "login";
			password = "";
		} else if (mode === "forgot") {
			await api.forgotPassword(email);
			info = FORGOT_NOTICE;
		} else {
			const me = await api.login(username, password);
			await onSignedIn(me.player_id, me.username);
		}
	} catch (problem) {
		error = failureCopy(problem);
	} finally {
		busy = false;
	}
}

// SEC-4/SEC-20: sign-in must never say which half was wrong, and the server's
// bare "Unauthorized" is not a sentence a player should read.
function failureCopy(problem: unknown): string {
	if (!(problem instanceof ApiError)) return "Could not reach the server";
	if (mode === "login" && problem.status === 401) {
		return "Incorrect username or password.";
	}
	return problem.message;
}

const title = $derived(
	mode === "login" ? "Sign in" : mode === "register" ? "Create an account" : "Reset your password",
);
const action = $derived(
	mode === "login" ? "Sign in" : mode === "register" ? "Register" : "Send reset link",
);
</script>

<section class="card auth">
  <h2>{title}</h2>
  <form onsubmit={submit}>
    {#if mode !== 'forgot'}
      <div class="field">
        <label for="username">Username</label>
        <input
          id="username"
          name="username"
          bind:value={username}
          autocomplete="username"
          autocapitalize="none"
          spellcheck="false"
          required
        />
      </div>
    {/if}
    {#if mode !== 'login'}
      <div class="field">
        <label for="email">Email</label>
        <input
          id="email"
          name="email"
          type="email"
          bind:value={email}
          autocomplete="email"
          autocapitalize="none"
          spellcheck="false"
          required
        />
      </div>
    {/if}
    {#if mode !== 'forgot'}
      <div class="field">
        <label for="password">Password</label>
        <div class="secret">
          <input
            id="password"
            name="password"
            type={reveal ? 'text' : 'password'}
            bind:value={password}
            autocomplete={mode === 'login' ? 'current-password' : 'new-password'}
            aria-describedby={mode === 'register' ? 'password-hint' : undefined}
            required
          />
          <button
            type="button"
            class="reveal"
            aria-label={reveal ? 'Hide password' : 'Show password'}
            aria-pressed={reveal}
            aria-controls="password"
            title={reveal ? 'Hide password' : 'Show password'}
            onclick={() => (reveal = !reveal)}
          >
            <svg
              viewBox="0 0 24 24"
              width="20"
              height="20"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
              focusable="false"
            >
              <path d="M2 12s3.6-6 10-6 10 6 10 6-3.6 6-10 6-10-6-10-6Z" />
              <circle cx="12" cy="12" r="2.5" />
              {#if reveal}
                <path d="M4 4l16 16" />
              {/if}
            </svg>
            <span class="sr-only">{reveal ? 'Hide' : 'Show'}</span>
          </button>
        </div>
        {#if mode === 'register'}
          <p class="hint muted" id="password-hint">
            Use 10–128 characters. No numbers or symbols required; a unique phrase is best.
          </p>
        {/if}
      </div>
    {/if}

    {#if mode === 'login'}
      <p class="forgot">
        <button type="button" class="linkish" onclick={() => switchMode('forgot')}>
          Forgot password?
        </button>
      </p>
    {/if}

    <div class="messages" aria-live="polite">
      {#if error}<p class="bad" role="alert">{error}</p>{/if}
      {#if info}<p class="good" role="status">{info}</p>{/if}
    </div>

    <button class="primary submit" type="submit" disabled={busy}>
      {busy ? 'Working…' : action}
    </button>

    <p class="switch muted">
      {#if mode === 'forgot'}
        <button type="button" class="linkish" onclick={() => switchMode('login')}>
          Back to sign in
        </button>
      {:else if mode === 'login'}
        <button type="button" class="linkish" onclick={() => switchMode('register')}>
          Need an account?
        </button>
      {:else}
        <button type="button" class="linkish" onclick={() => switchMode('login')}>
          Have an account?
        </button>
      {/if}
    </p>
  </form>
</section>

<style>
	.auth {
		width: 100%;
		max-width: 25rem;
		margin: clamp(1rem, 8vh, 5rem) auto 1rem;
	}

	form {
		margin: 0;
	}

	.auth h2 {
		text-align: center;
	}

	.forgot {
		margin: -0.15rem 0 0.35rem;
		text-align: right;
		font-size: 0.85rem;
	}

	.forgot button {
		font-size: inherit;
	}

	.submit {
		width: 100%;
		padding: 0.7rem 0.9rem;
	}

	.switch {
		margin: 1rem 0 0;
		text-align: center;
		font-size: 0.9rem;
	}
</style>
