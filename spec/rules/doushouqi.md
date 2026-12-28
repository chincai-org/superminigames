# Dou Shou Qi (斗獸棋 / Jungle) — Proposed v1 Ruleset

**Status:** Proposed consolidated ruleset for human review (T5.1)  
**Purpose:** Define one consistent, implementation-ready Dou Shou Qi profile for the project.  
**Authority:** This document is a project rules decision informed by published descriptions of Dou Shou Qi. It is not an official federation rulebook, and it does not claim that every regional or commercial variant uses these exact rules.  
**Relationship to project files:** This is a proposed replacement/reference for the game-rule portions of `spec/SPEC.md`. Do not treat it as already approved or implemented. Update `SPEC.md`, `PLAN.md`, and `TASK.md` only through the project's review process.

---

## 1. Rules profile and terminology

This project uses a conventional 7-by-9 Dou Shou Qi board, eight animal pieces per player, orthogonal movement, rank-based captures, two water areas, two dens, and six traps.

The project adopts the following decisions where published descriptions differ:

1. **No legal move:** A player with no legal move loses; the opponent wins immediately (DSQ-3, DEC-81). Published rule sets differ here, and some declare such a position a draw; this project does not.
2. A Rat may capture an Elephant; an Elephant may not normally capture a Rat.
3. No automatic repetition, move-count, or no-capture draw is applied.
4. Lions and Tigers may leap horizontally or vertically across water.
5. Any Rat in the river path blocks a leap, regardless of ownership.
6. Captures across a land/water boundary are prohibited in either direction.
7. The game has no material-sum tiebreak as one of its own rules. DSQ-7 retains a hard-cap result as a platform rule under GME-9, tested by T-GME-6; it is not part of Dou Shou Qi's own rules.

These are deliberate choices for one consistent project rules profile. They should not be described as universally mandatory rules of every Dou Shou Qi variant.

### 1.1 Normative language

- **MUST / MUST NOT** describe a rule required by this project profile.
- **SHOULD / SHOULD NOT** describe a strong implementation recommendation.
- **MAY** describes an optional product feature that does not alter the board-game rules.

### 1.2 Names and aliases

| Project name | Common alternative | Chinese | Rank |
|---|---|---|---:|
| Rat | Mouse | 鼠 | 1 |
| Cat | — | 猫 | 2 |
| Dog | — | 狗 | 3 |
| Wolf | Fox | 狼 | 4 |
| Leopard | Panther | 豹 | 5 |
| Tiger | — | 虎 | 6 |
| Lion | — | 狮 | 7 |
| Elephant | — | 象 | 8 |

The project uses **Rat**, **Wolf**, and **Leopard** as its display names. The terms Mouse, Fox, Panther, and Leopard are naming variants, not additional pieces.

**Ranking note:** The Wolf/Dog order differs between published descriptions. This project keeps the current specification's choice, with Wolf stronger than Dog. For example, Zhang (2019) lists Dog below Wolf, while van Rijn and Vis (2014), and Burnett (2010), list Wolf below Dog. This is a documented variant choice, not a settled universal convention.

---

## 2. Board and coordinates

### 2.1 Board dimensions and orientation

- The board MUST contain **7 files** (`a` through `g`) and **9 ranks** (`1` through `9`), for 63 squares.
- Files run from left to right from White's perspective: `a`, `b`, `c`, `d`, `e`, `f`, `g`.
- Ranks run from White's home edge to Black's home edge: `1` through `9`.
- Square `a1` is the lower-left square from White's perspective.
- White occupies the lower half and moves first.
- Black occupies the upper half and moves second.
- The logical board orientation MUST remain fixed regardless of which side is displayed at the bottom of a user interface. A client MAY visually rotate the board, but MUST NOT rotate the engine's coordinates or serialized positions.

### 2.2 Terrain coordinates

| Terrain | White side | Black side |
|---|---|---|
| Den | `d1` | `d9` |
| Traps | `c1`, `d2`, `e1` | `c9`, `d8`, `e9` |
| Left river | `b4`, `c4`, `b5`, `c5`, `b6`, `c6` | Same shared squares |
| Right river | `e4`, `f4`, `e5`, `f5`, `e6`, `f6` | Same shared squares |

The two water areas are each 2 files wide and 3 ranks high. All squares not listed as dens, traps, or water are ordinary land.

### 2.3 Initial setup

Every game MUST start with the following fixed arrangement. White moves first.

| Side | Animal | Starting square |
|---|---|---|
| White | Tiger | `a1` |
| White | Lion | `g1` |
| White | Cat | `b2` |
| White | Dog | `f2` |
| White | Elephant | `a3` |
| White | Wolf | `c3` |
| White | Leopard | `e3` |
| White | Rat | `g3` |
| Black | Lion | `a9` |
| Black | Tiger | `g9` |
| Black | Dog | `b8` |
| Black | Cat | `f8` |
| Black | Rat | `a7` |
| Black | Leopard | `c7` |
| Black | Wolf | `e7` |
| Black | Elephant | `g7` |

Board diagram (`#` = den, `x` = trap, `~` = water; lowercase pieces = Black, uppercase pieces = White):

```text
       a  b  c  d  e  f  g
  9    l  .  x  #  x  .  t
  8    .  d  .  x  .  c  .
  7    r  .  p  .  w  .  e
  6    .  ~  ~  .  ~  ~  .
  5    .  ~  ~  .  ~  ~  .
  4    .  ~  ~  .  ~  ~  .
  3    E  .  W  .  P  .  R
  2    .  C  .  x  .  D  .
  1    T  .  x  #  x  .  L
```

Piece symbols: `R/r` Rat, `C/c` Cat, `D/d` Dog, `W/w` Wolf, `P/p` Leopard, `T/t` Tiger, `L/l` Lion, `E/e` Elephant.

---

## 3. Turn order and ordinary movement

1. White takes the first turn. Players then alternate turns.
2. A turn consists of moving exactly one of the current player's pieces, unless the game has already ended or an optional online action is being processed.
3. A piece MUST move exactly one square orthogonally: up, down, left, or right.
4. Ordinary movement MUST NOT be diagonal.
5. A piece MUST NOT move outside the board.
6. A piece MUST NOT move onto a square occupied by one of its own pieces.
7. A piece MUST NOT enter its own den.
8. Only a Rat may enter a water square by ordinary movement. All other animals MUST treat water as impassable.
9. A Rat may move between adjacent water squares and may move from water back onto adjacent land, subject to the capture restrictions below.
10. A move to an empty legal square changes the piece's position. A capture replaces the captured piece on the destination square.

A move is legal only if it satisfies all movement, terrain, ownership, and capture rules in this document.

---

## 4. Capture rules

### 4.1 Ordinary rank capture

A piece may capture an opposing piece if its **effective rank** is equal to or greater than the target's effective rank.

| Animal | Rank |
|---|---:|
| Rat | 1 |
| Cat | 2 |
| Dog | 3 |
| Wolf | 4 |
| Leopard | 5 |
| Tiger | 6 |
| Lion | 7 |
| Elephant | 8 |

A piece MUST NOT capture a friendly piece.

### 4.2 Rat and Elephant exception

- A Rat may capture an Elephant, despite the normal rank difference.
- An Elephant MUST NOT capture a Rat under ordinary circumstances.
- The Rat-versus-Elephant exception applies only when the Rat is not weakened to effective rank 0 by an enemy trap and the capture does not violate the water rules.
- A Rat in water MUST NOT capture an Elephant.
- A Rat in an enemy trap has effective rank 0 and MUST NOT use the special Rat-versus-Elephant exception while it remains there.
- An Elephant MAY capture an opposing Rat that is weakened to effective rank 0 in the Elephant's own-side trap, because the trap rule makes that Rat capturable by any opposing piece.

### 4.3 Capturing a piece

When a legal capture occurs:

1. The target piece is removed from the board.
2. The capturing piece occupies the target's square.
3. The captured piece is permanently removed from the current game.
4. The move is then checked for a terminal win, including entry into the opponent's den or elimination of the opponent's final piece.

---

## 5. Water and river rules

### 5.1 Entering water

- The Rat is the only animal allowed to occupy a water square.
- All other animals MUST NOT enter water through ordinary movement.
- Water squares do not block a Rat's ordinary orthogonal movement.

### 5.2 Captures at the land/water boundary

Captures across a land/water boundary are prohibited in both directions:

- A piece on land MUST NOT capture a Rat on an adjacent water square.
- A Rat on a water square MUST NOT capture a piece on an adjacent land square.
- A Rat on a water square MAY capture an opposing Rat on another water square, provided the two squares are orthogonally adjacent and all other capture rules are satisfied.
- A Rat on land MAY capture an opposing Rat on land under the ordinary capture rules.

The boundary restriction applies even where the rank comparison would otherwise permit the capture.

### 5.3 Lion and Tiger river leap

Only the Lion and Tiger may leap over a river. The leap rules are:

1. A Lion or Tiger may leap horizontally or vertically across a complete river body.
2. The piece starts on a land square directly beside one bank and lands on the first land square directly beyond the opposite bank, on the same row or file.
3. Every water square in the path MUST be empty. A Rat belonging to either player blocks the leap if it occupies any intermediate water square.
4. A leap MUST NOT pass over a piece or land on an intermediate square.
5. The landing square MUST NOT contain a friendly piece.
6. If the landing square contains an opposing piece, the Lion or Tiger may capture it only if the ordinary capture rules permit it. The landing capture is subject to the Rat/Elephant exception and trap rules like any other capture.
7. A leap is one move, not multiple moves.

A leap may not be made if any intermediate water square contains a Rat, even if that Rat belongs to the moving player's side.

---

## 6. Dens and traps

### 6.1 Dens

- Each player has one den: White's den is `d1`; Black's den is `d9`.
- A player MUST NOT move any of their own pieces into their own den.
- A player wins immediately when one of their pieces legally enters the opponent's den.
- A den-entry win takes precedence over any later turn processing. The game ends immediately after the legal entry.

### 6.2 Traps

A piece occupying an opponent's trap is weakened:

1. Its effective rank becomes **0** for capture purposes while it remains on that trap.
2. Any opposing piece may capture it, regardless of that attacking piece's normal rank.
3. Its base rank and animal identity do not change.
4. When it leaves the opponent's trap, its normal effective rank is immediately restored.
5. A piece occupying one of its own side's traps is not weakened.
6. A piece on an opponent's trap cannot capture another piece using its normal rank while its effective rank is 0. The Rat-versus-Elephant exception is also unavailable while the Rat is weakened to rank 0.

The six trap squares are `c1`, `d2`, `e1`, `c9`, `d8`, and `e9`.

---

## 7. Winning, losing, and drawing

### 7.1 Win conditions

A player wins immediately if either condition is met:

1. One of their pieces legally enters the opponent's den.
2. All of the opponent's pieces have been captured.

### 7.2 No legal move

If the player whose turn it is has **no legal move**, that player loses and the opponent wins immediately, provided no other win condition has already ended the game (DSQ-3, DEC-81). The result is a win, not a draw: the winner is `Placed(1)` and the player with no legal move is `Placed(2)` (GME-4, T-GME-14).

For this purpose, a legal move includes every legal ordinary move, Rat water move, and Lion/Tiger river leap. A move that would enter the player's own den, capture a friendly piece, violate a terrain restriction, or make an illegal capture is not a legal move.

Published descriptions differ here. van Rijn and Vis (2014) report that some rule sets declare such a position a draw, as chess does. This brief does not follow that treatment: the platform is server-authoritative and must produce a decisive result whenever a player has been immobilised, so the project rules no legal move as a loss.

### 7.3 Repetition and move limits

The core ruleset does **not** impose:

- an automatic threefold-repetition draw;
- a 50-move or 60-move draw;
- an automatic no-capture draw; or
- an automatic move-count limit.

A repeated position does not, by itself, end the game. Some variants add repetition rules, so this is a project profile decision rather than a universal claim about all versions of the game.

### 7.4 Agreement draw

An agreement draw is an optional online-match feature, not a board rule. Its protocol is defined in Section 10.

---

## 8. Clock and material adjudication

The traditional board-game rules in this document do not require a clock and do not define a material-count tiebreak.

The project MUST NOT describe the following as traditional Dou Shou Qi rules:

- adding the remaining animal ranks when a hard cap expires;
- awarding a win to the side with the higher material sum;
- treating a trapped animal as rank 0 for a timeout material sum; or
- resolving a timeout tie by comparing material totals.

DSQ-7 retains a hard-cap result as a platform rule under GME-9, not part of Dou Shou Qi's own rules: the player with the higher total rank of remaining pieces wins, and equal totals draw. T-GME-6 tests this result. This platform adjudication does not imply that the material sum is a traditional Dou Shou Qi rule.
A future timed mode MAY introduce a separate timeout policy, but that policy MUST be labelled as a product-specific competitive rule and documented separately. It must define clock ownership, flag-fall timing, and the result of a timeout without implying that the material sum is an established traditional rule.

---

## 9. Canonical board indexing

The engine and protocol MUST use one fixed board orientation, independent of which player is currently moving.

- `a1` has index `0`.
- `g1` has index `6`.
- `a9` has index `56`.
- `g9` has index `62`.
- `file_index`: `a = 0`, `b = 1`, ..., `g = 6`.
- `rank_index`: `1 = 0`, `2 = 1`, ..., `9 = 8`.

The zero-based square index is:

```text
index = rank_index * 7 + file_index
      = (rank - 1) * 7 + file_index
```

The inverse mapping is:

```text
file_index = index % 7
rank_index = index / 7
rank = rank_index + 1
```

The serialized board index MUST be in the inclusive range `0..62`. The phrase “from the first mover's view” MUST NOT be used as the coordinate definition; the physical orientation is fixed as White-bottom regardless of turn order or UI rotation.

---

## 10. Optional online actions and protocol

The following actions are product-level protocol features. They are not additional animal movement or capture rules.

### 10.1 Action payloads

The existing compact action encoding is retained:

| Action | Payload | Meaning |
|---|---|---|
| Move | `[0, from, to]` | Move a piece from one indexed square to another |
| Resign | `[1]` | Resign the game |
| Offer draw | `[2]` | Offer an agreement draw |
| Accept draw | `[3]` | Accept the pending draw offer |
| Decline draw | `[4]` | Decline the pending draw offer |

Validation requirements:

- A move payload MUST contain exactly three integers.
- A non-move action payload MUST contain exactly one integer.
- `from` and `to` MUST each be in `0..62` and MUST differ.
- Unknown action discriminators, malformed payload lengths, and out-of-range indices MUST be rejected.
- A move payload MUST be checked against the complete board rules before it is applied.

If the application already has a versioned transport envelope around these arrays, keep that envelope separate from the action payload defined here.

### 10.2 Resignation

- Either player MAY resign while the game is active.
- Resignation ends the game immediately.
- The resigning player loses; the opponent wins.
- Resignation MUST NOT be accepted after the game has already ended.

### 10.3 Draw offers

- Only the player whose turn it is MAY issue a new draw offer.
- At most one draw offer may be pending at a time.
- Issuing an offer does not move a piece and does not itself end the turn.
- The offering player may then make their normal legal move.
- The other player may accept or decline the pending offer when it is their turn to respond.
- Accepting a pending offer ends the game as a draw.
- Declining a pending offer clears it and leaves the responding player's turn unchanged.
- If the responding player makes a legal board move without accepting or declining, the pending offer expires automatically as declined.
- A player MUST NOT accept or decline an offer that does not exist or that they themselves made.
- A new offer MUST NOT be issued while another offer is pending.
- Offers are unavailable after a terminal win or draw.

This defines the project protocol behaviour; published board-game rules do not prescribe these network actions.

---

## 11. Rule precedence and state transitions

The implementation SHOULD evaluate a completed move in this order:

1. Validate the payload and identify the action.
2. Confirm that the game is active and that the acting player is permitted to act.
3. Validate the move's source square, ownership, destination, geometry, terrain, and capture legality.
4. Apply the move or capture atomically.
5. Apply trap occupancy effects based on the resulting positions. A piece on an opponent's trap has effective rank 0; a piece that has left it has its normal rank restored.
6. Check whether the mover entered the opponent's den. If so, the mover wins immediately.
7. Otherwise, check whether the opponent has any pieces remaining. If none remain, the mover wins immediately.
8. Otherwise, switch the side to move.
9. Generate all legal moves for the new side to move.
10. If the new side has no legal moves, that side loses and the mover wins (DSQ-3, DEC-81).
11. Otherwise, continue the game.

A den entry or an elimination MUST take precedence over the no-legal-move loss, and the no-legal-move loss MUST take precedence over every non-terminal outcome. The engine MUST NOT apply a move after the game has ended.

---

## 12. Conformance test checklist

The project MUST have hand-verified tests for the following cases before claiming conformance to this profile.

### 12.1 Board and setup

- [ ] Board contains exactly 63 squares.
- [ ] All six traps, both dens, and all 12 water squares have the specified coordinates.
- [ ] Initial setup contains exactly eight unique animals per side.
- [ ] White pieces occupy the specified starting squares.
- [ ] Black pieces occupy the specified starting squares.
- [ ] White moves first.
- [ ] Index round-trips for all 63 squares; `a1 = 0` and `g9 = 62`.

### 12.2 Movement and capture

- [ ] Orthogonal one-square movement is accepted.
- [ ] Diagonal movement and off-board movement are rejected.
- [ ] Moving onto a friendly piece is rejected.
- [ ] Equal-rank capture is allowed.
- [ ] Higher-rank capture is allowed.
- [ ] Lower-rank capture is rejected.
- [ ] Rat captures Elephant on land when neither special terrain rule prevents it.
- [ ] Elephant cannot capture an unweakened Rat.
- [ ] A Rat weakened to rank 0 cannot use the Rat-versus-Elephant exception.
- [ ] Capturing replaces the target piece and removes it from play.

### 12.3 Water and river leaps

- [ ] Rat may enter, move within, and leave water.
- [ ] Every non-Rat animal is prevented from entering water.
- [ ] Land-to-water captures are rejected.
- [ ] Water-to-land captures are rejected.
- [ ] Rat captures opposing Rat in water.
- [ ] Rat in water cannot capture Elephant.
- [ ] Lion can leap horizontally across either river when the path is clear.
- [ ] Lion can leap vertically across either river when the path is clear.
- [ ] Tiger can leap horizontally and vertically under the same conditions.
- [ ] A friendly Rat in any intermediate water square blocks a leap.
- [ ] An opposing Rat in any intermediate water square blocks a leap.
- [ ] A leap cannot land on a friendly piece.
- [ ] A leap may capture an eligible opposing piece on the landing square.
- [ ] A leap cannot capture an ineligible target.

### 12.4 Traps and dens

- [ ] An opposing piece in an enemy trap has effective rank 0.
- [ ] Any opposing animal can capture a piece weakened to rank 0.
- [ ] A piece in its own trap retains its normal rank.
- [ ] A piece restores its normal rank immediately after leaving an enemy trap.
- [ ] A weakened piece cannot make a normal rank-based capture while in the enemy trap.
- [ ] Own-den entry is rejected.
- [ ] Opponent-den entry wins immediately.

### 12.5 Terminal states and draws

- [ ] Capturing the opponent's final piece wins immediately.
- [ ] A side with no legal move loses and the opponent is `Placed(1)` (T-GME-14).
- [ ] The no-legal-move loss is checked only after a den entry and an elimination.
- [ ] Repeating the same position three times does not automatically end the game.
- [ ] There is no 50/60-move automatic draw.
- [ ] There is no automatic no-capture draw.
- [ ] DSQ-7 rank-total hard-cap adjudication is a platform rule under GME-9 (tested by T-GME-6), not part of the game's own rules.

### 12.6 Online actions

- [ ] Resignation awards the win to the opponent.
- [ ] Draw offer is accepted only when a valid offer is pending.
- [ ] Draw offer is declined only when a valid offer is pending.
- [ ] A player cannot accept their own offer.
- [ ] A second offer cannot be opened while one is pending.
- [ ] A responding legal move expires the pending offer.
- [ ] Acceptance ends the game as a draw.
- [ ] Draw actions cannot change board positions.
- [ ] Actions are rejected after the game ends.

---

## 13. Evidence and known variants

No recognized federation-issued Dou Shou Qi rulebook or conformance suite was identified in the bounded source review that produced the project's T5.0 audit. The sources below document particular rules profiles; they do not establish a single worldwide authority.

### 13.1 Material disagreements

| Topic | Adopted project decision | Evidence / qualification |
|---|---|---|
| No legal move | Loss for the immobilised side (DEC-81) | van Rijn and Vis (2014) explicitly say stalemate is a draw; several secondary profiles instead award a win for immobilising the opponent. The project adopts the win (DEC-81) because a server-authoritative match must not end in a draw for a player who cannot move. |
| Rat and Elephant | Rat may capture Elephant; Elephant cannot normally capture Rat | Burnett (2010) is the only cited work that explicitly states the elephant cannot capture the rat. |
| Wolf and Dog rank | Wolf ranks above Dog | Preserves the audited project profile and is supported by Zhang (2019); van Rijn and Vis (2014) and Burnett (2010) use the reverse order. |
| Repetition | No automatic repetition draw | The 2014 paper says threefold repetition is imposed in some variants. |
| Tiger leap | Horizontal and vertical | Horizontal-and-vertical leaping is the van Rijn and Vis (2014) / Zhang (2019) choice adopted here. Vertical-only leaping is the mainstream Chinese rule set described by Wikipedia and chosen by blinky.games. |
| Rat blocks leap | Either player's Rat blocks | Explicit in van Rijn and Vis (2014); some secondary profiles describe only an opposing Rat as a blocker. |
| Land/water captures | Prohibited in both directions | Supported by several qualified profiles and Burnett (2010); the 2014 paper explicitly states that a Rat in water cannot capture an Elephant but is less explicit about the full boundary rule. |
| Hard-cap material score | Not a game rule; DSQ-7 retains it as a platform rule under GME-9, tested by T-GME-6 | No reviewed source specifies clock-deadline sum-of-ranks adjudication as a traditional Dou Shou Qi rule. |

### 13.2 References

1. **Jan N. van Rijn and Jonathan K. Vis**, “Endgame Analysis of Dou Shou Qi,” *ICGA Journal* 37(2), 2014, pp. 120–124. [arXiv HTML](https://arxiv.org/html/1604.07312) · [arXiv record](https://arxiv.org/abs/1604.07312). This is the principal reference for the 7×9 board, coordinates, river layout, rank-capture profile, Rat/Elephant exception, water movement, river leaps, trap strength, winning conditions, and stalemate draw. The project rules a no-legal-move position a loss instead (DEC-81).
2. **Zhujun Zhang**, “A Note on Computational Complexity of Dou Shou Qi,” 2019. [ar5iv HTML](https://ar5iv.labs.arxiv.org/html/1904.13205). This provides an independent scholarly description of the rank order, ordinary movement, traps and restoration, water, river leaps, and win conditions. Its Dog/Wolf ordering differs from reference 1.
3. **Joseph Burnett**, “Discovering and Searching Loosely Coupled Subproblems in Dou Shou Qi,” Tufts University M.Sc. thesis, 2010. [PDF](https://dl.tufts.edu/downloads/6t053t418?filename=6m3121216.pdf). This provides a board diagram, algebraic coordinates, initial placement, and a rules description. Its terminology and Dog/Wolf ordering differ from the project's selected profile.

### 13.3 Published reference data

The ICGA endgame analysis (reference 1) is the only peer-reviewed source found that publishes exact computational results for Dou Shou Qi. Both tables below are its published values, and both are reproducible test targets for T5.5 under the profile that produced them.

**Profile caveat.** These numbers were produced with the strength order of reference 1, in which Dog (4) outranks Wolf (3): “3 W — Wolf (sometimes called fox); 4 D — Dog … 8 E — Elephant”, written from weak to strong. This brief adopts the opposite order, Wolf above Dog (section 13.1), following Zhang (2019). Movement, water, trap, den and leap rules are identical under both profiles, so the depth-1 count below is profile-independent; deeper counts can depend on which captures are legal, so they become conformance targets only once the rank order is settled (section 13.1).

**Initial-position search tree (their Table 1).** Leaf nodes evaluated by minimax without pruning from the initial configuration:

| Depth (ply) | Leaf nodes |
|---:|---:|
| 1 | 24 |
| 2 | 576 |
| 3 | 12,240 |
| 4 | 260,100 |
| 5 | 5,098,477 |
| 6 | 99,860,517 |
| 7 | 1,890,415,534 |

The same paper reports reaching 14 plies within eight minutes using alpha-beta pruning on then-current hardware (Intel i7-2600, 16 GB). These are counts of evaluated leaves, not distinct positions: a reordered move sequence reaching the same configuration is counted once per path unless the implementation deduplicates transpositions.

**Endgame tablebase up to four pieces (their Table 2).** Results are given for the player to move.

| Pieces | Positions | Wins | Losses | Draws | Longest forced sequence (moves) |
|---:|---:|---:|---:|---:|---:|
| 2 | 160,068 | 82,852 | 64,501 | 12,715 | 34 |
| 3 | 54,354,684 | 30,297,857 | 23,369,820 | 687,007 | 67 |
| 4 | 9,685,020,510 | 5,468,841,129 | 4,001,236,829 | 214,942,568 | 117 |

**Named two-piece results (their Figure 3).** These are published positions with published outcomes, and they are the strongest conformance checks available for the movement, trap and den rules:

| Endgame (their figure) | Published result |
|---|---|
| Elephant vs. Elephant (3a) | Black wins in 6 moves |
| Tiger vs. Tiger (3b) | White wins in 10 moves; their decision tree misclassifies this position as a Black win |
| Cat vs. Dog (3c) | White can force a draw even though Black can reach the white den first |
| Lion vs. Elephant (3d) | One of the 16 positions their lion/tiger-versus-elephant tree misclassifies; Black forces White out of the way |

Two structural results are also published there:

- In two-piece endgames with equal-strength pieces that cannot leap, the game is never drawn; a parity argument decides the outcome.
- Their two-piece decision trees are perfect (no misclassification), while the lion/tiger-versus-elephant tree misclassifies 16 configurations.

Extending the tablebase beyond four pieces is stated as future work, so Dou Shou Qi has no published complete-game solution and none may be cited as a conformance target.

---

## Discrepancies vs SPEC §22.7

There are **no open discrepancies** between this brief and the amended `spec/SPEC.md` §22.7 (DSQ-1 to DSQ-7).

| clause | what this brief says | status |
|---|---|---|
| DSQ-1 | The 7×9 board uses the project's animal ranks and capture rules, including the Rat/Elephant exception. | Conforming |
| DSQ-2 | Rats may enter water; land/water captures are restricted in both directions; Lions and Tigers leap horizontally or vertically, blocked by any Rat in the path. | Conforming |
| DSQ-3 | Dens and traps work as described; a player with no legal move loses and the opponent wins (DEC-81). | Conforming |
| DSQ-4 | Agreement draws are supported; a no-legal-move position is a loss, not a draw; there is no automatic repetition or move-limit draw in v1. | Conforming |
| DSQ-5 | The board orientation is fixed, with `a1 = 0`; it does not depend on whose turn it is. | Conforming |
| DSQ-6 | Resignation and draw-offer actions use the platform action bytes. | Conforming |
| DSQ-7 | The remaining-piece rank-total hard cap is retained as a platform rule, not a game rule. | Conforming |

DSQ-3 and DSQ-4 say that a player with no legal move loses rather than draws, matching DEC-81. DSQ-5 matches this brief's fixed-orientation wording. DSQ-7 is retained as the platform hard cap under GME-9 and is tested by T-GME-6; it is not part of the game's own rules.

## 14. Approval checklist before implementation

The human reviewer should explicitly approve these decisions before this document replaces the relevant portions of `SPEC.md`:

- [ ] White-bottom fixed board orientation and `a1 = 0` indexing.
- [ ] The exact initial position in Section 2.3.
- [ ] Wolf ranks above Dog (rank 4 versus rank 3).
- [ ] Rat captures Elephant; Elephant cannot normally capture Rat.
- [ ] The Rat/Elephant exception is unavailable to a Rat weakened to rank 0.
- [ ] Strict land/water capture prohibition in both directions.
- [ ] Any Rat blocks a Lion/Tiger leap.
- [ ] Opponent-trap effective rank is 0, restored on leaving.
- [ ] A player with no legal move loses and the opponent wins (DEC-81).
- [ ] No automatic repetition, move-count, or no-capture draw.
- [ ] DSQ-7 rank-total hard-cap adjudication is a platform rule under GME-9 (tested by T-GME-6), not part of the game's own rules.
- [ ] Online draw-offer semantics and action payload shapes in Section 10.

After approval, update `SPEC.md` and then reconcile `PLAN.md`, `TASK.md`, implementation, and tests. Until then, this file remains a proposed ruleset and `SPEC.md` remains authoritative.
