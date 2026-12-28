# English Draughts (Checkers) — Rules Specification

**Document:** `ENGLISH_DRAUGHTS_RULES.md`  
**Rule profile:** English / American draughts (short kings)  
**Status:** Proposed revised rules specification for human review (T5.1).  
**Intended authority:** World Checkers/Draughts Federation (WCDF), *Rules of Draughts (Checkers)*.  
**Scope:** Gameplay rules, canonical board representation, draw adjudication, product-specific online behaviour, and conformance testing.

> This document defines the proposed English-draughts rules profile for the project. It is not a claim that the project currently implements these rules, and it does not modify `spec/SPEC.md`. After human approval, merge the relevant sections into `spec/SPEC.md` and update the project plan and tests.

---

## 1. Rules authority and terminology

### 1.1 Selected ruleset

The game is **English draughts**, also commonly called **American checkers**. It is not International draughts, Russian draughts, Brazilian draughts, or another variant.

The gameplay profile follows the WCDF rules for the 8×8 board and short kings:

- Men move and capture diagonally forward only.
- Kings move and capture diagonally in either direction, one square at a time.
- Captures are compulsory.
- When several captures are available, a player may choose any legal capture; the longest capture is not compulsory.
- A multiple capture must be completed by the same moving piece.
- A man reaching its king-row during a capture is crowned, but its turn ends immediately.
- A player who has no legal move loses.
- WCDF recognises draws by agreement, threefold repetition claim, and a 40-move-per-player no-progress claim.

### 1.2 Source status

The primary source used for this specification is the WCDF's published *Rules of Draughts (Checkers)* PDF, hosted on the WCDF website and labelled 2012. A separately hosted page headed “2025 WCDF Rules” reproduces the relevant movement, capture, and result provisions. The available evidence does not establish whether that hosted copy is a formally superseding WCDF edition. The rules below therefore cite the WCDF clauses themselves and avoid claiming that a newer edition has formally replaced the WCDF-hosted PDF.

### 1.3 Terms

- **Board:** The 8×8 checkerboard.
- **Playable square:** One of the 32 dark squares. Pieces never occupy light squares.
- **Man:** An uncrowned piece.
- **King:** A crowned piece.
- **Piece:** Either a man or a king.
- **King-row:** The farthest row in the direction a player's men advance.
- **Jump:** A capture by moving diagonally over one adjacent opposing piece and landing on the vacant square immediately beyond it.
- **Capture sequence / multiple jump:** One turn in which the same piece makes two or more consecutive jumps.
- **Ply:** One completed player's turn.
- **WCDF square number:** The standard playable-square notation from 1 through 32.
- **Internal square index:** The project's zero-based index from 0 through 31, if this mapping is adopted.

### 1.4 Canonical piece colours

WCDF §1.9 names the official pieces **Red** and **White**, and §1.13 makes Red the first mover. The project's canonical internal identities should be `red` and `white`; a UI may use other display labels only if the mapping is fixed and documented.

Red moves first. Older draughts literature calls the first mover Black; that is historical usage only and does not make Black the standard's first mover.

---

## 2. Board, orientation, and initial position

### 2.1 Board geometry

- The board has 8 rows and 8 columns, for 64 squares total.
- The 32 dark squares are playable.
- The 32 light squares are never occupied and are never valid move destinations.
- The board is placed so that each player has a dark square at their near-left corner.
- Each player begins with 12 pieces.

### 2.2 Canonical orientation

For the project's internal representation, use one stable orientation that does not rotate when the side to move changes:

- `row = 0` is the top row of the displayed board (Red's starting rows).
- `row = 7` is the bottom row (White's starting rows).
- `col = 0` is the leftmost column from the canonical display orientation.
- Rows increase from top to bottom.
- Columns increase from left to right.
- Red men advance by increasing the row.
- White men advance by decreasing the row.

A user-interface board may be visually rotated for a player, but the internal coordinates and action encoding must remain unchanged.

### 2.3 WCDF 1–32 numbering

Use the following standard numbering. A dot (`.`) is a non-playable light square.

```text
        a  b  c  d  e  f  g  h
row 0   1  .  2  .  3  .  4  .
row 1   .  5  .  6  .  7  .  8
row 2   9  . 10  . 11  . 12  .
row 3   . 13  . 14  . 15  . 16
row 4  17  . 18  . 19  . 20  .
row 5   . 21  . 22  . 23  . 24
row 6  25  . 26  . 27  . 28  .
row 7   . 29  . 30  . 31  . 32
```

The row/column labels above are project coordinates; WCDF's official notation is the square number 1–32.

The 32 dark squares are numbered `0..31` row by row, starting with the first mover's back row, and within each row from the first mover's right to left (WCDF 1.4, 1.11). Square 0 is therefore the first mover's double corner and square 31 is the second mover's double corner. WCDF's own numbers run 1..32 over the same order, so `wcdf_number = index + 1`.

For a playable square with zero-based `(row, col)`, the WCDF number is:

```text
wcdf_number = 4 * row + floor(col / 2) + 1
```

This formula is valid only when the square is playable, meaning:

```text
(row + col) % 2 == 0
```

The inverse mapping for a zero-based internal index `i` in `[0, 31]` is:

```text
row = floor(i / 4)
within_row = i % 4
col = 2 * within_row + (row % 2)
wcdf_number = i + 1
```

If the existing implementation uses a different internal layout, do not silently reinterpret its indices. Add an explicit conversion table or conversion functions and preserve the existing wire protocol unless a deliberate migration is approved.

### 2.4 Initial position

At the start of a normal game:

- Red occupies WCDF squares **1–12**.
- WCDF squares **13–20** are empty.
- White occupies WCDF squares **21–32**.
- All 24 pieces are men.
- Red moves first.

Equivalent zero-based internal ranges, when `internal_index = wcdf_number - 1`, are:

- Red: `0..11`.
- Empty: `12..19`.
- White: `20..31`.

The initial board must be represented explicitly in tests. Do not derive the setup from a visual orientation that can vary between clients.

### 2.5 First player and match colours

For a tournament-style match, WCDF selects colours randomly for the first game and alternates colours in subsequent games. A single online game may assign colours randomly or use a product-defined assignment, but Red must be the first player to move under this rules profile.

Balloted openings (for example, a three-move ballot) are a tournament feature, not part of the default starting position. Do not apply an opening ballot unless a separate competition mode explicitly enables it.

---

## 3. Piece movement

### 3.1 General movement

Every ordinary move is diagonal by exactly one playable square into an empty destination.

A piece may not:

- Move onto a light square.
- Move onto an occupied square.
- Move horizontally or vertically.
- Move more than one square during an ordinary (non-capturing) move.

### 3.2 Man movement

A man:

- Moves one square diagonally forward-left or forward-right.
- Cannot move backwards.
- Cannot move sideways or straight forward.
- Cannot move onto an occupied square.

Forward direction is relative to the owning player:

- Red: `row + 1`.
- White: `row - 1`.

### 3.3 King movement

A king moves one square diagonally in any of the four diagonal directions:

- Forward-left.
- Forward-right.
- Backward-left.
- Backward-right.

Kings are **short kings**. They do not slide over multiple empty squares, and they do not capture over a piece from a distance.

### 3.4 No backward captures by men

An uncrowned man can capture only forward. It cannot jump an opposing piece backwards.

A king can capture in all four diagonal directions.

This is a critical English-draughts rule. Do not import the backward-capture rule used by International draughts or other variants.

---

## 4. Capturing

### 4.1 Capture mechanics

A capture is a diagonal jump over exactly one adjacent opposing piece:

1. The opposing piece is on the diagonally adjacent square.
2. The square immediately beyond it, in the same diagonal direction, is vacant.
3. The moving piece lands on that vacant square.
4. The jumped opposing piece is captured.

A man may capture an opposing man or an opposing king, but only in a forward direction.

A king may capture an opposing man or king in any of the four diagonal directions.

A piece may not capture a friendly piece.

### 4.2 Capturing is compulsory

If the player has at least one legal capture anywhere on the board, the player must make a capture. An ordinary move is illegal while any capture is available.

The obligation is global, not limited to the piece the player initially selects. The engine must inspect all of the player's pieces before offering ordinary moves.

### 4.3 No maximum-capture rule

When two or more legal capture sequences are available, the player may choose any one of them.

The player is **not** required to:

- Capture the greatest number of pieces.
- Prefer a king over a man.
- Prefer a sequence with a particular material value.

This is a deliberate distinction from International draughts. Do not filter legal capture sequences to retain only those with the maximum number of captures.

### 4.4 Multiple captures

When a jump creates another immediate legal capture for the same moving piece, that piece must continue jumping.

The following rules apply:

- The same piece must make every jump in the sequence.
- The player cannot stop while that piece has another legal jump, except when a man reaches its king-row (see §5.2).
- The player cannot switch to another piece midway through the sequence.
- The sequence ends only when no further legal jump is available, or when the man reaches its king-row.
- A captured opposing piece cannot be captured a second time during the same sequence. WCDF §1.20 explicitly states that a man can only be jumped once during a multiple-jump sequence.

### 4.5 Removal of captured pieces

For a multiple-jump turn, track each jumped piece as captured and remove all captured pieces from the board when the capturing sequence ends. This follows WCDF §1.19, which specifies removal at the end of the sequence. For a single-jump capture, the sequence ends after that jump, so the captured piece is then removed.

The move generator must model the in-progress sequence consistently: a captured piece must not be captured again, and a landing square must be vacant under the selected WCDF sequence interpretation. Do not partially commit a multiple-jump turn as multiple independent turns.

### 4.6 Completing a capture

A player must complete the full legal capture sequence before the turn changes. The server should validate and commit a complete path atomically, even if the UI animates the individual jumps one by one.

---

## 5. Crowning

### 5.1 Reaching the king-row by an ordinary move

When a man reaches the farthest row in its direction of travel, it becomes a king. That move completes the player's turn.

### 5.2 Reaching the king-row during a capture

If a man reaches the king-row as part of a capturing move:

- It is crowned.
- The capturing turn ends immediately.
- It may not continue capturing as a king during that same turn.
- The opponent's turn begins after the capture sequence is finalized.

Do not allow a man to pass through the king-row and continue jumping. Do not allow it to become a king and then make additional backward or forward jumps in the same turn.

### 5.3 Crown ownership

WCDF notes that traditionally the player whose king-row has been entered crowns the piece. In a digital game, this is an automatic state transition; no separate player action is required.

### 5.4 King state

Crowning changes the piece's type from man to king. The piece remains owned by the same player and occupies the same destination square.

---

## 6. Legal-turn generation and validation

For the current player:

1. Generate all legal captures for every owned piece.
2. If at least one capture exists, expose only legal capture sequences.
3. If no capture exists, generate ordinary one-square diagonal moves.
4. For a capture sequence, continue with the same piece until no further jump exists or the moving man reaches the king-row.
5. Reject any path that violates movement direction, occupancy, ownership, capture priority, or the multiple-jump rules.

### 6.1 Capture path representation

A complete capture path should identify:

- The starting square.
- Each successive landing square, in order.

The captured square at each step can be derived from the previous and landing coordinates. If the project's existing protocol explicitly serializes captured-square indices as well, keep that format consistent and validate it against the move path.

Do not accept an incomplete capture path as a completed turn.

### 6.2 Atomic move application

Validate a submitted turn against the position at the start of that turn. Apply the complete ordinary move or capture sequence as one state transition. Intermediate UI animation states must not be treated as independently committed game positions for repetition, clocks, turn ownership, or draw counters.

### 6.3 Illegal actions

The game engine must reject an illegal action without changing the authoritative board state. Tournament rules contain warning, recall, and forfeiture procedures for over-the-board illegal moves; an online implementation may use deterministic validation and rejection rather than reproducing those referee procedures.

---

## 7. Game termination

### 7.1 Win by immobilisation or elimination

A player wins when the opponent has no legal move on their turn.

This includes either situation:

- The opponent has no pieces remaining.
- The opponent still has pieces, but every remaining piece is blocked and no legal move or capture exists.

Do not treat immobilisation as a draw. Under the WCDF rules, the player able to make the last move wins.

### 7.2 Resignation

A player may resign. The opponent wins immediately.

### 7.3 Forfeit and time control

A player who forfeits loses. In a clock-controlled game, a player who fails to reach the required time control loses, subject to the applicable competition rules.

### 7.4 Draw by agreement

A game is drawn when both players agree to a draw (WCDF 1.32; §8.1, GME-6).

### 7.5 Draw by repetition claim

WCDF §1.32.1 permits a player to claim a draw when the player's proposed next move would create the same position for the third time during the game.

For position comparison, the implementation should include at least:

- The owner of every occupied square.
- Whether each piece is a man or king.
- The side to move.

A position with the same piece placement but a different side to move is not the same game position for this purpose.

WCDF grants this draw on the referee's ruling. v1 has no referee, so the server grants it automatically as soon as the conditions hold for the player to move, with no claim action. That automatic grant is this profile's only departure from the standard's claim procedure; it is the platform's encoding of the claim, not a draw the standard grants by itself.

### 7.6 Draw by no-progress claim

WCDF §1.32.2 permits a draw claim when, over each player's own previous 40 moves, both of the following hold together:

1. No uncrowned man was advanced towards the king-row.
2. No piece was captured.

Both halves must hold together: the claim exists only if neither player advanced an uncrowned man and no piece was captured anywhere in that window.

A practical online equivalent is to track consecutive completed plies since the last qualifying progress event:

- Reset the counter when any piece is captured.
- Reset the counter when an uncrowned man advances.
- Do not reset the counter for a king move alone.
- The conditions hold for the player to move after 80 consecutive completed plies without a capture or uncrowned-man advance (40 moves by each player).

This counter is an implementation of the two-player 40-move window, not a separate 40-move-per-side move counter. The draw is granted automatically on the same terms as §7.5.

### 7.7 No other automatic draw rules

The core profile does not introduce:

- A 50-move draw.
- A 60-move draw.
- A generic no-capture draw with a different threshold.
- A material-count or remaining-piece-value adjudication.
- A round-deadline material tiebreak.

Such rules may exist in a separately named product mode, but must not be presented as WCDF English-draughts rules.

Apart from the two claims in §7.5 and §7.6, there is no other automatic draw (WCDF 1.32; SPEC CHK-2).

---

## 8. Online product behaviour (not board-game rules)

This section defines optional product behaviour. It must remain clearly separated from the traditional gameplay rules above.

### 8.1 Draw offers

The online product may represent a draw offer as a protocol action. It should define:

- Whether a player may offer only after completing a move.
- Whether one offer may be outstanding at a time.
- Whether the offer expires after the opponent moves.
- How an offer is accepted or declined.
- Whether repeated offers are rate-limited or restricted until the position changes.

WCDF treats draw offers as part of match conduct and discourages unreasonable or repeated offers. A simplified server state machine is acceptable, but it is product policy rather than a change to move legality.

### 8.2 Resignation and offer actions

Resignation and draw-offer actions are not board moves. They must not alter the board, piece counts, or move-generation state.

The existing product protocol's action discriminators and payload bytes should be retained unless a separately approved protocol change is made. This document does not invent or replace those byte values.

### 8.3 Clocks and match deadlines

Per-player clocks may be implemented according to the competition format. A player who flags in a clock-controlled game loses under the WCDF result provisions.

A global round deadline, service timeout, disconnect timeout, or server safety deadline is a product policy. It must not be confused with a WCDF material-score adjudication. Do not award a win by adding the remaining ranks or values of pieces unless a separate non-standard mode explicitly defines that rule.

### 8.4 Match colour assignment and opening ballots

For match play, colours may alternate between successive games after the first game's random selection. Balloted openings are optional tournament features and should be implemented separately from the normal initial position.

---

## 9. Capture-sequence upper bound and payload sizing

A separate mathematical analysis published by *Scientific American* establishes that at most **nine opposing pieces** can be captured in one turn under American-checkers movement rules.

Therefore, a maximum capture path visits:

- One starting square.
- Up to nine landing squares.
- Ten square indices total.

This is an implementation bound, not a rule that players should attempt to reach. It must not be confused with the no-maximum-capture rule: the nine-piece value is the largest physically possible sequence, not a requirement to choose the longest available sequence.

If (and only if) the product wire format uses one byte for an action discriminator, one byte for a count, and one byte for each visited square, ten square indices would result in a 12-byte maximum payload. Confirm the actual protocol layout before hard-coding this size. If the format uses a different count representation or includes captured-square indices, derive its bound from that format instead.

---

## 10. Reference perft data

The following starting-position perft values are published by Aart Bik for English checkers. Perft counts move paths (tree leaves) to a given depth; it is useful for validating move generation.

| Depth | Expected leaves | Depth | Expected leaves |
|---:|---:|---:|---:|
| 1 | 7 | 7 | 179,740 |
| 2 | 49 | 8 | 845,931 |
| 3 | 302 | 9 | 3,963,680 |
| 4 | 1,469 | 10 | 18,391,564 |
| 5 | 7,361 | 11 | 85,242,128 |
| 6 | 36,768 | 12 | 388,623,673 |

### 10.1 Perft convention

Aart Bik's generator does not eliminate duplicate capture routes. Different legal orders of capturing the same set of pieces are counted as different move paths. The source notes that such duplicate capture routes begin to occur at depth 12 and above.

Therefore:

- Match this path-counting convention before comparing depth-12 or deeper results.
- Do not deduplicate transpositions or equivalent resulting positions in a perft traversal unless the reference is adjusted accordingly.
- Perft validates move generation and path enumeration; it does not validate draw claims, resignation, clock behaviour, or every terminal-state rule.

### 10.2 Perft implementation requirements

- Depth 0 returns one leaf.
- At each depth, enumerate every legal complete turn, including every allowed multiple-capture path.
- Do not treat each individual jump in a multiple capture as a separate ply.
- Do not impose maximum-capture filtering.
- Use the same duplicate-route convention as the reference when comparing published values.

---

## 11. Required conformance tests

The implementation should include hand-authored positions with expected legal moves and outcomes. Perft alone is insufficient.

### 11.1 Board and setup

- Board has exactly 32 playable squares.
- All 32 internal indices map bijectively to WCDF squares 1–32.
- Red starts on 1–12; White starts on 21–32.
- Squares 13–20 start empty.
- Red moves first.
- All starting pieces are men.

### 11.2 Ordinary movement

- Red man can move one diagonal square towards increasing rows.
- White man can move one diagonal square towards decreasing rows.
- A man cannot move backwards.
- A man cannot move onto an occupied square or a light square.
- A king can move one diagonal square in any of four directions.
- A king cannot slide multiple squares.

### 11.3 Captures

- A man can capture an opposing man forward.
- A man can capture an opposing king forward.
- A man cannot capture in either backward direction.
- A king can capture an opposing man in all four diagonal directions.
- A king can capture an opposing king in all four diagonal directions.
- A capture must land on the immediately adjacent square beyond the target.
- A capture is illegal when its landing square is occupied or off-board.
- A player must capture if any owned piece has a legal capture.
- An ordinary move is unavailable while any capture exists.

### 11.4 Choice among captures

- When two different capture sequences exist, the player may choose either.
- A shorter legal capture sequence remains legal when another sequence captures more pieces.
- The engine must not impose a maximum-capture rule.

### 11.5 Multiple captures

- The same moving piece makes the complete sequence.
- A sequence continues while another legal jump is available to that piece.
- The player cannot stop early.
- The player cannot switch to another piece mid-sequence.
- A captured piece cannot be captured a second time in the same sequence.
- Captured pieces are removed when the sequence completes.
- The opponent does not receive a turn between jumps.
- An incomplete path is rejected without changing the authoritative state.

### 11.6 Crowning

- An ordinary move to the king-row crowns the man and ends the turn.
- A capture landing on the king-row crowns the man and ends the turn immediately.
- A man reaching the king-row during a capture cannot continue jumping as a king.
- The opponent moves next after the completed capture is finalized.

### 11.7 Game outcomes

- A player with no pieces loses.
- A player with pieces but no legal move loses.
- Resignation awards the game to the opponent.
- A valid draw agreement ends the game as a draw.
- Repetition draw conditions are granted automatically when a legal next move would make a position occur for the third time (WCDF 1.32.1; CHK-2).
- No-progress draw conditions are granted automatically once both players' previous 40 moves satisfy the WCDF conditions (WCDF 1.32.2; CHK-2).
- King-only movement does not reset the no-progress counter.
- A capture or an uncrowned-man advance resets the no-progress counter.

### 11.8 Protocol and state integrity

- Side-to-move changes only after a complete turn.
- Draw offers and resignation do not mutate board state.
- A rejected move does not partially mutate the board.
- Repetition keys include the side to move and piece types.
- Multiple-jump intermediate animations do not create separate history positions.
- Serialization and deserialization preserve the exact board orientation and piece ownership.

### 11.9 Reference perft

Verify the initial position against the depth 1–12 table in §10. Record the move-path convention used by the implementation. If the engine intentionally deduplicates equivalent capture routes, document why direct comparison at depth 12 and later is not expected to match.

---

## 12. Decisions to approve before implementation

The following decisions should be explicitly approved during T5.1:

1. **Settled (T5.1):** the canonical colour names are `red` and `white`, with Red the first mover (WCDF 1.9, 1.13; SPEC CHK-3).
2. **Settled (T5.1):** the WCDF orientation is adopted, with the 32 dark squares numbered `0..31` row by row from the first mover's back row and, within each row, from the first mover's right to left, so `index = wcdf_number - 1` and 0 is the first mover's double corner (WCDF 1.4, 1.11; SPEC CHK-3; §2.3).
3. **Settled (T5.1):** both draw claims are granted automatically by the server as soon as the conditions hold for the player to move; there is no claim action (SPEC CHK-2).
4. **Settled (T5.1):** the no-progress draw is granted automatically after 80 consecutive no-progress plies (40 moves by each player) (SPEC CHK-2).
5. Decide the exact online draw-offer lifecycle; keep it separate from board move legality.
6. Confirm the existing wire payload layout before applying the conditional 12-byte maximum from §9.
7. Decide whether match-level opening ballots and colour alternation are in scope for v1.

No implementation should silently change an existing action encoding or coordinate mapping as a side effect of adopting these gameplay rules.

---

## 13. Source references

1. **World Checkers/Draughts Federation (WCDF), *Rules of Draughts (Checkers)* (WCDF-hosted PDF, labelled 2012).** Primary source for board setup, numbering, movement, capturing, crowning, wins, draws, and clocks.  
   <https://wcdf.net/rules/rules_of_checkers_english.pdf>
   - §§1.1–1.13: board, numbering, setup, colours, and order of play.
   - §§1.14–1.21: ordinary moves, captures, compulsory capture, multiple jumps, and kings.
   - §§1.25–1.32: illegal moves, wins, resignation, time-control loss, and draws.
   - §2: clock rules.
   - §§3–4: game recording and player conduct.

2. **North Carolina Checkers Association, page headed “2025 WCDF Rules: WCDF Checker – Draughts – English Rules”.** A separately hosted reproduction of the WCDF rules text; useful for cross-checking the clauses, but not treated here as proof of a formal WCDF edition history.  
   <https://nccheckers.org/NCCA/WCDF%20Checker%20-%20Draughts%20-%20English%20Rules.htm>

3. **Aart Bik, “Checkers” / perft reference page.** Source of the starting-position move-path counts and the note that duplicate capture routes are not eliminated.  
   <https://www.aartbik.com/MISC/checkers.html>

4. **Martin Fierz, “Perft for Checkers” (2009).** Independent publication of the initial-position perft values through depth 12.  
   <https://checker-board.blogspot.com/2009/02/perft-for-checkers.html>

5. **Jack Murtagh, *Scientific American*, “What is the longest sequence of captures in checkers?”** Mathematical analysis showing a maximum of nine pieces captured in one turn under American-checkers rules. This supports only the derived path/payload bound in §9; it is not a WCDF gameplay rule.  
   <https://www.scientificamerican.com/article/math-puzzle-capture-checkers/>

---

## 14. Change summary from the T5.0 rule brief

The revised profile makes the following corrections and additions:

- Corrects the incorrect statement that men may capture backwards: men capture forward only; kings capture in either direction.
- Explicitly states that men may capture opposing kings.
- Defines the 8×8 orientation, official 1–32 playable-square numbering, and initial position.
- Defines the no-maximum-capture rule explicitly.
- Specifies same-piece multiple captures, one-time capture of an opponent piece per sequence, and completion of the entire sequence.
- Clarifies delayed removal of captured pieces for a multiple-jump sequence.
- Specifies that crowning during a capture ends the turn immediately.
- Defines repetition and no-progress draws as WCDF claim procedures, while identifying automatic server adjudication as a product simplification.
- Separates draw offers, clocks, timeouts, serialization, and deadlines from traditional board-game rules.
- Retains the perft reference values and their duplicate-route counting convention.
- Adds a conformance-test checklist for implementation review.

**Audit status:** Documentation draft only. No game implementation, project `SPEC.md`, `PLAN.md`, `TASK.md`, tests, fuzzing, formal verification, or benchmarks were modified or run.

---

## Discrepancies vs SPEC §22.4

There are **no open discrepancies** between this brief and the amended `spec/SPEC.md` §22.4 (CHK-1 to CHK-5). The deltas that remain against WCDF are deliberate platform decisions and are recorded below.

| clause | what this brief says | status |
|---|---|---|
| CHK-1 | §3 and §4: men move and capture diagonally forward only, kings are short kings and move and capture one square diagonally in any direction, capture is compulsory, any capture may be chosen (no maximum-capture rule), one piece completes the whole sequence, each jumped piece is jumped once, and captured pieces leave the board when the sequence ends. §5: reaching the king-row crowns the man and ends the turn, including during a capture. §7.1: a player with no legal move loses. (WCDF 1.15, 1.16, 1.17, 1.19, 1.20, 1.30) | Aligned |
| CHK-2 | §7.4 to §7.6: agreement; a repetition claim when the player's next move would make the same position occur for the third time (1.32.1); a no-progress claim when, over each player's own previous 40 moves, no uncrowned man was advanced towards the king-row and no piece was captured, both halves together (1.32.2); §7.7 adds no other automatic draw. WCDF 1.32 grants both claims on the referee's ruling; the server grants them automatically as soon as the conditions hold for the player to move, which is the profile's only departure from the standard's claim procedure. Draw by agreement is delivered as the shared offer/accept/decline action set of GME-6. | Aligned, with the automatic grant and the platform draw-agreement mechanism recorded as deltas |
| CHK-3 | §2.3: the 32 dark squares are numbered `0..31` row by row from the first mover's back row and, within each row, from the first mover's right to left, so 0 is the first mover's double corner and 31 is the second mover's double corner (WCDF 1.4, 1.11); WCDF's own numbers are 1..32 in that same order. §2.4 gives the initial position on those indices. §1.4 and §2.5 fix the canonical colours as `red` and `white`, with Red the first mover (WCDF 1.9, 1.13). | Aligned |
| CHK-4 | §7.2 resignation; §7.4 and §8.1 draw by agreement as protocol actions that never mutate board state (GME-6); §8.2 keeps the existing action discriminators. | Aligned |
| CHK-5 | §8.3: a hard cap is a product safety deadline, not a WCDF result; the game's own hard-cap rule is a draw (GME-9). | Aligned, with the hard cap recorded as a platform rule |

Residual deltas from WCDF, none of them open against §22.4:

1. **Automatic grant instead of a referee's ruling.** WCDF 1.32.1 and 1.32.2 grant the two draws on the referee's ruling; v1's server grants them automatically as soon as the conditions hold for the player to move (CHK-2, §7.5, §7.6).
2. **Draw by agreement is a platform device.** WCDF 1.32 states the agreement itself, but the offer/accept/decline action lifecycle that delivers it is a shared product mechanism for all five games (GME-6, §7.4, §8.1).
3. **The hard cap is a platform rule.** A game unfinished at the round deadline is a draw under the game's own hard-cap rule; this is a safety net and not a WCDF draw (CHK-5, GME-9, §8.3).
