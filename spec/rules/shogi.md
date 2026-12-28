# Shogi (将棋) — Complete Rules Specification

**Specification:** SHG v1.0  
**Status:** Proposed rules specification for human approval  
**Primary rules reference:** Federation of European Shogi Associations (FESA), *Laws of Shogi*, adopted 2017-08-04, amended 2024-09-23.  
**Secondary reference:** Japan Shogi Association (JSA), *Taikyoku Rules* (対局規則), enacted 2024-06-07, with revisions/corrections through 2025-10-01.

---

# 1. Purpose and scope

This document defines the complete gameplay rules, board representation, move semantics, terminal conditions, and platform-specific behaviour for Shogi (Japanese Chess).

The intention is to implement a recognizable, conventional Shogi ruleset based primarily on FESA's published laws, while using the JSA rules as a secondary reference where they provide more explicit adjudication procedures.

The specification distinguishes between:

1. Traditional Shogi gameplay rules.
2. Tournament-specific procedures.
3. Product-specific online-game rules.
4. Internal coordinate and serialization conventions.

The product must not describe its online conveniences as universal Shogi rules.

## 1.1 Normative terminology

The following terms are used throughout this document:

- **MUST:** Required for a conforming implementation.
- **MUST NOT:** Prohibited.
- **SHOULD:** Recommended unless there is a documented reason not to follow it.
- **MAY:** Optional.

## 1.2 Chosen rules profile

| Area | Selected profile |
|---|---|
| Primary gameplay rules | FESA |
| Secondary adjudication reference | JSA |
| Board | 9×9 |
| Pieces | 20 per player |
| Promotion zone | Three ranks nearest opponent |
| Capture | Captured pieces enter capturer's hand |
| Promotion | Optional or mandatory according to movement restrictions |
| Drops | Unpromoted pieces only |
| Nifu | Prohibited |
| Dead-rank drops | Prohibited |
| Uchifuzume | Prohibited |
| King safety | Mandatory |
| Checkmate | Loss |
| No legal moves | Loss |
| Repetition | Fourfold |
| Perpetual check | Checking player loses |
| Impasse | Not implemented in v1 |
| Resignation | Supported |
| Agreement draw | Supported as a platform feature |
| Hard deadline | Platform draw |

## 1.3 Deliberate deviations

The following decisions are product-specific deviations or simplifications:

- Fourfold repetition terminates the online game automatically rather than initiating a tournament replay.
- Agreement draws are permitted outside the circumstances in which FESA permits them.
- The JSA's explicit perpetual-check loss outcome is used to resolve the repeated-check condition.
- Federation-style impasse and entering-king adjudication are excluded from v1.
- External service deadlines are handled by the platform rather than tournament clock procedures.

These decisions MUST remain documented as product rules.

---

# 2. Board definition

## 2.1 Board dimensions

Shogi is played on a square board containing:

- 9 files.
- 9 ranks.
- 81 playable squares.

Unlike Checkers and Dou Shou Qi, every square is playable.

## 2.2 Player orientation

There are two players:

| Traditional name | Product name | Position |
|---|---|---|
| Sente (先手) | Black | Bottom |
| Gote (後手) | White | Top |

Sente always moves first.

The player colours MUST NOT change based on a random first-player selection.

Sente always controls the lower side of the board, and Gote always controls the upper side.

## 2.3 Coordinate convention

The internal coordinate system uses zero-based indexing.

Definitions:

- Columns: `0–8`.
- Rows: `0–8`.
- Column 0 corresponds to traditional file 9.
- Column 8 corresponds to traditional file 1.
- Row 0 corresponds to rank `a`.
- Row 8 corresponds to rank `i`.

Internal square index:

```text
index = row * 9 + column
```

Coordinate conversion from traditional Shogi notation:

```text
column = 9 - file_number
row = rank_letter - 'a'
index = row * 9 + column
```

Reverse conversion:

```text
file_number = 9 - column
rank_letter = 'a' + row
```

Example:

```text
Traditional square: 7g

file_number = 7
column = 9 - 7 = 2

rank_letter = g
row = 6

index = 6 * 9 + 2
      = 56
```

The result is square index `56`.

The coordinate system MUST remain fixed regardless of which player is making a move.

## 2.4 Player movement direction

| Player | Forward direction |
|---|---|
| Sente | Decreasing row number |
| Gote | Increasing row number |

Therefore:

```text
Sente forward: row - 1
Gote forward:  row + 1
```

All movement and promotion calculations MUST use the owning player's direction.

## 2.5 Promotion zones

Each player's promotion zone consists of the three ranks nearest the opposing player's starting position.

| Player | Promotion-zone rows |
|---|---|
| Sente | 0, 1, 2 |
| Gote | 6, 7, 8 |

A piece's promotion eligibility MUST be calculated relative to its owner.

---

# 3. Initial board arrangement

Each player starts with 20 pieces.

The initial position consists of:

- 1 King.
- 1 Rook.
- 1 Bishop.
- 2 Gold Generals.
- 2 Silver Generals.
- 2 Knights.
- 2 Lances.
- 9 Pawns.

## 3.1 Initial placement

The following diagram uses traditional file order from 9 to 1.

```text
             FILE
       9 8 7 6 5 4 3 2 1

a      L R S G K G S B L     Gote
b      . . . . . . . . .
c      P P P P P P P P P

d      . . . . . . . . .
e      . . . . . . . . .
f      . . . . . . . . .

g      P P P P P P P P P
h      L B S G K G S R L     Sente
i      L L? 
```

For clarity, the exact placement table below is authoritative; the implementation MUST use that table rather than infer placement from an illustration.

| Side | Rank | File | Piece |
|---|---|---:|---|
| Gote | a | 9, 8, 7, 6, 5, 4, 3, 2, 1 | Lance, Knight, Silver, Gold, King, Gold, Silver, Knight, Lance |
| Gote | b | 8 | Rook |
| Gote | b | 2 | Bishop |
| Gote | c | 9–1 | Nine Pawns |
| Sente | g | 9–1 | Nine Pawns |
| Sente | h | 8 | Bishop |
| Sente | h | 2 | Rook |
| Sente | i | 9, 8, 7, 6, 5, 4, 3, 2, 1 | Lance, Knight, Silver, Gold, King, Gold, Silver, Knight, Lance |

All other squares are empty.

### Correct initial arrangement diagram

```text
       9  8  7  6  5  4  3  2  1
    +---------------------------+
 a  | L  N  S  G  K  G  S  N  L | Gote
 b  | .  R  .  .  .  .  .  B  . |
 c  | P  P  P  P  P  P  P  P  P |
 d  | .  .  .  .  .  .  .  .  . |
 e  | .  .  .  .  .  .  .  .  . |
 f  | .  .  .  .  .  .  .  .  . |
 g  | P  P  P  P  P  P  P  P  P |
 h  | .  B  .  .  .  .  .  R  . |
 i  | L  N  S  G  K  G  S  N  L | Sente
    +---------------------------+
```

Sente moves first.

**Correction note:** The rank-a and rank-i rows are identical. The authoritative placement is the table and the corrected diagram above.

---

# 4. Piece definitions and movement

Every piece has:

- A piece type.
- An owner.
- A board position or hand location.
- A promotion state.

A piece may only move according to its current movement type.

## 4.1 Unpromoted pieces

| Piece | Japanese | Movement |
|---|---|---|
| King | 王将 / 玉将 | One square in any direction |
| Rook | 飛車 | Any number of squares horizontally or vertically |
| Bishop | 角行 | Any number of squares diagonally |
| Gold General | 金将 | One square forward, sideways, backward, or diagonally forward |
| Silver General | 銀将 | One square forward or diagonally in any direction |
| Knight | 桂馬 | Jumps two squares forward and one square sideways |
| Lance | 香車 | Any number of squares straight forward |
| Pawn | 歩兵 | One square straight forward |

## 4.2 Gold General movement

Gold General moves to any of these six neighbouring squares:

- Forward.
- Forward-left.
- Forward-right.
- Left.
- Right.
- Backward.

It cannot move diagonally backwards.

## 4.3 Silver General movement

Silver General moves to any of these five neighbouring squares:

- Forward.
- Forward-left.
- Forward-right.
- Backward-left.
- Backward-right.

It cannot move sideways or directly backwards.

## 4.4 Knight movement

A Knight moves:

- Two squares forward.
- One square sideways.

It jumps over intervening pieces.

It cannot move in any other direction.

Sente's knight moves towards decreasing row numbers. Gote's knight moves towards increasing row numbers.

## 4.5 Sliding pieces

Rook, Bishop and Lance are sliding pieces.

They MAY travel multiple squares in their permitted directions.

They MUST NOT:

- Pass through an occupied square.
- Jump over another piece.
- Land on a square occupied by a friendly piece.

The destination may contain an opposing piece, in which case it is captured.

Knight is the only ordinary piece that jumps over intervening pieces.

---

# 5. Promoted pieces

The following pieces may promote:

- Rook.
- Bishop.
- Silver General.
- Knight.
- Lance.
- Pawn.

King and Gold General cannot promote.

## 5.1 Promotion table

| Original piece | Promoted name | Promoted movement |
|---|---|---|
| Rook | Dragon King | Rook movement plus one-square diagonal movement |
| Bishop | Dragon Horse | Bishop movement plus one-square orthogonal movement |
| Silver General | Promoted Silver | Gold General movement |
| Knight | Promoted Knight | Gold General movement |
| Lance | Promoted Lance | Gold General movement |
| Pawn | Promoted Pawn (Tokin) | Gold General movement |

## 5.2 Promoted Rook

A promoted Rook has:

- Unlimited horizontal movement.
- Unlimited vertical movement.
- One-square diagonal movement in any direction.

It retains the original Rook's sliding movement.

## 5.3 Promoted Bishop

A promoted Bishop has:

- Unlimited diagonal movement.
- One-square orthogonal movement in any direction.

It retains the original Bishop's sliding movement.

## 5.4 Promoted minor pieces

Promoted Silver, Knight, Lance and Pawn all move exactly like Gold General.

Their original movement restrictions no longer apply.

---

# 6. Capture rules

## 6.1 Basic capture

A player captures an opposing piece by moving one of their pieces onto the square occupied by that opponent's piece.

A player MUST NOT capture their own pieces.

A captured piece is removed from the board.

## 6.2 Captured pieces enter the hand

The captured piece immediately changes ownership and enters the capturing player's hand.

This is a defining mechanic of Shogi.

The captured piece:

- Loses its promoted status.
- Reverts to its original unpromoted type.
- Becomes owned by the capturing player.
- Can subsequently be dropped onto an empty board square.

Example:

```text
Sente captures Gote's promoted Bishop.

The captured piece:
- Leaves the board.
- Loses its promoted status.
- Becomes an unpromoted Bishop.
- Enters Sente's hand.
```

## 6.3 King capture

A King MUST NOT be captured as an ordinary move.

A player wins by checkmating the opposing King, not by capturing it.

Captured Kings MUST NOT enter either player's hand.

A legal position MUST contain exactly one King belonging to each player until the game reaches a terminal outcome.

---

# 7. Promotion rules

## 7.1 Promotion eligibility

A promotable piece may promote when it makes a legal move in which:

- It moves into its owner's promotion zone.
- It moves entirely within its owner's promotion zone.
- It moves out of its owner's promotion zone.

Equivalently, at least one of the source or destination squares must be within the owner's promotion zone.

Passing through a promotion zone during a long sliding move without starting or ending inside it does not qualify.

A dropped piece cannot promote as part of the drop action.

## 7.2 Optional promotion

If promotion is available but not mandatory, the player may choose either:

- Promote.
- Remain unpromoted.

The player's choice MUST be represented explicitly in the move action.

## 7.3 Mandatory promotion

Promotion is mandatory when an unpromoted piece would have no legal future movement if it remained unpromoted.

This includes:

| Piece | Mandatory promotion destination |
|---|---|
| Pawn | Opponent's last rank |
| Lance | Opponent's last rank |
| Knight | Opponent's last two ranks |

For Sente:

- Pawn/Lance must promote on row 0.
- Knight must promote on rows 0 or 1.

For Gote:

- Pawn/Lance must promote on row 8.
- Knight must promote on rows 7 or 8.

## 7.4 Promotion timing

Promotion occurs as part of the completed movement action.

A piece cannot promote independently without moving.

A piece that is already promoted cannot promote again.

---

# 8. Drop rules

A player may drop an unpromoted piece from their hand onto an empty board square.

A drop is a separate action, not a normal movement action.

## 8.1 General drop conditions

A drop MUST satisfy all of the following:

1. The player owns at least one piece of the selected type in their hand.
2. The destination square is empty.
3. The piece is dropped unpromoted.
4. The destination is not a prohibited dead rank.
5. The drop does not violate nifu.
6. The drop does not create prohibited immediate pawn-drop checkmate.
7. The drop does not leave the player's own King in check.

## 8.2 Nifu (二歩)

A player MUST NOT have two unpromoted Pawns on the same file.

Before dropping a Pawn, the engine MUST check the entire destination file.

If an unpromoted Pawn belonging to the dropping player already occupies that file, the drop is illegal.

A promoted Pawn does not count towards nifu.

An opposing Pawn does not count towards nifu.

Only the dropping player's unpromoted Pawns are relevant.

## 8.3 Dead-rank restrictions

A dropped piece MUST have at least one legal future movement square under its unpromoted movement rules.

Therefore:

| Piece | Prohibited destination |
|---|---|
| Pawn | Opponent's last rank |
| Lance | Opponent's last rank |
| Knight | Opponent's last two ranks |

These restrictions are player-relative.

## 8.4 Uchifuzume (打ち歩詰め)

A Pawn MUST NOT be dropped to deliver immediate checkmate.

This is known as uchifuzume.

A Pawn drop is illegal if:

1. The dropped Pawn directly checks the opponent's King.
2. The opponent has no legal response to that check.
3. The position is therefore immediate checkmate.

A Pawn drop that gives check but allows a legal response is permitted, provided all other drop rules are satisfied.

The engine MUST evaluate whether an actual checkmate results, rather than rejecting every Pawn drop that gives check.

## 8.5 Dropped pieces

A dropped piece:

- Is always unpromoted.
- Becomes owned by the player dropping it.
- Cannot be promoted during the drop action.
- May promote during a later qualifying movement.
- Must obey ordinary movement and king-safety rules after being dropped.

## 8.6 Drop responses to check

A drop MAY be used to block an attack against the player's King if the resulting position removes the check.

A drop MUST NOT be permitted if the King remains in check.

---

# 9. King safety and check

## 9.1 Definition of check

A King is in check when an opposing piece attacks its square according to its movement rules.

The engine MUST detect check after every completed legal move.

## 9.2 King safety

A player MUST NOT make a move that leaves their own King in check.

This applies to:

- Normal movements.
- Captures.
- Promotions.
- Drops.
- King movements.

A King MUST NOT move onto an attacked square.

## 9.3 Responding to check

A player whose King is in check MUST make a legal move that removes the check.

Possible responses include:

- Moving the King to a safe square.
- Capturing the attacking piece.
- Blocking the attack with another piece.
- Dropping a piece to block the attack, where legal.

The player MUST NOT ignore an existing check.

## 9.4 Checkmate

Checkmate occurs when:

1. The player to move is in check.
2. No legal move removes that check.

The player delivering checkmate wins immediately.

## 9.5 No legal moves

A player who has no legal moves loses.

This applies whether or not their King is currently in check.

If the King is in check, this is checkmate.

If the King is not in check, this is a no-legal-move loss under the product rules.

There is no chess-style stalemate draw.

## 9.6 Illegal moves

The engine MUST reject illegal actions.

An illegal action MUST NOT:

- Change the board.
- Change either player's hand.
- Change the side to move.
- Increment the completed-move counter.
- Update repetition history.

The player retains the same turn after an invalid action.

---

# 10. Fourfold repetition (千日手)

## 10.1 Repetition condition

A position is repeated when the same position occurs four times during one game.

Three occurrences are insufficient.

Four occurrences are required.

## 10.2 Position identity

Two positions are identical if and only if all of the following match:

1. Every board square contains the same piece type.
2. Every piece has the same owner.
3. Every piece has the same promotion status.
4. Both players have exactly the same pieces in hand, including quantities.
5. The same player is to move.

The following are not part of position identity:

- Move timestamps.
- Clock values.
- Network identifiers.
- Draw-offer state.
- Historical move sequence metadata.
- Repetition counters.

## 10.3 Repetition tracking

The initial position MUST be registered as the first occurrence.

After every completed legal move:

1. Generate the resulting position key.
2. Compare it with previously recorded positions.
3. Record the new occurrence.
4. If the same position has occurred four times, evaluate perpetual-check conditions.
5. Apply the appropriate terminal outcome.

Illegal moves MUST NOT be recorded.

## 10.4 Repetition outcome

When a position occurs four times, evaluate each player's moves within the sequence of moves that produced the four occurrences:

- If neither side's moves were all checks within that sequence, the game is a draw.
- If exactly one side's moves were all checks within that sequence, that player loses.
- If both sides' moves were all checks within that sequence, the game is a sennichite draw. JSA Article 10(1)(5) covers the one-sided case; FESA Article 5.2 makes the fourfold draw unconditional otherwise.

## 10.5 Platform adjudication

The online platform automatically adjudicates fourfold repetition.

It does not require a manual player claim.

The game ends immediately.

The platform does not initiate a replay with reversed player order.

This differs from federation tournament procedures.

---

# 11. Perpetual check

## 11.1 Definition

Perpetual check for fourfold repetition means exactly one side's moves were all checks within the sequence of moves that produced the four occurrences.

The rule prevents a player from using continuous checks to force an otherwise drawn repetition.

## 11.2 Detection

When a position occurs four times, examine all completed moves made by each player within the sequence of moves that produced the four occurrences.

For each player, determine whether every one of their moves in that sequence delivered check to the opposing King.

A move counts as delivering check if the resulting position leaves the opposing King in check.

A single non-checking move by that player breaks the continuous-check condition.

## 11.3 Outcome

If exactly one side's moves were all checks within the sequence of moves that produced the four occurrences:

- That player loses.
- The opponent wins.

This adopts the explicit JSA Article 10(1)(5) loss outcome as the platform's deterministic adjudication rule.

FESA describes continuous-check repetition as prohibited; the explicit loss consequence is taken from the JSA wording.

## 11.4 Interaction with fourfold repetition

Perpetual-check evaluation MUST occur before declaring a normal repetition draw.

The engine MUST NOT automatically declare every fourfold repetition a draw without examining the move history.

---

# 12. Impasse and entering-king situations

## 12.1 v1 policy

Federation-style impasse adjudication is not implemented in v1.

A player entering the opponent's promotion zone with their King does not automatically trigger an impasse procedure.

The game continues under ordinary rules.

The game can still end through:

- Checkmate.
- No legal moves.
- Fourfold repetition.
- Perpetual check.
- Resignation.
- Agreement draw.
- Platform hard deadline.

## 12.2 Explicit deviation

FESA and JSA both contain entering-king or impasse procedures.

They do not use identical rules.

FESA specifies a 27-point declaration system:

- Sente requires at least 28 qualifying points.
- Gote requires at least 27 qualifying points.
- The declarer's King must be in the opponent's camp.
- The declarer's King must not be in check.
- At least ten other pieces must be in the opponent's camp.
- Only qualifying pieces in the opponent's camp and in hand contribute to the declaration.

Rooks and Bishops count for five points; other qualifying non-King pieces count for one.

JSA uses its own declaration and entering-King procedures, including a different point threshold and a 500-move impasse provision.

The v1 implementation MUST NOT accidentally mix these systems.

## 12.3 Future extension

If impasse is added, it MUST be implemented as a separate rules module with:

- A documented FESA or JSA profile.
- Exact declaration eligibility.
- Exact piece-counting rules.
- Exact scoring thresholds.
- Check restrictions.
- Deterministic adjudication.
- Dedicated conformance tests.

---

# 13. Resignation

A player may resign the game.

Resignation immediately awards victory to the opponent.

Resignation MUST:

- End the game.
- Prevent subsequent gameplay actions.
- Preserve the final board state for records.
- Produce an unambiguous terminal result.

Resignation does not require the player to be in check.

The platform may record resignation as a distinct terminal reason.

---

# 14. Draw offers and agreement draws

## 14.1 Platform-specific agreement draws

The platform permits players to offer and accept draws as an online convenience.

This is not a complete reproduction of the FESA agreement-draw restriction.

FESA Article 5.4 limits draw offers and acceptance to the conditions associated with its sennichite provisions.

The platform intentionally permits a broader agreement-draw mechanism.

## 14.2 Offering a draw

A player MAY offer a draw after completing a legal move.

There MUST NOT be more than one outstanding draw offer.

An offer MUST identify the player who initiated it.

## 14.3 Accepting a draw

Only the opponent of the offer-maker may accept an outstanding draw offer.

Acceptance immediately ends the game as a draw.

An unmatched acceptance MUST be rejected.

## 14.4 Declining a draw

The recipient may decline an outstanding offer.

The offer is immediately removed.

An unmatched decline MUST be rejected.

## 14.5 Offer expiration

An outstanding offer expires when:

- The recipient declines it.
- The recipient makes another legal move.
- The offer is accepted.

A rejected offer cannot be repeatedly submitted without a meaningful position change, according to platform policy.

---

# 15. Hard deadline and unfinished games

## 15.1 Platform hard cap

The platform may impose a hard deadline on an unfinished game.

This is a product-level safety mechanism, not a standard Shogi tournament rule.

## 15.2 v1 outcome

If the platform deadline expires while the game remains unfinished:

- The game is declared a draw.
- No material-score tiebreaker is applied.
- No remaining-piece-count tiebreaker is applied.
- No FESA or JSA impasse calculation is performed automatically.

## 15.3 Terminal precedence

A previously committed terminal result takes precedence over a subsequent deadline event.

The platform MUST process events in a deterministic server-authoritative order.

The order of adjudication is:

1. Checkmate or no-legal-move loss after a completed move.
2. Fourfold repetition and perpetual-check adjudication.
3. Resignation.
4. Accepted agreement draw.
5. Platform hard deadline.

If multiple events arrive concurrently, the platform's authoritative event ordering determines which event is committed first.

## 15.4 No material scoring

Shogi v1 does not use material counting to determine the winner at deadline expiry.

A player with more pieces on the board or in hand does not automatically win an unfinished game.

---

# 16. Action model

The engine MUST distinguish between board movements, drops and platform actions.

## 16.1 Normal move

A normal move contains:

- Source square.
- Destination square.
- Promotion decision.

Logical representation:

```text
Move {
    from: u7,
    to: u7,
    promote: bool
}
```

Both square indices MUST be within `0..80`.

A move MUST be validated against:

- Ownership.
- Movement rules.
- Occupancy.
- Path obstruction.
- Capture behaviour.
- Promotion eligibility.
- Mandatory promotion.
- King safety.

## 16.2 Drop action

A drop contains:

- Piece type.
- Destination square.

Logical representation:

```text
Drop {
    piece: PieceType,
    to: u7
}
```

A drop MUST be validated against:

- Hand inventory.
- Destination occupancy.
- Dead-rank restrictions.
- Nifu.
- Uchifuzume.
- King safety.

## 16.3 Resignation action

A resignation ends the game immediately.

## 16.4 Draw offer action

A draw offer creates one outstanding offer.

## 16.5 Draw acceptance action

An acceptance is legal only when an opponent's offer is outstanding.

## 16.6 Draw decline action

A decline is legal only when an opponent's offer is outstanding.

## 16.7 Binary encoding

The numeric action discriminators and byte layouts are product protocol decisions.

The protocol specification MUST define:

- Action discriminator values.
- Integer endianness.
- Square-index representation.
- Piece-type enumeration.
- Boolean representation.
- Payload lengths.
- Invalid payload behaviour.
- Protocol version compatibility.

The implementation MUST NOT infer an action solely from an ambiguous payload length.

Existing global protocol discriminator assignments SHOULD be reused where possible.

---

# 17. Position representation

A valid position consists of:

- Board contents.
- Sente's hand.
- Gote's hand.
- Side to move.

## 17.1 Board contents

There are 81 squares.

Each occupied square stores:

- Piece type.
- Owner.
- Promotion state.

An empty square MUST have no piece owner or promotion state.

## 17.2 Hand representation

Each player's hand stores counts for:

- Rook.
- Bishop.
- Gold General.
- Silver General.
- Knight.
- Lance.
- Pawn.

Kings cannot enter a hand.

Promoted pieces cannot exist in a hand.

Captured promoted pieces MUST be normalized to their unpromoted type.

## 17.3 Position invariants

A valid nonterminal position MUST satisfy:

1. The board contains no more than 81 pieces.
2. Each player has exactly one King.
3. Hand counts are nonnegative.
4. Only valid droppable piece types appear in hands.
5. A piece cannot belong to both players.
6. Every piece has exactly one location.
7. Promoted state is valid for its piece type.
8. The total number of physical pieces across board and hands remains 40.

The global material inventory MUST remain conserved throughout the game.

---

# 18. State transitions

A legal move is applied atomically.

For a normal move:

1. Validate the source piece.
2. Validate ownership.
3. Validate destination.
4. Validate movement geometry.
5. Validate obstruction.
6. Validate capture.
7. Remove the captured piece if present.
8. Convert the captured piece to its unpromoted form.
9. Add the captured piece to the moving player's hand.
10. Move the selected piece.
11. Apply the promotion choice.
12. Verify the moving player's King is safe.
13. Switch the side to move.
14. Evaluate terminal conditions.
15. Update repetition history if the game continues.

For a drop:

1. Validate hand inventory.
2. Validate destination.
3. Validate dead-rank restrictions.
4. Validate nifu.
5. Validate uchifuzume.
6. Remove one piece from the player's hand.
7. Place the unpromoted piece on the board.
8. Verify the player's King is safe.
9. Switch the side to move.
10. Evaluate terminal conditions.
11. Update repetition history if the game continues.

If any validation fails, the entire state transition MUST be rolled back.

---

# 19. Terminal-state definitions

The game has one of the following terminal outcomes:

| Condition | Outcome |
|---|---|
| Sente checkmates Gote | Sente wins |
| Gote checkmates Sente | Gote wins |
| Opponent has no legal moves | Current player wins |
| Player resigns | Opponent wins |
| Fourfold repetition without perpetual check | Draw |
| Player continuously checks during repetition | Checking player loses |
| Agreement draw accepted | Draw |
| Platform hard deadline | Draw |
| Both players satisfy the continuous-check condition | Draw under platform fallback |

Once a terminal result is recorded:

- No further moves are accepted.
- No further drops are accepted.
- No further draw offers are accepted.
- The terminal outcome is immutable.
- The final board position is preserved.

---

# 20. Test and conformance requirements

The implementation MUST provide tests for all gameplay rules.

## 20.1 Board tests

- Board contains exactly 81 squares.
- Correct initial position.
- Sente and Gote orientation.
- Correct piece ownership.
- Correct starting hands.
- Sente moves first.
- Coordinate conversion.
- Traditional notation conversion.
- Index bounds.

## 20.2 Movement tests

Test every piece in every legal direction.

Include:

- Forward movement.
- Backward movement where permitted.
- Orthogonal movement.
- Diagonal movement.
- Sliding movement.
- Blocked sliding movement.
- Knight jumping.
- Friendly-piece obstruction.
- Enemy-piece capture.
- Board-boundary restrictions.

## 20.3 Promotion tests

- Promotion entering the zone.
- Promotion within the zone.
- Promotion leaving the zone.
- Promotion unavailable outside the zone.
- Optional promotion.
- Mandatory Pawn promotion.
- Mandatory Lance promotion.
- Mandatory Knight promotion.
- Gold cannot promote.
- King cannot promote.
- Already-promoted pieces cannot promote again.
- A dropped piece is initially unpromoted.

## 20.4 Capture tests

- Capturing an ordinary piece.
- Capturing a promoted piece.
- Captured piece loses promotion.
- Captured piece changes ownership.
- Captured piece enters the correct hand.
- Captured King is never accepted as a legal action.
- Material inventory remains conserved.

## 20.5 Drop tests

- Drop a Pawn.
- Drop a Lance.
- Drop a Knight.
- Drop a Silver.
- Drop a Gold.
- Drop a Bishop.
- Drop a Rook.
- Drop on occupied square.
- Drop without hand inventory.
- Nifu.
- Nifu with a promoted Pawn on the file.
- Dead-rank Pawn drop.
- Dead-rank Lance drop.
- Dead-rank Knight drop.
- Legal checking Pawn drop.
- Illegal Pawn-drop immediate checkmate.
- Legal defensive drop against check.
- Drop that leaves own King in check.

## 20.6 King-safety tests

- Move King into check.
- Move pinned piece exposing King.
- Ignore existing check.
- Capture checking piece.
- Block sliding check.
- Escape check with King.
- Escape check through a legal drop.
- Checkmate.
- No legal moves without check.

## 20.7 Repetition tests

- Position repeated twice.
- Position repeated three times.
- Position repeated four times.
- Same board with different side to move.
- Same board with different hand inventory.
- Same board with different promotion state.
- Same board with different ownership.
- Fourfold repetition without continuous check.
- Fourfold repetition with one continuous checker.
- Fourfold repetition with both players satisfying the continuous-check condition.
- Illegal moves do not enter repetition history.
- Initial position is counted.

## 20.8 Platform-action tests

- Resignation.
- Draw offer.
- Draw acceptance.
- Draw decline.
- Unmatched acceptance.
- Unmatched decline.
- Multiple outstanding offers rejected.
- Offer expiry after opponent move.
- Hard deadline.
- Terminal-result precedence.
- Actions submitted after game termination.

---

# 21. Reference positions and perft

## 21.1 Software reference data

The `rsshogi` test-data repository provides useful machine-readable reference material:

- SFEN positions.
- Perft expectations.
- Repetition sequences.
- Nifu sequences.
- Pawn-drop-mate sequences.

Reference:
https://docs.rs/crate/rsshogi/latest/source/tests/test_data/README.md

## 21.2 Published start-position perft values

The following values are reported by its perft expectation data:

| Depth | Expected nodes |
|---:|---:|
| 5 | 19,861,490 |
| 6 | 547,581,517 |

The README also reports:

| Depth | Expected nodes |
|---:|---:|
| 4 | 719,731 |

These values are useful implementation checks, subject to matching the reference implementation's conventions.

They are software-project reference data, not federation-issued conformance results.

## 21.3 Additional test material

The following files are relevant:

- `perft_expectations.json`
- `move_sequences.txt`

Reference:
https://docs.rs/crate/rsshogi/latest/source/tests/test_data/perft_expectations.json

https://docs.rs/crate/rsshogi/latest/source/tests/test_data/move_sequences.txt

## 21.4 Research test material

Grimbergen and Muraoka's research, *What Shogi Programs Still Cannot Do: A New Test Set for Shogi*, provides additional test positions.

Reference:
https://www2.teu.ac.jp/gamelab/RESEARCH/gpw2004.pdf

It is research material, not a federation-issued conformance suite.

## 21.5 Test-suite limitations

The project MUST maintain its own hand-verified suite.

External perft counts alone do not verify:

- Repetition adjudication.
- Perpetual check.
- Draw-offer protocol.
- Platform deadlines.
- Impasse exclusions.
- Every illegal drop condition.

---

# 22. Implementation requirements

The engine SHOULD separate the following concerns:

1. Board representation.
2. Piece movement generation.
3. Legal-move filtering.
4. Capture and hand management.
5. Promotion.
6. Drop validation.
7. Check and checkmate detection.
8. Repetition tracking.
9. Perpetual-check detection.
10. Terminal-state adjudication.
11. Online actions.
12. Serialization.

Rules MUST be implemented in one authoritative rules layer.

The client MUST NOT be trusted to determine whether a move is legal.

The server or authoritative game engine MUST validate every action.

All state transitions MUST be deterministic.

---

# 23. Rules explicitly excluded from v1

The following are not implemented as traditional gameplay mechanics in this version:

- FESA-style 27-point impasse declaration.
- JSA entering-King declaration and 500-move impasse procedure.
- Tournament replay after sennichite.
- Tournament-specific clock procedures.
- Federation-specific draw-claim workflow.
- Material-based hard-deadline scoring.

These features MAY be introduced in future rules profiles, but MUST NOT silently change the existing v1 ruleset.

---

# 24. Sources and evidence

## Primary source: FESA

**Federation of European Shogi Associations**

*Laws of Shogi*

Adopted 2017-08-04; amended 2024-09-23.

Official PDF:
https://fesashogi.eu/wp-content/uploads/2025/05/FESA-Rules-ver-2024-09-23.pdf

Official rules page:
https://fesashogi.eu/rules/

Relevant articles:

- Article 1.1: nature of the game.
- Article 2: initial position; Articles 3.3–3.10: movement.
- Articles 3.1–3.2: capture and promotion.
- Article 3.11: drops and restrictions.
- Article 3.12: perpetual check is illegal.
- Articles 5.1–5.4: resignation, sennichite and draws.
- Article 5.3: entering-King declaration and point system.
- Article 12.2: continuation after drawn games.

## Secondary primary source: JSA

**Japan Shogi Association**

*Taikyoku Rules* (対局規則)

Enacted 2024-06-07; revisions/corrections through 2025-10-01.

Official PDF:
https://www.shogi.or.jp/match/taikyoku_rules/taikyoku_rules.pdf

Official rules page:
https://www.shogi.or.jp/match/taikyoku_rules/

Relevant articles:

- Articles 3–5: movement, capture and drops.
- Article 8: repetition and replay procedure.
- Article 9: entering-King and impasse procedures.
- Article 10: foul and loss conditions, including continuous checking.
- Article 10(1)(5): loss for one-sided continuous checking in the repetition sequence.

## Technical reference

`rsshogi` test data:

https://docs.rs/crate/rsshogi/latest/source/tests/test_data/README.md

Grimbergen and Muraoka:

https://www2.teu.ac.jp/gamelab/RESEARCH/gpw2004.pdf

## 24.1 Source-quality limitations

FESA and JSA are issuing-body sources.

The JSA document is Japanese. This specification paraphrases its provisions and is not an official English translation.

The software reference data is not an official federation conformance suite.

The absence of a federation-issued machine-readable test corpus in the reviewed materials does not prove that no such corpus exists.

---

## Discrepancies vs SPEC §22.6

No open discrepancies remain after the §22.6 amendment.

| Clause | what this brief says | status |
|---|---|---|
| SHG-1 | Standard Shogi rules, including drops, promotion, checkmate and no-legal-move loss. | Conforming; no open discrepancy. |
| SHG-2 | Fourfold sennichite; exactly one side's moves all checks within the sequence of moves that produced the four occurrences means that side loses; if both sides did so, the game is a draw. Jishogi/impasse is not implemented (DEC-47). | Conforming to the amended repetition rule; impasse exclusion is the documented v1 simplification. |
| SHG-3 | Row 0 corresponds to traditional rank `a`; row 8 corresponds to rank `i`; file 0 corresponds to traditional file 9. | Conforming. The amendment pins row direction to the traditional rank letters, where the earlier “first mover's back rank” wording left it unstated. |
| SHG-4 | Draw by agreement is allowed as a platform feature, although FESA Article 5.4 forbids agreed draws in competition (GME-6). | Intentional platform delta; no open SPEC discrepancy. |
| SHG-5 | The hard deadline is a platform rule (GME-9); an unfinished game at the deadline is drawn. | Platform-rule classification is clarified by GME-9; no open discrepancy. |

# 25. Final ruleset summary

| Feature | v1 decision |
|---|---|
| Board | 9×9 |
| Players | Sente and Gote |
| First player | Sente |
| Pieces per side | 20 |
| Promotion zone | Three opponent-side ranks |
| Capture | Captured piece enters capturer's hand |
| Capture promotion | Captured piece becomes unpromoted |
| Promotion | Optional or mandatory |
| Drops | Unpromoted pieces |
| Nifu | Prohibited |
| Dead-rank drops | Prohibited |
| Uchifuzume | Prohibited |
| King safety | Mandatory |
| Checkmate | Loss |
| No legal moves | Loss |
| Fourfold repetition | Draw |
| Perpetual check | Checking player loses |
| Impasse | Excluded in v1 |
| Resignation | Supported |
| Agreement draw | Supported as platform feature |
| Hard deadline | Draw |
| Material tiebreaker | None |

**End of Shogi v1 Rules Specification.**
