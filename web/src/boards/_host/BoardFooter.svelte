<script lang="ts">
// The board footer: whose turn it is, in the game's own side names (UIX-4).
//
// The side to move and the player's own turn both come from the client crate, so
// this only names the seat and paints a dot in that side's colour (UIX-9).
import type { RoundView } from "../../lib/types";
import { sideColour, sidesOf } from "./sides";

let {
	round,
	isMyTurn,
}: {
	round: RoundView;
	isMyTurn: boolean | null;
} = $props();

const sides = $derived(sidesOf(round.gameId));
</script>

<p class="footer">
	{#if round.sideToMove === null}
		<span class="muted">{round.gameName}</span>
	{:else}
		<span
			class="dot"
			style:background={sideColour(round.gameId, round.sideToMove)}
			aria-hidden="true"
		></span>
		<strong>{sides[round.sideToMove]}</strong> to move
	{/if}
	{#if isMyTurn === true}
		<span class="muted">· your move</span>
	{:else if isMyTurn === false}
		<span class="muted">· waiting for the opponent</span>
	{/if}
</p>

<style>
	.footer {
		display: flex;
		align-items: center;
		justify-content: center;
		gap: 0.4rem;
		font-size: 0.9rem;
		margin: 0.6rem 0 0;
	}

	/* Turn indicator: warm cream pill, coral border, bouncing side dot. The dot
	   keeps the side's own colour, which is game data, not platform styling. */
	.footer strong {
		font-family: var(--mono);
		font-weight: 700;
		color: var(--coral);
	}

	.dot {
		width: 0.7rem;
		height: 0.7rem;
		border-radius: 50%;
		box-shadow: inset 0 0 0 1px rgb(0 0 0 / 45%);
		animation: bounce 1.5s ease-in-out infinite;
	}

	@keyframes bounce {
		0%,
		100% {
			transform: translateY(0);
		}

		50% {
			transform: translateY(-4px);
		}
	}
</style>
