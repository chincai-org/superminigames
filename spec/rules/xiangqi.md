# Xiangqi (象棋 / Chinese Chess) — Complete Rules Specification

**Specification:** XQ v1.0  
**Status:** Proposed rules specification for human approval  
**Primary rules reference:** Chinese Xiangqi Association (CXA), *象棋竞赛规则 (2020版)*, 2020 edition (2020-6): the game's home federation, and the ruleset engines implement.  
**Secondary reference:** World Xiangqi Federation (WXF), *World Xiangqi Rules* (2018) — secondary only, and not page-verified (section 32.1).

---

# 1. Purpose and scope

This document defines the gameplay rules, board representation, movement rules, legal-move requirements, repetition handling, draw conditions, and platform-specific behaviour for Xiangqi.

The objective is to implement a recognizable and consistent Xiangqi ruleset based on established international rules while keeping the implementation deterministic and suitable for online play.

This specification distinguishes between:

1. Traditional Xiangqi gameplay.
2. Tournament-specific adjudication.
3. Product-specific online-game rules.
4. Internal coordinate and serialization conventions.

The selected product profile uses the CXA *象棋竞赛规则* 2020 (2020-6) as its primary reference. WXF *World Xiangqi Rules* (2018) is a secondary cross-check only, and its text was not page-verified (section 32.1).

The product intentionally simplifies some tournament adjudication rules, particularly perpetual chase.

## 1.1 Normative terminology

The following terms are used throughout this document:

- **MUST:** Required for a conforming implementation.
- **MUST NOT:** Prohibited.
- **SHOULD:** Recommended unless a documented reason exists otherwise.
- **MAY:** Optional.

## 1.2 Selected rules profile

| Area | Selected rule |
|---|---|
| Primary reference | CXA *象棋竞赛规则* 2020 (2020-6) |
| Secondary reference | WXF *World Xiangqi Rules* 2018 (not page-verified; section 32.1) |
| Board | 9 files × 10 ranks |
| Intersections | 90 |
| Pieces | 16 per player |
| First player | Red |
| General | Restricted to palace |
| Advisor | Restricted to palace |
| Elephant | Cannot cross river |
| Horse | Horse-leg blocking |
| Chariot | Orthogonal sliding |
| Cannon | Sliding movement and screen capture |
| Soldier | Forward movement; sideways after crossing |
| General facing | Prohibited |
| Self-check | Loss if a move is committed |
| Checkmate | Loss |
| Stalemate | Loss (困毙; CXA 4.1.2) |
| Repetition | Threefold (循环反复三次; CXA 4.2.3) |
| Perpetual check | The unilateral perpetual checker loses at the third occurrence (CXA 4.1.4, 24.1) |
| Mutual perpetual check | Draw (CXA 4.2.3, 24.2) |
| Perpetual chase | Not adjudicated in v1 (DEC-47); a cycle that is not a unilateral perpetual check is a draw |
| No-capture draw | 60 rounds = 120 consecutive plies (自然限着; CXA 4.2.4) |
| Dead-position draw | Not implemented |
| Agreement draw | Supported |
| Resignation | Supported |
| Hard deadline | Platform draw |
| Material scoring | Not used |

## 1.3 Deliberate product deviations

The following are deliberate product decisions:

- Threefold repetition is automatically adjudicated instead of requiring a tournament arbiter.
- Continuous-check repetition uses a deterministic product rule.
- Mutual continuous checking results in a draw.
- Full perpetual-chase classification is not implemented.
- Repetition patterns not classified as unilateral perpetual check result in a draw.
- The no-capture threshold is automatically enforced after 120 consecutive plies (60 rounds).
- No-capture claims and false-claim penalties are not implemented.
- Agreement draws are permitted without the early-game offer restriction used by CXA.
- Dead-position adjudication is excluded.
- The platform hard deadline is not a traditional Xiangqi rule.

The product MUST NOT describe these simplifications as a complete implementation of every WXF or CXA tournament rule.

---

# 2. Board definition

## 2.1 Board dimensions

Xiangqi is played on a board containing:

- 9 vertical files.
- 10 horizontal ranks.
- 90 intersections.

Unlike chess, pieces are positioned on intersections rather than inside squares.

The board contains:

- A river separating the two sides.
- Two palaces.
- Diagonal palace lines.

## 2.2 Player orientation

There are two players:

| Player | Chinese | Position |
|---|---|---|
| Red | 红方 | Bottom |
| Black | 黑方 | Top |

Red always moves first.

Players alternate turns throughout the game.

The player colours and board orientation MUST remain fixed.

The first player MUST NOT change depending on who connects to a game or which player is assigned seat 0.

## 2.3 Coordinate convention

The internal board representation uses zero-based indexing.

Definitions:

- `file`: 0–8.
- `rank`: 0–9.
- `square_index`: 0–89.

The coordinate system is fixed from Red's perspective:

- File 0 is the leftmost file when viewed from Red's side.
- File 8 is the rightmost file.
- Rank 0 is Black's back rank.
- Rank 9 is Red's back rank.

The internal square index is:

```text
square_index = rank * 9 + file
```

Examples:

```text
rank = 0, file = 0
index = 0

rank = 4, file = 8
index = 44

rank = 9, file = 8
index = 89
```

All coordinates MUST be within their respective bounds.

## 2.4 Traditional file numbering

Traditional Xiangqi file numbering is player-relative.

Red numbers files from its right to its left using Chinese numerals.

Black numbers files from its right to its left using Arabic numerals.

The mapping to internal coordinates is:

| Internal file | Red file number | Black file number |
|---:|---:|---:|
| 0 | 9 | 1 |
| 1 | 8 | 2 |
| 2 | 7 | 3 |
| 3 | 6 | 4 |
| 4 | 5 | 5 |
| 5 | 4 | 6 |
| 6 | 3 | 7 |
| 7 | 2 | 8 |
| 8 | 1 | 9 |

The product MUST NOT reuse player-relative traditional file numbers as absolute internal indices.

## 2.5 Forward direction

| Player | Forward direction |
|---|---|
| Red | Decreasing rank |
| Black | Increasing rank |

Therefore:

```text
Red forward:   rank - 1
Black forward: rank + 1
```

All movement and river-crossing calculations MUST use the piece's owning side.

## 2.6 River

The river lies between ranks 4 and 5.

```text
Black territory: ranks 0–4
River boundary:   between ranks 4 and 5
Red territory:    ranks 5–9
```

The river does not contain separate playable squares.

All 90 intersections are playable, but the river affects Elephant and Soldier movement.

## 2.7 Palaces

Each player has a 3×3 palace.

| Player | Files | Ranks |
|---|---|---|
| Black | 3–5 | 0–2 |
| Red | 3–5 | 7–9 |

Each palace contains two diagonal lines:

- Top-left to bottom-right.
- Top-right to bottom-left.

These diagonal lines are relevant to Advisor movement.

The General and Advisor MUST remain within their own palace.

---

# 3. Initial board arrangement

Each player starts with exactly 16 pieces.

## 3.1 Initial piece inventory

| Piece | Red | Black |
|---|---:|---:|
| General | 1 | 1 |
| Chariot | 2 | 2 |
| Horse | 2 | 2 |
| Cannon | 2 | 2 |
| Advisor | 2 | 2 |
| Elephant | 2 | 2 |
| Soldier | 5 | 5 |
| **Total** | **16** | **16** |

## 3.2 Initial arrangement

The following diagram uses internal file order from 0 to 8.

Uppercase symbols represent Red.

Lowercase symbols represent Black.

| Symbol | Piece |
|---|---|
| R / r | Chariot |
| H / h | Horse |
| E / e | Elephant |
| A / a | Advisor |
| G / g | General |
| C / c | Cannon |
| S / s | Soldier |
| . | Empty |

```text
          FILE
       0 1 2 3 4 5 6 7 8

r0     r h e a g a e h r
r1     . . . . . . . . .
r2     . c . . . . . c .
r3     s . s . s . s . s
r4     . . . . . . . . .
       ===== RIVER =====
r5     . . . . . . . . .
r6     S . S . S . S . S
r7     . C . . . . . C .
r8     . . . . . . . . .
r9     R H E A G A E H R
```

The positions are:

| Rank | Black / Red | Pieces |
|---:|---|---|
| 0 | Black | Chariot, Horse, Elephant, Advisor, General, Advisor, Elephant, Horse, Chariot |
| 2 | Black | Cannons at files 1 and 7 |
| 3 | Black | Soldiers at files 0, 2, 4, 6 and 8 |
| 6 | Red | Soldiers at files 0, 2, 4, 6 and 8 |
| 7 | Red | Cannons at files 1 and 7 |
| 9 | Red | Chariot, Horse, Elephant, Advisor, General, Advisor, Elephant, Horse, Chariot |

All other intersections are empty.

Red moves first.

## 3.3 Standard Xiangqi FEN

The following is a published initial-position FEN used by the community perft reference:

```text
rheakaehr/9/1c5c1/p1p1p1p1p/9/9/P1P1P1P1P/1C5C1/9/RHEAKAEHR w - - 0 1
```

For this notation:

- Lowercase pieces represent Black.
- Uppercase pieces represent Red.
- `r` = Chariot.
- `h` = Horse.
- `e` = Elephant.
- `a` = Advisor.
- `k` = General.
- `c` = Cannon.
- `p` = Soldier.
- `w` indicates the side-to-move field used by this reference's FEN convention.

The product's internal representation MUST have an independently defined mapping, rather than assuming a third-party FEN parser's exact orientation.

---

# 4. General movement rules

A player moves one piece per turn.

A move consists of moving a friendly piece from its source intersection to a destination intersection.

A destination MUST be:

- Empty; or
- Occupied by an opposing piece that can legally be captured.

A piece MUST NOT:

- Move outside the board.
- Move onto a friendly piece.
- Make a movement forbidden by its piece-specific rules.
- Jump over another piece unless its rules explicitly allow it.
- Leave its own General in check.

Xiangqi has no promotion mechanic.

A piece retains its original type throughout the game.

---

# 5. General (帅 / 将)

## 5.1 Movement

The General moves exactly one intersection horizontally or vertically.

It MUST NOT move diagonally.

It MUST remain inside its own palace.

For Red:

```text
file: 3–5
rank: 7–9
```

For Black:

```text
file: 3–5
rank: 0–2
```

## 5.2 General-facing restriction

The two Generals MUST NOT face each other directly along the same file without any intervening piece.

This is commonly known as the flying-General rule.

A move that removes the last intervening piece from an otherwise open file is illegal if it causes the Generals to face one another.

This restriction MUST be checked after every move, not only when moving a General.

It also MUST be included in self-check detection.

## 5.3 General attacks

An opposing General on the same file with no intervening piece threatens the player's General.

This attack is treated as check.

The General MUST NOT move into a position where the opposing General can directly face and attack it.

## 5.4 General capture

Capturing the opposing General is not a normal legal capture.

The game ends through checkmate, stalemate, or the relevant terminal adjudication.

A move that exposes the moving player's General to capture MUST be treated as a self-check violation.

---

# 6. Advisor (仕 / 士)

## 6.1 Movement

An Advisor moves exactly one intersection diagonally.

It may move:

- Forward-left.
- Forward-right.
- Backward-left.
- Backward-right.

It MUST remain inside its own palace.

An Advisor cannot move horizontally or vertically.

An Advisor cannot leave the palace.

---

# 7. Elephant (相 / 象)

## 7.1 Movement

An Elephant moves exactly two intersections diagonally.

It follows the traditional two-step diagonal movement.

## 7.2 Elephant-eye blocking

The intermediate intersection between the Elephant's source and destination is called the Elephant's Eye.

If any piece occupies that intersection, the Elephant cannot complete the movement.

Both friendly and opposing pieces block the Elephant's Eye.

Example:

```text
Source:      (file 2, rank 4)
Eye:         (file 3, rank 3)
Destination: (file 4, rank 2)
```

If the Elephant's Eye is occupied, that move is illegal.

## 7.3 River restriction

An Elephant MUST remain on its own side of the river.

For Red:

```text
Allowed ranks: 5–9
```

For Black:

```text
Allowed ranks: 0–4
```

An Elephant cannot cross the river.

## 7.4 Elephant legal movement conditions

An Elephant move is legal only when:

1. The destination is within the board.
2. The destination is on the Elephant's own side.
3. The movement is exactly two intersections diagonally.
4. The Elephant's Eye is empty.
5. The destination is not occupied by a friendly piece.
6. The resulting position does not leave the player's General in check.

---

# 8. Horse (马 / 馬)

## 8.1 Movement

A Horse moves in an L-shaped pattern.

It moves:

- One intersection horizontally or vertically.
- Then one additional intersection diagonally away from the intermediate position.

Its possible displacement is:

```text
(+2, +1)
(+2, -1)
(-2, +1)
(-2, -1)
(+1, +2)
(+1, -2)
(-1, +2)
(-1, -2)
```

## 8.2 Horse-leg blocking

The first adjacent orthogonal intersection is called the Horse's Leg.

If the Horse's Leg is occupied by any piece, the corresponding movement is blocked.

Both friendly and opposing pieces block the Horse's Leg.

For a movement with a two-rank displacement, the blocking intersection is one rank in that direction.

For a movement with a two-file displacement, the blocking intersection is one file in that direction.

## 8.3 Legal movement conditions

A Horse move is legal only when:

1. The destination is inside the board.
2. The movement follows the L-shaped pattern.
3. The Horse's Leg is empty.
4. The destination is not occupied by a friendly piece.
5. The resulting position does not leave the player's General in check.

---

# 9. Chariot (车 / 俥)

## 9.1 Movement

A Chariot moves any number of intersections:

- Horizontally.
- Vertically.

It cannot move diagonally.

It may move forwards, backwards, left or right.

## 9.2 Blocking

A Chariot MUST NOT pass through an occupied intersection.

Any intervening piece blocks its movement.

This applies to both friendly and opposing pieces.

## 9.3 Capture

A Chariot captures by moving to an intersection occupied by an opposing piece.

The opposing piece is removed from the board.

A Chariot cannot capture a friendly piece.

---

# 10. Cannon (炮 / 砲)

## 10.1 Ordinary movement

A Cannon moves like a Chariot when it is not capturing.

It may travel any number of intersections horizontally or vertically.

It MUST NOT pass through an occupied intersection during ordinary movement.

## 10.2 Cannon capture

A Cannon captures by jumping over exactly one intervening piece.

The intervening piece is called the Cannon screen or Cannon mount.

The screen may belong to either player.

To capture an opposing piece:

1. The Cannon and target must be on the same file or rank.
2. There must be exactly one occupied intersection between the Cannon and target.
3. The target must be an opposing piece.
4. The target must be the first opposing target beyond the screen.

The Cannon lands on the target intersection.

The captured piece is removed.

## 10.3 Cannon cannot capture without a screen

A Cannon cannot capture an opposing piece if there is no intervening screen.

## 10.4 Cannon cannot capture with multiple screens

A Cannon cannot capture an opposing piece if two or more occupied intersections separate it from the target.

There MUST be exactly one screen.

## 10.5 Cannon ordinary movement versus capture

| Action | Required condition |
|---|---|
| Move to an empty intersection | No intervening pieces |
| Capture opposing piece | Exactly one intervening piece |
| Move through a piece | Prohibited |
| Capture friendly piece | Prohibited |

## 10.6 Cannon check

A Cannon can give check against the opposing General if there is exactly one screen between the Cannon and that General along the same rank or file.

The screen may be friendly or opposing.

---

# 11. Soldier (兵 / 卒)

## 11.1 Movement before crossing the river

Before crossing the river, a Soldier may move only one intersection forward.

It cannot:

- Move sideways.
- Move backwards.
- Move diagonally.

## 11.2 Movement after crossing the river

After crossing the river, a Soldier may move one intersection:

- Forward.
- Left.
- Right.

It still cannot move backwards.

## 11.3 River crossing

Red crosses the river when moving from rank 5 into rank 4 or any higher opposing-side rank.

Black crosses the river when moving from rank 4 into rank 5 or any higher opposing-side rank.

Once the Soldier has crossed, it retains the ability to move sideways even if it subsequently moves back into its own half.

In ordinary legal play, Soldiers never move backwards, so crossing is effectively permanent.

## 11.4 Soldier movement table

| Direction | Before crossing | After crossing |
|---|---|---|
| Forward | Allowed | Allowed |
| Left | Prohibited | Allowed |
| Right | Prohibited | Allowed |
| Backward | Prohibited | Prohibited |
| Diagonal | Prohibited | Prohibited |

## 11.5 Soldier capture

A Soldier captures using exactly the same movement rules as ordinary movement.

It captures by moving onto an opposing piece's intersection.

It cannot capture backwards or diagonally.

---

# 12. Capture rules

## 12.1 Basic capture

A player captures an opposing piece by moving one of their pieces to the intersection occupied by that opposing piece.

The captured piece is removed from the board.

## 12.2 Friendly pieces

A player MUST NOT capture their own pieces.

A piece cannot move onto an intersection occupied by another friendly piece.

## 12.3 No captured-piece reserve

Unlike Shogi, Xiangqi has no hand or reserve system.

Captured pieces:

- Are removed from the board.
- Cannot return to the game.
- Cannot be redeployed.
- Cannot change ownership.
- Cannot be promoted.

## 12.4 General exception

The General is not captured through an ordinary legal move.

A player who leaves their General exposed to an opponent's legal capture has committed a self-check violation.

The game ends through the appropriate terminal adjudication rather than continuing with the General removed.

---

# 13. Check

## 13.1 Definition

A General is in check when an opposing piece threatens to capture it on the next move under that piece's movement rules.

Check can be delivered by:

- Chariot.
- Horse.
- Cannon.
- Soldier.
- General through an unobstructed facing file.

An Advisor and an Elephant can never deliver check: an Advisor never leaves its own palace, and an Elephant never crosses the river, so neither can ever reach the opposing General.

The actual attack geometry and blocking rules MUST be considered.

## 13.2 Responding to check

A player whose General is in check MUST make a move that resolves the threat.

A legal response may include:

1. Moving the General to a safe intersection.
2. Capturing the checking piece.
3. Blocking the checking piece's line.
4. Moving a Cannon screen where appropriate.
5. Using another friendly piece to block the attack.

A player cannot ignore an existing check.

## 13.3 Check detection

The engine MUST evaluate attacks after every completed move.

Check detection MUST account for:

- Horse-leg blocking.
- Elephant-eye blocking.
- Chariot obstruction.
- Cannon screen requirements.
- General palace restrictions.
- General-facing restrictions.
- Soldier river-crossing movement.
- Board boundaries.

## 13.4 Multiple checking pieces

If multiple opposing pieces attack the General, a move must resolve every existing threat.

Resolving only one checking piece is insufficient if another check remains.

---

# 14. General safety and self-check

## 14.1 Self-check prohibition

A player MUST NOT make a move that leaves their own General under attack.

This includes:

- Moving a blocking piece and exposing a Chariot line.
- Removing a Cannon screen that was blocking a Cannon attack.
- Moving a piece and exposing an opposing Horse or other attacker.
- Opening an unobstructed file between the two Generals.
- Making a move that fails to resolve an existing check.

## 14.2 Committed self-check

Under the WXF rules, a completed move that commits suicide is a loss for the player making that move.

For the online game:

- The authoritative move validator MUST reject self-checking actions before committing them.
- If an invalid self-checking move is nevertheless committed by the authoritative engine, the player who made it loses.
- An uncommitted invalid request MUST NOT alter the game state.

This preserves the distinction between illegal input and a completed losing move.

## 14.3 Generals facing

A move that leaves the two Generals facing each other on the same unobstructed file is a self-check violation.

This rule MUST be enforced irrespective of which piece moved.

---

# 15. Checkmate and stalemate

## 15.1 Checkmate

Checkmate occurs when:

1. A player's General is in check.
2. The player has no legal move capable of resolving the check.

The player being checkmated loses.

The opponent wins immediately.

## 15.2 Stalemate

Stalemate occurs when a player has no legal move while not necessarily being in check.

Under the selected Xiangqi rules profile, stalemate is a loss.

It is not a draw.

## 15.3 No legal moves

Any player who has no legal move on their turn loses.

This includes:

- Checkmate.
- Stalemate.

The engine MUST NOT implement chess-style stalemate draws.

---

# 16. Repetition

## 16.1 Repetition policy

The product uses threefold repetition, following the CXA primary source: when the same position with the same side to move occurs a third time (循环反复三次, CXA art. 4.2.3), repetition adjudication runs. A fourth occurrence is not required.

If exactly one side gave check on every one of its own moves in the repeating cycle (单方长将), that side loses at the third occurrence (CXA art. 4.1.4 and 24.1: 一方长将立即判负).

If neither side did, or both did, the game is a draw (CXA art. 4.2.3 and 24.2: 不变作和).

This follows the CXA count from XQ-2, not a fourfold count.

## 16.2 Position identity

Two positions are identical if and only if:

1. All 90 intersections contain the same piece types.
2. Every piece belongs to the same player.
3. Both Generals occupy the same intersections.
4. The side to move is identical.

The following are not part of position identity:

- Move timestamps.
- Clock values.
- Draw-offer state.
- Hard-deadline state.
- Historical metadata.
- No-capture counter.
- Network identifiers.

Xiangqi has no captured-piece hand, so no reserve inventory needs to be compared.

## 16.3 Repetition tracking

The initial board position MUST be recorded as its first occurrence.

After every completed legal move:

1. Generate the resulting position key.
2. Compare it with previously recorded keys.
3. Record the new occurrence.
4. If the same position reaches its third occurrence, evaluate perpetual-check conditions.
5. Apply the terminal outcome.

Illegal and rejected moves MUST NOT enter repetition history.

## 16.4 Repetition window

When a position reaches its third occurrence, the product evaluates the move sequence beginning immediately after its first occurrence and ending at the third occurrence.

The engine examines every move made by each player during this interval.

## 16.5 Repetition outcomes

Under the CXA-based product profile, evaluated at the third occurrence of the position:

| Condition | Outcome |
|---|---|
| Exactly one player checked on every one of its own moves in the cycle (单方长将) | That player loses at the third occurrence (CXA 4.1.4, 24.1) |
| Both players checked on every one of their own moves in the cycle | Draw (CXA 4.2.3, 24.2) |
| Neither player checked on every one of its own moves in the cycle | Draw (CXA 4.2.3, 24.2) |
| The cycle is a perpetual chase (长捉) rather than a unilateral perpetual check | Draw under v1 simplification (DEC-47) |

The final case is a deliberate deviation from full tournament Xiangqi adjudication.

## 16.6 Automatic adjudication

The platform automatically terminates the game when the third occurrence is reached.

It does not require a manual claim.

The platform does not ask the players to continue making moves until an arbiter decides the result.

This is a product-specific simplification of tournament procedures.

---

# 17. Perpetual check

## 17.1 Definition

A player continuously checks when every move they make throughout the relevant repetition sequence results in the opposing General being in check.

A single non-checking move breaks the continuous-check condition.

## 17.2 Unilateral perpetual check

If exactly one player gives check on every one of their moves during the repetition window:

- The continuous checker loses.
- The opponent wins.

This implements the CXA perpetual-check loss rule (art. 4.1.4 and 24.1) at the third occurrence, with an automatic platform trigger in place of a referee ruling.

## 17.3 Mutual perpetual check

If both players give check on every one of their moves during the repetition window:

- The game is a draw.

The product does not arbitrarily select one player as the offender.

This is an explicit deterministic platform decision.

## 17.4 Repetition without continuous check

If neither player continuously checks on every move, the repeated position results in a draw.

This includes positions that involve repeated non-checking moves.

## 17.5 Checking moves are legal; the loss comes from the outcome

A checking move that continues a repetition MUST NOT be rejected as an illegal move. It is a legal move under the movement and self-check rules. The CXA rules do not forbid it; they decide the game afterwards.

The order of handling is:

1. The move is validated under ordinary movement and self-check rules.
2. The move is committed and the resulting position is recorded.
3. Repetition is evaluated; an illegal or rejected move never enters repetition history (section 16.3).
4. On the third occurrence, if exactly one side gave check on every one of its own moves in the cycle, that side loses immediately (CXA art. 4.1.4 and 24.1). The platform applies that loss at the third occurrence; there is no rejected move, and no further move is awaited.

Perpetual chase (长捉) is not adjudicated in v1 (DEC-47). A cycle that is not a unilateral perpetual check is a draw.

---

# 18. Perpetual chase

## 18.1 v1 policy

Full Xiangqi perpetual-chase adjudication is not implemented in v1.

This is a deliberate simplification recorded by the project's DEC-47 decision.

## 18.2 Meaning of perpetual chase

Perpetual chase generally involves continuously pursuing or threatening to capture an opposing piece through repeated moves.

Formal Xiangqi rules distinguish between:

- Long check.
- Long kill.
- Long chase.
- Long exchange.
- Different combinations of checks, kills and chases.
- Protected and unprotected pieces.
- Other special repetition patterns.

CXA Articles 24 and 26 contain detailed classifications and exceptions.

## 18.3 Product behaviour

Because the complete chase system is excluded:

- The engine MUST NOT claim to implement full CXA chase adjudication.
- A repeated chase sequence is not automatically a loss for the chaser.
- A repeated position that is not classified as unilateral perpetual check is drawn under the v1 repetition rule.
- Mutual non-checking chase patterns are treated as draws.
- Special long-kill and mixed-pattern penalties are not implemented.

## 18.4 Future extension

A future implementation may add full WXF or CXA chase adjudication.

It MUST be introduced as a separately documented rules profile with:

- Protected-piece detection.
- Unprotected-piece detection.
- Chase classification.
- Long-kill classification.
- Mixed-pattern classification.
- Exchange valuation.
- Special exceptions.
- Reference positions.
- Hand-verified conformance tests.

The engine MUST NOT gradually introduce partial chase rules without specifying their exact scope.

---

# 19. No-capture draw

## 19.1 Selected threshold

The product uses the CXA natural-move-count reference (自然限着, CXA art. 4.2.4):

**60 complete rounds without capture, equivalent to 120 consecutive plies.**

A complete round consists of one completed move by Red and one completed move by Black.

A ply is one completed move by one player.

## 19.2 Counter

The game maintains:

```text
no_capture_plies: u7
```

Initial value:

```text
no_capture_plies = 0
```

After every completed legal move:

- If a piece was captured, reset the counter to zero.
- Otherwise, increment the counter by one.

## 19.3 Draw condition

If:

```text
no_capture_plies >= 120
```

the game is declared a draw.

The threshold is reached after 120 consecutive completed plies without a capture: 60 rounds, where one round is one completed move by Red and one by Black.

A capture on the 120th potential ply resets the counter and prevents the no-capture draw.

## 19.4 Checks do not reset the counter

A checking move that does not capture a piece does not reset the no-capture counter.

Only a capture resets it.

## 19.5 Automatic enforcement

The platform automatically adjudicates the no-capture draw.

CXA art. 4.2.4 makes the 60-round count a claim audited by the referee. v1 has no referee, so the server grants the draw as soon as the 120th consecutive ply without a capture is committed.

## 19.6 Evidence and variation

CXA 2020 art. 4.2.4 sets 自然限着 at 连续60回合, interpreted as 120 plies, and allows tournament-level reduction.

The selected 120-ply threshold follows the CXA base threshold. Engine practice matches it: Pikafish's "60-move rule" is the same 120-ply count.

The WXF natural move count usually quoted as 50 moves by both players (100 plies) rests on secondary summaries only; the WXF English PDF was not retrieved for this brief, so that clause is marked [U] (section 32.1) and is not the selected profile.

---

# 20. Dead-position draws

## 20.1 v1 policy

Automatic dead-position detection is not implemented.

The product does not attempt to determine whether neither player has any realistic possibility of winning based on material or theoretical position.

This is a deliberate simplification.

## 20.2 Distinction from stalemate

A position with no legal move for the player to move is a loss.

It MUST NOT be declared a dead-position draw.

Dead-position detection and stalemate detection are different rules.

## 20.3 Future extension

A future implementation MAY add dead-position adjudication based on an explicitly selected rules profile.

It MUST include hand-verified test positions.

---

# 21. Agreement draws

## 21.1 Draw offers

A player MAY offer a draw.

The opponent may:

- Accept.
- Decline.
- Make another move.

The product permits draw offers at any time.

## 21.2 Acceptance

Only the opponent of the player who made the offer may accept it.

An accepted offer immediately ends the game as a draw.

## 21.3 Decline

A draw offer may be declined.

A declined offer is immediately removed.

## 21.4 Outstanding offers

At most one draw offer may remain outstanding.

An outstanding offer expires when:

- The opponent accepts it.
- The opponent declines it.
- The opponent makes a move.

## 21.5 Tournament etiquette difference

CXA 2020 Article 4.3 generally prohibits draw offers within the first 25 complete rounds, equivalent to 50 plies, subject to its specified exceptions.

The online product does not enforce this restriction.

This is a platform convenience and not a claim of exact tournament-procedure compliance.

---

# 22. Resignation

A player may resign at any time while the game is active.

Resignation immediately awards victory to the opponent.

Resignation MUST:

- End the game.
- Prevent subsequent moves.
- Preserve the final board state.
- Record resignation as the terminal reason.

Resignation does not require the resigning player to be in check.

---

# 23. Hard deadline and clock handling

## 23.1 Platform hard cap

The platform may impose a hard deadline on an unfinished game.

If the deadline expires while the game remains unfinished, the platform declares a draw.

This is an operational safety mechanism, not a traditional Xiangqi rule.

## 23.2 Clock flag precedence

The project's global clock rules take precedence over the hard-cap draw.

If a player's clock flag is committed before the hard deadline adjudication, the flagged player loses.

The hard deadline MUST NOT overwrite an already established clock-loss result.

## 23.3 Hard-cap outcome

If the deadline expires and no terminal result has already been committed:

- Declare a draw.
- Do not compare material.
- Do not count remaining pieces.
- Do not use a material-value tiebreaker.
- Do not apply chase adjudication.
- Do not perform dead-position analysis.

## 23.4 Event ordering

The authoritative server MUST serialize events so concurrent actions cannot produce contradictory results.

A terminal result already committed before the hard deadline remains authoritative.

A clock flag recorded before the deadline takes precedence over the deadline draw.

---

# 24. Action model and serialization

## 24.1 Normal move

A normal movement action identifies:

- Source intersection.
- Destination intersection.

The product's existing example encoding is:

```text
[0, from, to]
```

Where:

- `0` is the normal-move discriminator.
- `from` is the source square index.
- `to` is the destination square index.

Both square indices MUST be within `0..89`.

The source and destination MUST be different.

The encoding is a product protocol decision, not a WXF-defined notation.

## 24.2 Other actions

Resignation, draw offer, draw acceptance and draw decline use these action discriminators (XQ-4, GME-5):

| Action | Payload |
|---|---|
| Resign | `[1]` |
| OfferDraw | `[2]` |
| AcceptDraw | `[3]` |
| DeclineDraw | `[4]` |

These are this game's action bytes, as GME-5 requires each game to define its own encoding. The engine never interprets them beyond routing; a malformed payload is rejected as `InputRejected`.

Draw by agreement is allowed (GME-6). This is a deliberate departure from CXA art. 4.3, which bars a draw offer before 25 rounds.

## 24.3 Validation

Every normal move MUST be validated for:

1. Source occupancy.
2. Piece ownership.
3. Destination bounds.
4. Destination occupancy.
5. Piece-specific movement.
6. Blocking rules.
7. Capture legality.
8. Elephant river restriction.
9. Palace restrictions.
10. Horse-leg blocking.
11. Elephant-eye blocking.
12. Cannon screen requirements.
13. Soldier river-crossing restrictions.
14. General-facing restriction.
15. Self-check.

Invalid actions MUST NOT mutate the board.

## 24.4 Serialization invariants

The protocol MUST define:

- Byte order where applicable.
- Action discriminator values.
- Integer representation.
- Payload length.
- Square-index width.
- Invalid action behaviour.
- Version compatibility.

The server MUST remain the authority for action validation.

---

# 25. Position representation and state invariants

## 25.1 Board representation

The board contains exactly 90 intersections.

Every intersection is either:

- Empty; or
- Occupied by exactly one piece.

An occupied intersection stores:

- Piece type.
- Player ownership.

Xiangqi pieces do not have promotion states.

## 25.2 Piece inventory

The initial inventory is:

```text
16 Red pieces
16 Black pieces
32 pieces total
```

## 25.3 Material conservation

Captured pieces are removed permanently.

Therefore:

```text
pieces_remaining =
    32 - total_captured_pieces
```

The total number of pieces on the board MUST never increase.

## 25.4 Valid position invariants

A valid active position MUST satisfy:

1. Exactly one Red General exists.
2. Exactly one Black General exists.
3. Each piece belongs to exactly one player.
4. No intersection contains multiple pieces.
5. No piece is outside the 90 intersections.
6. Total remaining pieces do not exceed 32.
7. Piece counts by side do not exceed their original inventory.
8. The side to move is either Red or Black.
9. The two Generals do not face each other unobstructed.
10. The previous mover's completed position does not leave their own General in check.

---

# 26. State transitions

A legal move MUST be applied atomically.

The state transition is:

1. Validate that the game is active.
2. Validate that the correct player is moving.
3. Validate the source intersection.
4. Validate piece ownership.
5. Validate destination.
6. Validate piece-specific movement.
7. Validate all blocking conditions.
8. Validate capture rules.
9. Apply the move to a temporary position.
10. Remove any captured opposing piece.
11. Check the moving player's General safety.
12. Commit the new position.
13. Increment or reset the no-capture counter.
14. Switch the side to move.
15. Evaluate checkmate and stalemate.
16. Update repetition history.
17. Evaluate perpetual-check adjudication.
18. Evaluate no-capture draw.
19. Store the terminal result if one exists.

If a validation step fails before commit, the entire state transition MUST be discarded.

The previous position remains unchanged.

---

# 27. Terminal-state definitions

| Condition | Result |
|---|---|
| Red checkmates Black | Red wins |
| Black checkmates Red | Black wins |
| Player has no legal move | Player loses |
| Player commits self-check | Player loses |
| Player commits a move causing Generals to face | Player loses |
| Unilateral continuous check reaches the third occurrence | Checker loses |
| Mutual continuous check reaches the third occurrence | Draw |
| Other third occurrence, including perpetual chase | Draw |
| 120 consecutive plies without capture (60 rounds) | Draw |
| Agreement draw accepted | Draw |
| Player resigns | Opponent wins |
| Platform hard deadline | Draw |
| Clock expires | Flagged player loses |

Once a terminal result is recorded:

- No further moves are accepted.
- No further captures are accepted.
- No further draw offers are accepted.
- The terminal result is immutable.
- The final board position is preserved.

---

# 28. Test and conformance requirements

The project MUST maintain a hand-verified test suite.

Perft alone is insufficient to validate the complete ruleset.

## 28.1 Board tests

- Exactly 90 intersections.
- Correct initial position.
- Correct Red and Black orientation.
- Correct palace boundaries.
- Correct river boundary.
- Correct file numbering.
- Correct coordinate conversion.
- Correct square-index mapping.
- Red moves first.
- Correct initial piece inventory.

## 28.2 General tests

- One-step forward movement.
- One-step backward movement.
- One-step left movement.
- One-step right movement.
- Diagonal movement rejected.
- Movement outside palace rejected.
- Friendly-piece obstruction.
- Enemy-piece capture.
- Facing Generals rejected.
- General cannot move into attack.
- General capture rejected.

## 28.3 Advisor tests

- All four legal diagonal directions.
- Movement within palace.
- Attempt to leave palace.
- Horizontal movement rejected.
- Vertical movement rejected.

## 28.4 Elephant tests

- Four legal diagonal directions where applicable.
- Elephant-eye blocking by friendly piece.
- Elephant-eye blocking by opposing piece.
- Elephant cannot cross river.
- Destination outside own territory rejected.
- Destination occupied by friendly piece rejected.

## 28.5 Horse tests

- All eight movement patterns.
- Each Horse-leg blocking direction.
- Horse blocked by friendly piece.
- Horse blocked by opposing piece.
- Unblocked movement.
- Destination occupied by friendly piece.
- Destination occupied by enemy piece.

## 28.6 Chariot tests

- Horizontal movement.
- Vertical movement.
- Forward movement.
- Backward movement.
- Friendly-piece obstruction.
- Enemy-piece obstruction.
- Capture an opposing piece.
- Attempt to capture a friendly piece.

## 28.7 Cannon tests

- Ordinary movement without screens.
- Capture with exactly one screen.
- Capture with friendly screen.
- Capture with opposing screen.
- Capture with no screen rejected.
- Capture with two screens rejected.
- Movement through an occupied square rejected.
- Capture target must be opposing.
- Cannon check with exactly one screen.
- Cannon attack without screen rejected.
- Cannon attack with multiple screens rejected.

## 28.8 Soldier tests

- Red forward movement before crossing.
- Black forward movement before crossing.
- Horizontal movement before crossing rejected.
- Backward movement rejected.
- Horizontal movement after crossing.
- Forward movement after crossing.
- Red crossing boundary.
- Black crossing boundary.
- Backward movement after crossing rejected.
- Soldier capture follows ordinary movement restrictions.

## 28.9 General-safety tests

- Chariot check.
- Horse check.
- Cannon check.
- Soldier check.
- An Advisor cannot give check: it never leaves its own palace.
- An Elephant cannot give check: it never crosses the river.
- Flying-General check.
- Move resolving check by moving General.
- Move resolving check by capturing attacker.
- Move resolving check by blocking.
- Move resolving Cannon attack by changing screen.
- Move exposing own General rejected.
- Move opening flying-General file rejected.
- Checkmate.
- Stalemate.

## 28.10 Repetition tests

- Position appears twice.
- Position appears three times.
- A fourth occurrence is not required: the third occurrence already adjudicates.
- Same board with different side to move.
- Same board with different piece ownership.
- Same board with different piece placement.
- Initial position counted.
- Illegal moves not recorded.
- Third occurrence without continuous check.
- Unilateral continuous check.
- Mutual continuous check.
- Repetition window boundaries.
- Repetition result takes precedence over no-capture result when both trigger on the same committed move.

## 28.11 No-capture tests

- Counter begins at zero.
- Non-capturing move increments by one.
- Capture resets to zero.
- Capture on the would-be threshold ply prevents the draw.
- Exactly 119 plies does not trigger the draw.
- Exactly 120 plies (60 rounds) triggers the draw.
- Checking moves without captures increment the counter.
- Repetition and no-capture interaction.

## 28.12 Platform-action tests

- Resignation.
- Draw offer.
- Draw acceptance.
- Draw decline.
- Unmatched acceptance.
- Unmatched decline.
- Multiple outstanding offers rejected.
- Offer expiry after opponent move.
- Hard deadline.
- Clock flag precedence.
- Terminal result already committed before deadline.
- Action submitted after termination.

---

# 29. Published reference positions and test suites

## 29.1 Community perft reference

The Chess Programming Wiki publishes Xiangqi perft results for eleven reference positions.

Initial position FEN:

```text
rheakaehr/9/1c5c1/p1p1p1p1p/9/9/P1P1P1P1P/1C5C1/9/RHEAKAEHR w - - 0 1
```

Published initial-position node counts:

| Depth | Expected nodes |
|---:|---:|
| 1 | 44 |
| 2 | 1,920 |
| 3 | 79,666 |
| 4 | 3,290,240 |
| 5 | 133,312,995 |
| 6 | 5,392,831,844 |
| 7 | 217,154,523,878 |

These are community reference values, not federation-issued conformance results.

The source also reports check, capture and checkmate counts.

## 29.2 Perft requirements

Perft MUST:

- Start from the exact reference position.
- Use the same move-legality convention.
- Count legal move paths.
- Avoid repetition adjudication.
- Avoid the no-capture counter.
- Avoid clock and hard-deadline logic.
- Avoid draw-offer logic.
- Avoid platform terminal handling unrelated to legal-move generation.

A perft implementation MUST NOT stop expanding solely because a position would trigger a product-level repetition or no-capture draw.

## 29.3 Additional reference positions

The community perft page contains additional positions useful for testing:

- Complex checking positions.
- Cannon-screen interactions.
- Complicated evasions.
- Horse and Elephant movement.
- Checkmate-related positions.

These SHOULD be incorporated into the project test suite after their notation and expected results have been verified.

## 29.4 CXA reference diagrams

CXA 2020 Chapter 9 contains 50 reference diagrams.

Chapter 8 includes worked repetition and adjudication examples.

These are useful for validating standard movement and understanding tournament adjudication.

However, positions relying on chase classification may not have identical outcomes under this simplified v1 ruleset.

The project MUST label such tests as external-rule comparison cases rather than strict v1 conformance cases.

---

# 30. Implementation architecture

The engine SHOULD separate the following concerns:

1. Board representation.
2. Coordinate conversion.
3. Piece movement generation.
4. Blocking validation.
5. Capture handling.
6. General attack detection.
7. Self-check detection.
8. Checkmate and stalemate detection.
9. Repetition tracking.
10. Perpetual-check adjudication.
11. No-capture counting.
12. Terminal-state adjudication.
13. Online actions.
14. Serialization.

The rules engine MUST be the authoritative source for legal moves.

The client MUST NOT be trusted to determine move legality.

Every submitted move MUST be validated by the authoritative game engine.

State transitions MUST be deterministic.

The same initial position and action sequence MUST always produce the same resulting position and game outcome.

---

# 31. Explicit v1 exclusions

The following are intentionally excluded:

- Full perpetual-chase adjudication.
- Complete long-kill adjudication.
- Protected-piece and unprotected-piece chase classification.
- Every special mixed repetition pattern in CXA Articles 24 and 26.
- Dead-position detection.
- Tournament-specific false-claim penalties.
- Tournament-specific arbiter procedures.
- Referee-audited verification of the 自然限着 claim: the 60-round (120-ply) count itself is implemented, but the server grants it automatically (section 19).
- CXA's early draw-offer restrictions.
- Material-value tiebreaking.
- Material-based hard-deadline scoring.

Future additions MUST use a separately documented rules profile.

They MUST NOT silently alter the v1 rules.

---

# 32. Source references

## 32.1 Secondary reference — WXF (not page-verified)

**World Xiangqi Federation**

*World Xiangqi Rules* (2018).

Provenance: **the WXF 2018 English PDF could not be retrieved in any attempt** made for this brief. Neither the PDF URL nor the WXF introduction page below was fetched or read. Every WXF statement in this document therefore rests on secondary summaries, and every WXF clause reference is marked **[U]** (unverified).

Claimed locations, recorded for a future verification pass:

- PDF (not retrieved): https://www.wxf-xiangqi.org/images/wxf-rules/2018_World_XiangQi_Rules_English2018.pdf
- Introduction page (not retrieved): https://www.wxf-xiangqi.org/index.php?Itemid=291&id=269&lang=en&option=com_content&view=article

Clause references attributed to WXF by secondary sources, all **[U]**:

- Article 1: Board and pieces. [U]
- Article 2: Movement of pieces. [U]
- Article 2.9: Generals cannot face each other. [U]
- Article 2.10: Check and responses. [U]
- Article 2.11: Stalemate. [U]
- Article 3.1: Decisive game. [U]
- Article 3.1.H: Perpetual check and perpetual chase. [U]
- Article 3.2: Drawn game. [U]
- Article 3.2.B: Repeated positions. [U]
- Article 3.2.D: Natural move count (commonly quoted as 50 moves by both players, 100 plies). [U]
- Article 4: General rules for conducting a game. [U]
- Article 4.5: Moves that commit suicide. [U]

No WXF rule is the primary basis for any decision in this document. Where WXF and CXA differ, the CXA rule governs (section 1.2).

## 32.2 Primary reference — CXA 2020 (fetched and read)

**Chinese Xiangqi Association**

*象棋竞赛规则 (2020版)*

Provenance: the CXA 2020 text **was fetched and read** for this brief, and it is the primary basis for every rule decision in this document. The pages below were read through a community mirror; the mirror reproduces the CXA text but its issuing-body provenance was not independently confirmed, so article numbers should be re-checked against a printed copy before any rule is hardened into code.

- Article 1 — Board and pieces:
  https://cnchess.net/rules/ChapterOneSection1.html
- Article 2 — Movement and capture:
  https://cnchess.net/rules/ChapterOneSection2.html
- Article 4 — Win, loss and draw:
  https://cnchess.net/rules/ChapterOneSection4.html
- Article 24 — Terminology:
  https://cnchess.net/rules/ChapterSixSection24.html
- Article 26 — General adjudication rules:
  https://cnchess.net/rules/ChapterSixSection26.html
- Chapter 8 — Repetition rulings:
  https://cnchess.net/rules/ChaptEight.html
- Chapter 9 — Reference diagrams:
  https://cnchess.net/rules/ChaptNine.html

CXA Article 3 was not independently extracted in the earlier audit. Operative self-check and terminal outcomes are supported by CXA Article 4. No WXF text was retrieved, so no WXF clause supports any statement here (section 32.1).

## 32.3 Technical reference — Perft

Chess Programming Wiki:

https://chessprogramming.org/Chinese_Chess_Perft_Results

This is community-maintained technical reference data, not an official federation rules document.

---

# 33. Evidence limitations and rule-profile differences

The selected v1 profile combines the CXA 2020 baseline with explicitly simplified product adjudication, and cites WXF 2018 only as an unverified secondary cross-check (section 32.1).

The following differences MUST remain visible in future documentation:

| Topic | WXF / CXA reference | Product v1 |
|---|---|---|
| Repetition | CXA 循环反复三次: the third occurrence adjudicates; WXF's four-occurrence count is secondary and unverified [U] | Automatic threefold adjudication |
| Continuous check | Formal prohibited-move and adjudication rules | Deterministic continuous-check test |
| Mutual continuous check | Product resolves as draw | Draw |
| Perpetual chase | Detailed classifications and exceptions | Not implemented |
| No-capture count | CXA 自然限着: 连续60回合 = 120 plies; WXF's 50-move count is secondary and unverified [U] | Automatic 120-ply (60-round) draw |
| No-capture procedure | Tournament claim/verification | Automatic |
| Early draw offer | CXA restricts offers in first 25 rounds, subject to exceptions | Unrestricted |
| Dead position | Recognized by CXA and WXF | Not implemented |
| Hard deadline | No equivalent service-deadline rule | Draw |
| Material tiebreak | Not part of this product's selected result model | Not used |

The exact translation and interpretation of repetition cycles MUST NOT be treated as identical across WXF and CXA.

The product defines its own unambiguous position-counting and adjudication procedure.

The v1 engine MUST be tested against that procedure rather than assuming that every tournament adjudication example produces the same outcome.

---

## Discrepancies vs SPEC §22.5

This section compares this brief with the amended `spec/SPEC.md` §22.5 (XQ-1 to XQ-5). After the §22.5 amendment there are **NO open discrepancies**: every clause below agrees, and the deltas that remain are deliberate product simplifications, not conflicts.

| SPEC clause | What this brief says | Status |
|---|---|---|
| XQ-1 | Standard xiangqi on 9 files by 10 ranks; the full piece set with horse-leg, elephant-eye, one-screen cannon capture and river-crossing soldiers; generals and advisors confined to the palace; generals may never face; checkmate and stalemate both lose (section 1.2, sections 5–15). | CONFORMING |
| XQ-2 | The third occurrence of the same position with the same side to move adjudicates; if exactly one side gave check on every one of its own moves in the cycle that side loses at the third occurrence (CXA 4.1.4, 24.1); otherwise draw (4.2.3, 24.2); chase is not adjudicated (DEC-47); 60 rounds = 120 plies without capture is a draw, granted automatically although CXA 4.2.4 makes it a referee-audited claim (sections 16, 17, 18, 19). | CONFORMING |
| XQ-3 | Squares are `rank * 9 + file`, 0 to 89; rank 0 is Black's back rank and rank 9 is Red's back rank, the order published xiangqi FEN lists them; file 0 is on Red's left, i.e. CXA's 九 for Red and file 8 is CXA's 一, with the CXA file numbers running the other way for Black; move payload `[0, from, to]`; first mover plays Red (sections 2.3, 2.4, 3.3, 24.1). | CONFORMING — the amendment pinned the rank direction to published FEN order (Black's back rank first) and file 0 to Red's left, which is exactly what sections 2.3 and 2.4 already say. |
| XQ-4 | Action bytes are `[1]` Resign, `[2]` OfferDraw, `[3]` AcceptDraw, `[4]` DeclineDraw; draw by agreement is allowed under GME-6; this departs deliberately from CXA art. 4.3, which bars a draw offer before 25 rounds (section 24.2, section 21). | CONFORMING |
| XQ-5 | Hard cap: a game still unfinished at the round deadline is a draw (section 23). | CONFORMING |

Residual deltas, recorded so they stay visible rather than being mistaken for conformance:

- **CXA 4.3's 25-round draw-offer bar is not implemented.** GME-6 allows an agreed draw in all five games, so v1 accepts a draw offer at any time (section 21.5). This is a product convenience, not tournament compliance.
- **Referee-adjudicated claims are granted automatically.** CXA 4.2.4's 自然限着 is a claim the referee audits; the server grants the 120-ply draw the moment the condition holds (section 19.5). The same applies to repetition adjudication, which CXA leaves to the referee (section 16.6).
- **Chase adjudication is deferred.** 长捉, 长杀 and the mixed patterns of CXA Articles 24 and 26 are not adjudicated in v1 (DEC-47); such a cycle is a draw (sections 18.1, 18.3, 31).

If any future change makes a row above disagree, this table MUST be updated in the same change.

---

# 34. Final v1 ruleset summary

| Feature | v1 rule |
|---|---|
| Board | 9 × 10 intersections |
| Pieces per side | 16 |
| First player | Red |
| Movement | Piece-specific |
| General | One orthogonal step inside palace |
| Advisor | One diagonal step inside palace |
| Elephant | Two diagonal steps, cannot cross river |
| Elephant eye | Blocking required |
| Horse | L-shaped movement |
| Horse leg | Blocking required |
| Chariot | Orthogonal sliding |
| Cannon movement | Chariot-like |
| Cannon capture | Exactly one screen |
| Soldier before river | Forward only |
| Soldier after river | Forward and sideways |
| Soldier backward | Never permitted |
| General facing | Prohibited |
| Self-check | Loss if committed |
| Checkmate | Loss |
| Stalemate | Loss |
| Repetition | Threefold |
| Unilateral continuous check | Checker loses at the third occurrence |
| Mutual continuous check | Draw |
| Perpetual chase | Excluded (DEC-47) |
| No-capture threshold | 120 consecutive plies (60 rounds) |
| Dead-position draw | Excluded |
| Agreement draw | Supported |
| Resignation | Supported |
| Hard deadline | Draw |
| Clock timeout | Flagged player loses |
| Material tiebreaking | None |

**End of Xiangqi v1 Rules Specification.**
