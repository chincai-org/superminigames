<script lang="ts" module>
/** `m:ss` from milliseconds, rounded up so a live clock never shows 0:00 early. */
export function formatClock(ms: number): string {
	const total = Math.max(0, Math.ceil(ms / 1000));
	const minutes = Math.floor(total / 60);
	const seconds = total % 60;
	if (minutes >= 60) {
		const hours = Math.floor(minutes / 60);
		return `${hours}:${String(minutes % 60).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
	}
	return `${minutes}:${String(seconds).padStart(2, "0")}`;
}
</script>

<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { boardFor } from '../boards/index';
  import type { BoardProps, BoardPiece } from '../boards/_host/contract';
  import type { Snapshot } from '../lib/types';

  let {
    snapshot,
    graceSecs,
    clockOf,
    hintTargets,
    hintActions,
    piecesOf,
    controls,
    terrainOf,
    drawOffer,
    onAction,
    onLeave,
    onBackHome,
  }: {
    snapshot: Snapshot | null;
    /** `RECONNECT_GRACE_SECS`, from the client crate (UIX-7, DEC-64). */
    graceSecs: number;
    /** The clocks to paint, counted down from the server values (UIX-4, LAT-8). */
    clockOf: (elapsedMs: number) => number[];
    /** The squares the game allows from `from` (UIX-9). */
    hintTargets: (from: number) => Uint8Array;
    /** The action bytes from `from` that land on `to` (UIX-9). */
    hintActions: (from: number, to: number) => Uint8Array[];
    /** What stands where, from the round's own game crate (UIX-9, T-UIX-3). */
    piecesOf: () => BoardPiece[];
    /** The resign and draw bytes the round's game defines (GME-6, UIX-4). */
    controls: () => { kind: string; action: Uint8Array }[];
    /** The terrain the round's game marks, from its crate (UIX-9). */
    terrainOf: () => { square: number; kind: string }[];
    /** A standing draw offer from the rules: `mine` | `theirs` (GME-6). */
    drawOffer: () => string | undefined;
    onAction: (action: Uint8Array) => void;
    onLeave: () => void;
    onBackHome: () => void;
  } = $props();

  let selected = $state<number | null>(null);
  let targets = $state<number[]>([]);
  let startedAt = $state(0);
  let now = $state(0);
  let menuOpen = $state(false);
  let leaving = $state(false);
  let awaySince = $state<number | null>(null);
  let timer: ReturnType<typeof setInterval> | null = null;
  let noticeTimer: ReturnType<typeof setTimeout> | null = null;

  // UIX-9: the arrows and circles a player draws are planning marks, not moves.
  // They live in this shell only, and no square, target or action ever reads
  // them, so they cannot change a hint, a clock or a rule (LAT-8).
  let boardWrap = $state<HTMLElement | null>(null);
  let arrows = $state<{ from: number; to: number }[]>([]);
  let circles = $state<number[]>([]);
  let dragFrom = $state<number | null>(null);
  let dragTo = $state<number | null>(null);
  let sizeKey = $state(0);
  // UIX-4: the match fills the window, so the board is fitted to its slot: the
  // room between the two clock bars and beside the controls rail (Modern Web
  // Guidance: size-aware layout, dvh units).
  let boardSlot = $state<HTMLElement | null>(null);
  let boardFit = $state<number | null>(null);
  // The marks are drawn in board pixels, so the SVG is sized to the rendered
  // frame rather than to the wrapper that also holds the frame's padding.
  let frameBox = $state<{ w: number; h: number } | null>(null);
  let barWidth = $state<number | null>(null);

  function fitBoard(): void {
    const host = boardWrap;
    const slot = boardSlot;
    if (host === null || slot === null) return;
    const frame = host.querySelector<HTMLElement>('.frame');
    if (frame === null) return;
    const rect = frame.getBoundingClientRect();
    if (rect.width < 2 || rect.height < 2) return;
    const ratio = rect.width / rect.height;
    // The board is centred on the page, so on a wide screen it gives the
    // controls rail 14rem plus a 1rem gap on the right edge and keeps the same
    // space clear on the left; on a narrow screen the slot is only as tall as
    // the board itself, so its width alone bounds it and the page scrolls as
    // the allowed last resort.
    const wide = window.matchMedia("(min-width: 60rem)").matches;
    // The board frame is part of the wrapper, so its padding and border come
    // out of the room before the board is measured against it.
    const wrapStyle = getComputedStyle(host);
    const px = (name: string): number => parseFloat(wrapStyle[name as never] ?? "0") || 0;
    const chromeX =
      px("paddingLeft") + px("paddingRight") + px("borderLeftWidth") + px("borderRightWidth");
    const chromeY =
      px("paddingTop") + px("paddingBottom") + px("borderTopWidth") + px("borderBottomWidth");
    const room = wide ? slot.clientWidth - 2 * (224 + 16) : slot.clientWidth;
    // UIX-4: the board footer sits under the frame inside the same slot, so the
    // height budget leaves room for it; otherwise the fitted board pushes the
    // footer onto the lower clock bar.
    const footer = host.querySelector<HTMLElement>(".footer");
    const footerOuter =
      footer === null
        ? 0
        : footer.getBoundingClientRect().height +
          parseFloat(getComputedStyle(footer).marginTop);
    // The slot fills the room between the two clock bars at every width, so its
    // own height is the budget (no window-height guess that collapses on mobile).
    const budget = Math.max(0, slot.clientHeight - footerOuter - chromeY);
    // The bound is the wrapper's border-box width, so the frame's own chrome
    // comes back on top of the height-derived content width.
    // Short landscape phones: a height-fitted board would be too small to
    // tap, so keep a usable width and let the page scroll instead.
    const short = window.matchMedia("(max-height: 34rem) and (max-width: 59.99rem)").matches;
    const bound = short ? Math.min(room, 420) : Math.min(room, budget * ratio + chromeX);
    const next = Math.max(160, Math.floor(bound));
    if (boardFit === null || Math.abs(next - boardFit) > 1) boardFit = next;
    const w = Math.round(rect.width);
    const h = Math.round(rect.height);
    if (frameBox === null || Math.abs(w - frameBox.w) > 1 || Math.abs(h - frameBox.h) > 1) {
      frameBox = { w, h };
    }
  }

  const round = $derived(snapshot?.round ?? null);
  const lobby = $derived(snapshot?.lobby ?? null);
  const mySeat = $derived(round?.mySeat ?? snapshot?.meSeat ?? null);
  const isMyTurn = $derived(round?.isMyTurn ?? null);
  // GME-6: the client crate replays each round's own draw offers, so a standing
  // offer is mirrored from the rules and needs no server message of its own.
  const standingOffer = $derived(round === null ? undefined : drawOffer());
  const elapsed = $derived(startedAt === 0 ? 0 : Math.max(0, now - startedAt));
  // CLK-1: each side starts with half the round limit, so a board with no server
  // event yet shows that share rather than 0:00. Once one arrives the mirrored
  // server values are the display, counted down locally (LAT-8).
  const clocks = $derived(clockOf(elapsed));
  // UIX-4: the opponent's clock sits above the board and yours below it, the
  // way Lichess reads the two sides of the board.
  const topSeat = $derived(mySeat === null ? 0 : mySeat === 0 ? 1 : 0);
  const bottomSeat = $derived(mySeat === null ? 1 : mySeat);
  // A clock under this many milliseconds is marked the way Lichess marks a
  // low clock; the number is a display threshold and nothing reads it (LAT-8).
  const URGENT_MS = 20_000;

  // CLK-1: each side starts with half the round limit, so the bar in a clock box
  // is the share of that start the seat still has (LAT-8: display only).
  function clockShare(ms: number): string {
    const start = ((round?.timeLimitSecs ?? 0) * 1000) / 2;
    if (start <= 0) return '0';
    return String(Math.min(1, Math.max(0, ms / start)));
  }

  // UIX-4: a seat indexes `round.participants`, which the lobby seats name.
  function seatName(seat: number): string {
    const player = round?.participants[seat];
    if (player === undefined) return '';
    const entry = lobby?.seats.find((seatView) => seatView.player === player);
    if (entry !== undefined && entry.name !== '') return entry.name;
    return seat === mySeat ? 'You' : 'Opponent';
  }
  const awayLeft = $derived(
    awaySince === null
      ? null
      : Math.min(
          graceSecs,
          Math.max(0, graceSecs - Math.floor(Math.max(0, now - awaySince) / 1000)),
        ),
  );
  // PRO-22, RND-15, UIX-4: the `ROUND_BREAK` countdown the server sends before
  // every slot, the first included. It is display only, counted down locally
  // from `startsInSecs` (LAT-8), and `RoundStarting` replaces it.
  let countdownSince = $state(0);
  const countdownKey = $derived(
    snapshot?.countdown == null
      ? ''
      : `${snapshot.countdown.roundIndex}:${snapshot.countdown.startsInSecs}`,
  );
  $effect(() => {
    void countdownKey;
    countdownSince = performance.now();
  });
  const countdownLeft = $derived(
    snapshot?.countdown == null
      ? null
      : Math.max(
          0,
          snapshot.countdown.startsInSecs -
            Math.floor(Math.max(0, now - countdownSince) / 1000),
        ),
  );
  // CLK-6, UIX-4: both players see the side-to-move's first-move countdown, in
  // the side rail so it never takes a line off the board. The mirror says
  // whether the side to move has already moved (LAT-8: display only).
  const FIRST_MOVE_TIMEOUT_S = 30;
  let firstMoveSince = $state(0);
  const firstMoveKey = $derived(
    round === null
      ? ''
      : `${round.index}:${round.sideToMove ?? ''}:${round.firstMovePending === true}`,
  );
  $effect(() => {
    void firstMoveKey;
    firstMoveSince = performance.now();
  });
  const firstMoveLeft = $derived(
    round === null || round.firstMovePending !== true
      ? null
      : Math.max(
          0,
          FIRST_MOVE_TIMEOUT_S -
            Math.floor(Math.max(0, now - firstMoveSince) / 1000),
        ),
  );
  // The round label joins its own parts: an `{#if}` block contributes no space
  // of its own, so "Round 2 of 3" is built as one string (UIX-4).
  const roundLabel = $derived(
    round === null
      ? ''
      : `Round ${round.index + 1}${lobby ? ` of ${lobby.config.rounds}` : ''} · ${round.gameName}`,
  );
  const roundIndex = $derived(round?.index ?? -1);
  // UIX-4: the race start ends with a short GO! flash as the round begins, so
  // the countdown reads 5 4 3 2 1 GO! and does not just vanish.
  const GO_FLASH_MS = 700;
  let goSince = $state(0);
  // Only the round index may re-trigger the flash: a snapshot with no new round
  // (the 5 s ping, an RTT frame) must not replay GO!.
  $effect(() => {
    goSince = roundIndex < 0 ? 0 : performance.now();
  });
  const goVisible = $derived(
    round !== null &&
      countdownLeft === null &&
      now >= goSince &&
      now - goSince < GO_FLASH_MS,
  );
  const gameKey = $derived(round?.gameId ?? '');

  // GME-6: the answer to a draw offer is an ordinary broadcast action, so the
  // offerer learns the opponent declined from the mirrored round instead of
  // silence. The copy also names an agreed draw or a resignation, so a screen
  // never moves on without saying why.
  let controlNotice = $state<string | null>(null);
  let seenControl: string | null = null;
  let offeredByMe = false;

  function clearControlNotice(): void {
    if (noticeTimer !== null) clearTimeout(noticeTimer);
    noticeTimer = null;
    controlNotice = null;
  }

  $effect(() => {
    const control = round?.lastControl ?? null;
    const offer = standingOffer;
    if (control !== seenControl) {
      seenControl = control;
      clearControlNotice();
      if (control === 'decline_draw') {
        controlNotice = offeredByMe
          ? 'Your opponent declined the draw offer.'
          : 'You declined the draw offer.';
        noticeTimer = setTimeout(clearControlNotice, 4000);
      } else if (control === 'accept_draw') {
        controlNotice = 'Draw agreed — the round is drawn.';
      } else if (control === 'resign') {
        controlNotice = 'The round ended by resignation.';
      }
    }
    offeredByMe = offer === 'mine';
  });

  // UIX-4: the clocks count down locally from the last server values. This is the
  // display only, so a missed frame costs accuracy but never a decision (LAT-8).
  onMount(() => {
    timer = setInterval(() => (now = performance.now()), 200);
  });
  onDestroy(() => {
    if (timer !== null) clearInterval(timer);
    if (noticeTimer !== null) clearTimeout(noticeTimer);
  });

  // A new clock broadcast restarts the countdown from its own values (LAT-8).
  // Frames that carry no new clocks (RTT, presence) leave the running display
  // alone, and before the first broadcast the display holds the CLK-1 share
  // instead of ticking down and snapping back.
  // CLK-6: a free first move leaves both clocks unchanged, so the seat to move is
  // part of the key as well: a new turn always restarts the countdown.
  const clockKey = $derived(
    round === null
      ? ''
      : `${round.index}:${round.clocksMs?.join(',') ?? 'pending'}:${round.sideToMove ?? ''}`,
  );
  $effect(() => {
    void clockKey;
    startedAt = performance.now();
    now = startedAt;
  });

  // UIX-7: the grace starts when the server reports the disconnect (DEC-64), so
  // the countdown starts at the first frame that calls the opponent `away`.
  $effect(() => {
    const away = snapshot?.presence.some((entry) => entry.status === 'away') ?? false;
    if (!away) awaySince = null;
    else if (awaySince === null) awaySince = performance.now();
  });

  function pick(square: number): void {
    if (!round) return;
    // UIX-4, UIX-9: only the side to move may select a piece or see where it can
    // go. The waiting player never paints the opponent's targets, so a plan is
    // not shown to the other seat.
    if (isMyTurn !== true) {
      clearSelection();
      return;
    }
    // The stored `targets` are the squares the game allows from the selection, so
    // the second click lands on one of those.
    if (selected !== null && targets.includes(square)) {
      // The bytes are the game crate's, so sending one back is an ordinary
      // `GameInput` (PRO-12).
      const chosen = hintActions(selected, square)[0];
      if (chosen) onAction(chosen);
      clearSelection();
      return;
    }
    if (selected === square) {
      clearSelection();
      return;
    }
    const occupant = piecesOf().find((piece) => piece.square === square);
    // An empty square, or a piece the opponent owns, is not a selection this
    // player may make: clicking it clears the highlight instead.
    if (!occupant || (mySeat !== null && occupant.seat !== mySeat)) {
      clearSelection();
      return;
    }
    selected = square;
    targets = Array.from(hintTargets(square)).map(Number);
  }

  // The accept button takes focus when the dialog opens, so a keyboard player
  // lands on the answer instead of the board behind it.
  // Only the accepting button takes focus, so Enter answers yes and the
  // declining button stays a deliberate click (UIX-4).
  function focusOnMount(node: HTMLElement, accept: boolean): void {
    if (accept) node.focus();
  }

  function clearSelection(): void {
    selected = null;
    targets = [];
  }

  // A new round starts with a clean board, and a highlight left over from the
  // previous turn is dropped: only the side to move may select (UIX-4).
  $effect(() => {
    void roundIndex;
    arrows = [];
    circles = [];
    dragFrom = null;
    dragTo = null;
    clearSelection();
  });
  $effect(() => {
    if (isMyTurn !== true) clearSelection();
  });

  // The squares move or resize without a new round (window resize, a longer
  // name in the strip), so the overlay recomputes from the live DOM.
  $effect(() => {
    const host = boardWrap;
    if (host === null) return;
    const observer = new ResizeObserver(() => (sizeKey += 1));
    observer.observe(host);
    return () => observer.disconnect();
  });

  // The slot is the room the board may use, so re-fit when the slot or the
  // board changes size, and when a new game swaps the board component in.
  $effect(() => {
    const slot = boardSlot;
    const host = boardWrap;
    void gameKey;
    if (slot === null || host === null) return;
    const observer = new ResizeObserver(() => fitBoard());
    observer.observe(slot);
    observer.observe(host);
    const raf = requestAnimationFrame(() => fitBoard());
    return () => {
      observer.disconnect();
      cancelAnimationFrame(raf);
    };
  });

  // A board keeps its own maximum width, so the clock bars match the rendered
  // board instead of the room it was allowed to use.
  $effect(() => {
    const host = boardWrap;
    void sizeKey;
    void gameKey;
    if (host === null) {
      barWidth = null;
      return;
    }
    const frame = host.querySelector<HTMLElement>(".frame");
    if (frame === null) return;
    const next = Math.round(frame.getBoundingClientRect().width);
    if (next > 1 && (barWidth === null || Math.abs(next - barWidth) > 1)) {
      barWidth = next;
    }
  });

  function squareAt(clientX: number, clientY: number): number | null {
    const host = boardWrap;
    if (host === null) return null;
    const hit = document.elementFromPoint(clientX, clientY);
    if (!(hit instanceof Element)) return null;
    const cell = hit.closest<HTMLElement>('[data-square]');
    if (cell === null || !host.contains(cell)) return null;
    const square = Number(cell.dataset.square);
    return Number.isInteger(square) ? square : null;
  }

  function squareCenter(square: number): { x: number; y: number; size: number } | null {
    const host = boardWrap;
    if (host === null) return null;
    const cell = host.querySelector<HTMLElement>(`[data-square="${square}"]`);
    if (cell === null) return null;
    const box = cell.getBoundingClientRect();
    const marks = host.querySelector<SVGElement>(".annotations");
    const origin = (marks ?? host).getBoundingClientRect();
    return {
      x: box.left - origin.left + box.width / 2,
      y: box.top - origin.top + box.height / 2,
      size: Math.min(box.width, box.height),
    };
  }

  // The arrow points at the centre of the target square. The marker tip sits
  // 1.4px past the line end (refX 9 of a 10-unit viewBox drawn 14px wide), so
  // the line stops that much short of the centre and the tip lands on it.
  function arrowLine(
    from: number,
    to: number,
  ): { x1: number; y1: number; x2: number; y2: number } | null {
    const a = squareCenter(from);
    const b = squareCenter(to);
    if (a === null || b === null) return null;
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const length = Math.hypot(dx, dy);
    if (length < 1) return null;
    const tip = 1.4;
    return {
      x1: a.x,
      y1: a.y,
      x2: b.x - (dx / length) * tip,
      y2: b.y - (dy / length) * tip,
    };
  }

  const drawnArrows = $derived.by(() => {
    void sizeKey;
    return arrows.flatMap((arrow) => {
      const line = arrowLine(arrow.from, arrow.to);
      return line === null ? [] : [{ ...arrow, ...line }];
    });
  });

  const drawnCircles = $derived.by(() => {
    void sizeKey;
    return circles.flatMap((square) => {
      const centre = squareCenter(square);
      return centre === null
        ? []
        : [{ square, cx: centre.x, cy: centre.y, r: centre.size * 0.4 }];
    });
  });

  const dragLine = $derived.by(() => {
    void sizeKey;
    if (dragFrom === null || dragTo === null || dragFrom === dragTo) return null;
    return arrowLine(dragFrom, dragTo);
  });

  function onBoardContextMenu(event: MouseEvent): void {
    event.preventDefault();
  }

  function onBoardPointerDown(event: PointerEvent): void {
    // A left click is a move or a selection, and it clears the planning marks.
    if (event.button === 0) {
      arrows = [];
      circles = [];
      return;
    }
    if (event.button !== 2) return;
    const square = squareAt(event.clientX, event.clientY);
    if (square === null) return;
    event.preventDefault();
    dragFrom = square;
    dragTo = square;
    boardWrap?.setPointerCapture(event.pointerId);
  }

  function onBoardPointerMove(event: PointerEvent): void {
    if (dragFrom === null) return;
    const square = squareAt(event.clientX, event.clientY);
    if (square !== null) dragTo = square;
  }

  function onBoardPointerUp(event: PointerEvent): void {
    if (dragFrom === null) return;
    const from = dragFrom;
    const to = dragTo ?? from;
    dragFrom = null;
    dragTo = null;
    if (boardWrap?.hasPointerCapture(event.pointerId)) {
      boardWrap.releasePointerCapture(event.pointerId);
    }
    if (from === to) {
      circles = circles.includes(from)
        ? circles.filter((square) => square !== from)
        : [...circles, from];
      return;
    }
    const drawn = arrows.some((arrow) => arrow.from === from && arrow.to === to);
    arrows = drawn
      ? arrows.filter((arrow) => !(arrow.from === from && arrow.to === to))
      : [...arrows, { from, to }];
  }

  function onKey(event: KeyboardEvent): void {
    if (event.key !== 'Escape') return;
    arrows = [];
    circles = [];
    dragFrom = null;
    dragTo = null;
  }

  // T7.4: the round's game id picks the board (GME-1), and a game with no board
  // of its own keeps the placeholder (UIX-9).
  const Board = $derived(round === null ? null : boardFor(round.gameId));

  const boardProps = $derived.by<BoardProps | null>(() =>
    round === null
      ? null
      : {
          round,
          mySeat,
          isMyTurn,
          selected,
          targets,
          pieces: piecesOf(),
          terrain: terrainOf(),
          onSquare: pick,
        },
  );
</script>

<svelte:window onkeydown={onKey} />

<!-- UIX-4: one clock bar, Lichess-style: the player's name on the far side and
     the timer in its own box on the board's edge. It only paints what the
     mirror reports (LAT-8). -->
{#snippet clockBar(seat: number | null, position: "top" | "bottom")}
  <div
    class="clockbar {position}"
    role="group"
    aria-label={position === "top" ? "Opponent clock" : "Your clock"}
  >
    {#if seat !== null && clocks[seat] !== undefined}
      <span class="player" class:me={mySeat === seat}>{seatName(seat)}</span>
      <span
        class="clock"
        class:running={seat === round?.sideToMove}
        class:urgent={clocks[seat] < URGENT_MS}
        class:grace={awayLeft !== null && seat !== mySeat}
        title={awayLeft !== null && seat !== mySeat
          ? `Grace period: ${awayLeft}s left`
          : undefined}
      >
        <span class="time">{formatClock(clocks[seat])}</span>
        <span class="bar" style={`--left: ${clockShare(clocks[seat])}`}></span>
      </span>
    {/if}
  </div>
{/snippet}

<section class="match">
  <div class="strip">
    <span>{roundLabel}</span>
    <span class="muted">
      {#each snapshot?.totals ?? [] as total (total.player)}
        {total.points}p{' '}
      {/each}
    </span>
    <!-- CLK-6, UIX-4: the first-move countdown sits in the strip so it never
         overlaps the board or the footer on a narrow screen. -->
    {#if firstMoveLeft !== null}
      <p class="first-move" role="status" data-testid="first-move-countdown">
        First move — {firstMoveLeft}s left
      </p>
    {/if}
    <button onclick={() => (menuOpen = !menuOpen)}>Menu</button>
  </div>

  {#if controlNotice || awayLeft !== null}
    <div class="banners">
      {#if controlNotice}
        <p class="notice" role="status">{controlNotice}</p>
      {/if}
      <!-- UIX-7: the grace countdown sits above the board so it is always on
           screen while the opponent is away, not below the fold. -->
      {#if awayLeft !== null}
        <p class="grace-banner" role="status">
          Opponent away — grace period: {awayLeft}s left to reconnect
        </p>
      {/if}
    </div>
  {/if}

  <!-- UIX-4: the stage is the board column and the controls rail. -->
  <div class="stage">
    <!-- UIX-4: the slot's countdown, before every round including the first, so
         nobody loses clock time while the board loads (DEC-86). It counts 5 4 3
         2 1 GO! in the middle of the stage like a race start, and lives inside
         the stage so it never leaves the screen. -->
    {#if countdownLeft !== null || goVisible}
      <div class="countdown-overlay" role="status" data-testid="round-countdown">
        <div class="countdown-stack">
          {#if countdownLeft !== null}
            <span class="countdown-round">
              Round {(snapshot?.countdown?.roundIndex ?? 0) + 1}
            </span>
          {/if}
          {#key countdownLeft === null || countdownLeft === 0 ? 'go' : countdownLeft}
            <span class="countdown-digit">
              {countdownLeft === null || countdownLeft === 0 ? 'GO!' : countdownLeft}
            </span>
          {/key}
        </div>
      </div>
    {/if}
    <!-- UIX-4: the board column carries the board with a clock bar on each of
         its edges, the way Lichess puts each player's timer beside their side
         of the board. The controls keep their own rail, so nothing covers a
         square. -->
    <div
      class="board-col"
      style={boardFit === null
        ? undefined
        : `--fit-w: ${boardFit}px; --bar-w: ${barWidth ?? boardFit}px`}
    >
      {#if boardProps && Board}
        {@render clockBar(topSeat, 'top')}
        <div class="board-slot" bind:this={boardSlot}>
          <!-- UIX-9: the marks are drawn in the shell, over the board, from the live
               square positions. They never enter the board props or a game decision. -->
          <div
            class="board-wrap"
            role="group"
            aria-label="Game board"
            bind:this={boardWrap}
            oncontextmenu={onBoardContextMenu}
            onpointerdown={onBoardPointerDown}
            onpointermove={onBoardPointerMove}
            onpointerup={onBoardPointerUp}
            onpointercancel={onBoardPointerUp}
          >
            <Board {...boardProps} />
            <svg
              class="annotations"
              aria-hidden="true"
              style={frameBox === null ? undefined : `width: ${frameBox.w}px; height: ${frameBox.h}px`}
            >
              <defs>
                <!-- markerUnits="userSpaceOnUse" keeps the head 14px whatever the
                     stroke width; the default (strokeWidth) made it 42px and ate the
                     whole line on a one-square arrow. -->
                <marker
                  id="smg-arrow"
                  viewBox="0 0 10 10"
                  refX="9"
                  refY="5"
                  markerUnits="userSpaceOnUse"
                  markerWidth="14"
                  markerHeight="14"
                  orient="auto"
                >
                  <path d="M 0 0 L 10 5 L 0 10 z" fill="#ff6b35" />
                </marker>
                <!-- UIX-9: a placed arrow is drawn slightly larger than the drag
                     preview, so releasing the right button reads as "it landed". -->
                <marker
                  id="smg-arrow-placed"
                  viewBox="0 0 10 10"
                  refX="9"
                  refY="5"
                  markerUnits="userSpaceOnUse"
                  markerWidth="18"
                  markerHeight="18"
                  orient="auto"
                >
                  <path d="M 0 0 L 10 5 L 0 10 z" fill="#ff6b35" />
                </marker>
              </defs>
              {#each drawnArrows as arrow (`${arrow.from}:${arrow.to}`)}
                <line
                  class="placed"
                  x1={arrow.x1}
                  y1={arrow.y1}
                  x2={arrow.x2}
                  y2={arrow.y2}
                  marker-end="url(#smg-arrow-placed)"
                />
              {/each}
              {#if dragLine}
                <line
                  x1={dragLine.x1}
                  y1={dragLine.y1}
                  x2={dragLine.x2}
                  y2={dragLine.y2}
                  marker-end="url(#smg-arrow)"
                />
              {/if}
              {#each drawnCircles as circle (circle.square)}
                <circle cx={circle.cx} cy={circle.cy} r={circle.r} />
              {/each}
            </svg>
          </div>
        </div>
        {@render clockBar(bottomSeat, 'bottom')}
      {:else}
        <div class="board-slot" bind:this={boardSlot}>
          <div class="board-wrap" aria-hidden="true"></div>
        </div>
      {/if}
    </div>

    <aside class="rail right">
      {#if menuOpen}
        <div class="card">
          <h2>Match menu</h2>
          <div class="row">
            <!-- UIX-4: the menu carries resign and offer draw. An incoming offer
                 is answered in the modal below, so accept and decline have no
                 button here (GME-6). -->
            {#each controls().filter(
              (control) => control.kind === 'resign' || control.kind === 'offer_draw',
            ) as control (control.kind)}
              <button
                class:danger={control.kind === 'resign'}
                disabled={control.kind === 'offer_draw' && standingOffer !== undefined}
                onclick={() => onAction(control.action)}
              >{control.kind === 'offer_draw' ? 'Offer draw' : 'Resign'}</button>
            {/each}
          </div>
          <!-- UIX-11, LOB-17: leaving a match forfeits it, so ask first. -->
          {#if leaving}
            <p class="bad" role="alert">Leaving forfeits the match and cannot be undone.</p>
            <div class="row">
              <button class="danger" onclick={onLeave}>Forfeit and leave</button>
              <button onclick={() => (leaving = false)}>Stay</button>
            </div>
          {:else}
            <div class="row" style="margin-top: 0.75rem">
              <button onclick={() => (leaving = true)}>Leave match</button>
            </div>
          {/if}
        </div>
      {/if}

      {#if standingOffer === 'mine'}
        <div class="card offer" role="status">
          <p class="muted">Draw offered — waiting for your opponent to answer.</p>
        </div>
      {/if}

      {#if boardProps && Board}
        <p class="muted annotations-hint">
          Right-drag an arrow · right-click a circle · left-click clears
        </p>
      {/if}

      {#if round?.isParticipant === false}
        <p class="muted">You will rejoin next round.</p>
      {/if}

      {#if snapshot?.phase === 'match_finished'}
        <div class="row">
          <button class="primary" onclick={onBackHome}>Back to home</button>
        </div>
      {/if}
    </aside>
  </div>

  <!-- GME-6: one offer per player, mirrored from the round's rules. An offer from
       the opponent is answered in a modal so it cannot be missed or clicked past. -->
  {#if standingOffer === 'theirs'}
    <div class="overlay">
      <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="draw-offer-title">
        <h2 id="draw-offer-title">Draw offered</h2>
        <p class="muted">Your opponent offers a draw.</p>
        <div class="row">
          {#each controls() as control (control.kind)}
            {#if control.kind === 'accept_draw' || control.kind === 'decline_draw'}
              <button
                class="round"
                class:accept={control.kind === 'accept_draw'}
                class:decline={control.kind === 'decline_draw'}
                aria-label={control.kind === 'accept_draw' ? 'Accept draw' : 'Decline draw'}
                use:focusOnMount={control.kind === 'accept_draw'}
                onclick={() => onAction(control.action)}
              >{control.kind === 'accept_draw' ? '✓' : '✕'}</button>
            {/if}
          {/each}
        </div>
      </div>
    </div>
  {/if}
</section>

<style>
  .strip {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.5rem;
    flex-wrap: nowrap;
    padding: 0.3rem 0.9rem;
    border: 2px solid var(--border);
    border-radius: 20px;
    background: var(--lavender);
    color: var(--ink);
    font-size: 0.9rem;
    font-weight: 700;
  }

  .strip > span:first-child {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .strip > span.muted {
    flex: 0 0 auto;
    white-space: nowrap;
  }

  .strip button {
    flex: 0 0 auto;
  }

  .notice {
    margin: 0.4rem 0 0;
    padding: 0.45rem 0.8rem;
    border: 2px solid var(--border);
    border-radius: 12px;
    background: var(--sky);
    color: var(--ink);
    font-size: 0.9rem;
    font-weight: 700;
  }

  .dialog {
    width: min(100%, 20rem);
    text-align: center;
  }

  .dialog .row {
    justify-content: center;
    gap: 1.5rem;
    margin-top: 1rem;
  }

  .round {
    width: 3.25rem;
    height: 3.25rem;
    padding: 0;
    border-radius: 999px;
    display: grid;
    place-items: center;
    font-size: 1.5rem;
    line-height: 1;
  }

  .accept {
    background: var(--green);
    border-color: var(--green);
    color: var(--on-accent);
  }

  .decline {
    background: var(--red);
    border-color: var(--red);
    color: var(--on-accent);
  }

  /* Rule 9: the playing surface keeps its own artwork; this is only the frame
     that holds it. */
  .board-wrap {
    --frame-pad: 20px;
    position: relative;
    width: var(--fit-w, auto);
    max-width: 100%;
    margin: 0 auto;
    padding: var(--frame-pad);
    border: 2px solid var(--border);
    border-radius: 16px;
    background: var(--cream);
  }

  /* The SVG covers the playing surface, not the wrapper's frame padding. */
  .annotations {
    position: absolute;
    top: var(--frame-pad);
    left: var(--frame-pad);
    z-index: 4;
    pointer-events: none;
  }

  .annotations line,
  .annotations circle {
    fill: none;
    stroke: var(--coral);
    stroke-width: 4;
    stroke-linecap: round;
    opacity: 0.85;
  }

  .annotations circle {
    stroke-width: 4;
  }

  /* UIX-9: the placed arrow is one step heavier than the drag preview. */
  .annotations line.placed {
    stroke-width: 5;
  }

  .grace-banner {
    margin: 0.4rem 0 0;
    padding: 0.45rem 0.8rem;
    border: 2px solid var(--blue);
    border-radius: 12px;
    background: var(--sky);
    color: var(--ink);
    font-size: 0.9rem;
    font-weight: 700;
  }

  /* UIX-4: the round countdown is a race start, 5 4 3 2 1 GO!, fixed to the
     viewport so the digit is centred on every screen size (including mobile,
     where the stage may be empty before the board loads). Warm cream veils the
     screen so the digit reads, and it pops in once a second. */
  .countdown-overlay {
    position: fixed;
    inset: 0;
    z-index: 6;
    display: grid;
    place-items: center;
    background: var(--scrim);
    pointer-events: none;
  }

  /* The digit is the only thing in flow, so 5 4 3 2 1 and GO! sit in exactly
     the same spot; the round label hangs above it without moving it. */
  .countdown-stack {
    position: relative;
    display: grid;
    place-items: center;
  }

  .countdown-round {
    position: absolute;
    bottom: 100%;
    left: 50%;
    translate: -50% 0;
    margin-bottom: 0.5rem;
    font-size: 0.85rem;
    font-weight: 700;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    white-space: nowrap;
    color: var(--slate);
  }

  .countdown-digit {
    font-family: var(--mono);
    font-size: clamp(3rem, 18vmin, 9rem);
    font-weight: 700;
    line-height: 1;
    color: var(--coral);
    font-variant-numeric: tabular-nums;
    animation: count-pop 0.45s ease-out 1;
  }

  /* CLK-6, UIX-4: the first-move countdown, a compact pill in the strip. */
  .first-move {
    flex: 0 0 auto;
    margin: 0;
    padding: 0.2rem 0.55rem;
    border: 2px solid var(--coral);
    border-radius: 20px;
    background: var(--turn-bg);
    color: var(--coral);
    font-family: var(--mono);
    font-size: 0.75rem;
    font-weight: 700;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  .annotations-hint {
    margin: 0.35rem 0 0;
    font-size: 0.8rem;
    color: var(--slate);
  }

  /* UIX-4: the match fills the window. The board takes the centre column with
     a clock bar on each of its edges, and the controls sit in their own rail;
     on a narrow screen that rail overlays the board, so scrolling stays the
     last resort. */
  .match {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 0.5rem;
    min-height: 0;
  }

  .banners {
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }

  /* The board column owns the whole stage and centres its own content, so the
     board sits on the page axis; the controls rail floats at the edge. */
  .stage {
    position: relative;
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
  }

  .board-col {
    display: grid;
    /* An explicit column keeps the clock bars and the board inside the column
       width instead of widening it to their content. */
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto minmax(0, 1fr) auto;
    gap: 0.35rem;
    min-width: 0;
    min-height: 0;
  }

  /* The slot stretches the board's wrapper to the room it has, and the board
     centres itself inside it, so the narrow-screen board keeps full width. */
  .board-slot {
    display: grid;
    align-items: center;
    min-width: 0;
    min-height: 0;
  }

  /* UIX-4: a clock bar reads like the board edge: the name on the far side and
     the timer box on the board's own edge (Lichess). The running seat's box is
     tinted, and red once the time left is short (LAT-8: display only). */
  .clockbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    width: var(--bar-w, 100%);
    max-width: 100%;
    min-width: 0;
    margin: 0 auto;
  }

  .clockbar .player {
    min-width: 0;
    overflow: hidden;
    font-size: 0.85rem;
    font-weight: 700;
    color: var(--slate);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .clockbar .player.me {
    color: var(--ink);
  }

  .clock {
    display: flex;
    flex: 0 0 auto;
    flex-direction: column;
    min-width: 5.5rem;
    overflow: hidden;
    border: 2px solid var(--border);
    border-radius: 12px;
    background: var(--card);
  }

  .clock .time {
    display: block;
    padding: 0.15rem 0.7rem;
    font-family: var(--mono);
    font-weight: 700;
    font-variant-numeric: tabular-nums;
    font-size: 1.8rem;
    line-height: 1.25;
    text-align: right;
    color: var(--slate);
  }

  .clock .bar {
    display: block;
    height: 4px;
    background: var(--coral);
    transform: scaleX(var(--left, 0));
    transform-origin: left;
    transition: transform 0.25s linear;
  }

  /* The bar sits on the board-facing edge of the timer box. */
  .clockbar.bottom .bar {
    order: -1;
  }

  /* The side to move gets the turn indicator: warm cream box, coral border and
     timer, and a slow breathing pulse. */
  .clock.running {
    background: var(--turn-bg);
    border-color: var(--coral);
    animation: pulse 1.5s ease-in-out infinite;
  }

  .clock.running .time {
    color: var(--coral);
  }

  .clock.urgent {
    background: var(--danger-soft);
    border-color: var(--red);
  }

  .clock.urgent .bar {
    background: var(--red);
  }

  .clock.urgent .time {
    color: var(--red);
  }

  .clock.grace .time {
    color: var(--green);
  }

  @keyframes pulse {
    0%,
    100% {
      transform: scale(1);
    }

    50% {
      transform: scale(1.05);
    }
  }

  /* UIX-4: each countdown digit lands once, like a race light. */
  @keyframes count-pop {
    from {
      transform: scale(1.35);
      opacity: 0.25;
    }

    to {
      transform: scale(1);
      opacity: 1;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .countdown-digit {
      animation: none;
    }
  }

  .rail {
    position: absolute;
    z-index: 5;
    display: flex;
    pointer-events: none;
  }

  .rail.right {
    inset: auto 0.35rem 0.35rem;
    flex-direction: column;
    align-items: flex-end;
    gap: 0.35rem;
  }

  .rail.right > * {
    pointer-events: auto;
  }

  @media (max-width: 59.99rem) {
    /* The overlay rail clears the lower clock bar, so it covers no timer. */
    .rail.right {
      inset: auto 0.35rem 3.4rem;
      max-width: calc(100% - 0.7rem);
    }

    .rail .card {
      max-width: calc(100vw - 1.5rem);
    }

    /* Touch screens have no right-drag, so the desktop hint would only cover
       the board. */
    .rail .annotations-hint {
      display: none;
    }
  }

  @media (max-width: 48rem) {
    .strip {
      gap: 0.35rem;
      padding: 0.25rem 0.65rem;
      border-radius: 14px;
      font-size: 0.82rem;
    }

    .board-wrap {
      --frame-pad: 10px;
      border-radius: 12px;
    }

    .clock .time {
      min-width: 4.8rem;
      padding: 0.1rem 0.5rem;
      font-size: 1.4rem;
    }

    .countdown-digit {
      font-size: clamp(3.5rem, 24vmin, 8rem);
    }
  }

  /* Short landscape phones: fitting every bar above the fold left a board
     too small to tap, so the page scrolls and the board keeps a usable size. */
  @media (max-height: 34rem) and (max-width: 59.99rem) {
    .match,
    .stage {
      flex: none;
    }

    .stage {
      min-height: auto;
    }

    .board-col {
      grid-template-rows: auto auto auto;
    }

    .board-slot {
      min-height: auto;
    }
  }
  /* Wide: the clock bars and the board fill the left column and the controls
     keep the right one, so the match fits without scrolling. */
  @media (min-width: 60rem) {
    .match {
      flex: 1;
      min-height: 0;
    }

    .stage {
      flex: 1;
      min-height: 0;
    }

    /* The rail keeps the 14rem column width it used to own, so the board's
       reserved margin is the space it actually needs. */
    .rail.right {
      inset: 0 0.35rem auto auto;
      width: 14rem;
      align-items: flex-end;
    }

  }
</style>
