// The mirror's snapshot, as `crates/client/src/wasm.rs` builds it (PLAN 2.6).
// Every field is read-only here: the UI paints it and never derives a rule,
// a clock or a score of its own (PRO-5, LAT-8).

export interface SeatView {
	player: string;
	name: string;
	ready: boolean;
	host: boolean;
	me: boolean;
}

export interface LobbyConfigView {
	rounds: number;
	roundTimeLimitSecs: number;
	maxAbsentRoundStarts: number;
	filterKind: "allow_list" | "ban_list";
	filterGames: string[];
}

export interface LobbyView {
	lobbyId: string;
	host: string;
	private: boolean;
	settingsLocked: boolean;
	seats: SeatView[];
	config: LobbyConfigView;
}

export interface PublicLobbyView {
	lobbyId: string;
	hostName: string;
	seatsTaken: number;
	maxSeats: number;
	rounds: number;
	roundTimeLimitSecs: number;
}

export interface QueueView {
	state: string;
	waitedSecs: number;
}

export interface MatchFoundView {
	lobbyId: string;
	acceptSecs: number;
}

// PRO-22, RND-15, UIX-4: the countdown before a slot starts. It arrives before
// `RoundStarting` and is replaced by it, so a screen shows it only while the
// slot is still coming.
export interface RoundCountdownView {
	roundIndex: number;
	startsInSecs: number;
}

export interface PointsView {
	player: string;
	points: number;
}

export interface RoundView {
	index: number;
	gameId: string;
	gameName: string;
	timeLimitSecs: number;
	isParticipant: boolean;
	participants: string[];
	clocksMs: number[] | null;
	sideToMove: number | null;
	isMyTurn: boolean | null;
	firstMovePending: boolean | null;
	mySeat: number | null;
	lastControl: string | null;
	placements: { player: string; place: number }[];
	points: PointsView[];
	forfeit: string[];
	skip: string | null;
}

export interface RankView {
	player: string;
	rank: number;
	totalPoints: number;
	standing: string;
}

export interface PresenceView {
	player: string;
	status: string;
}

export interface ServerErrorView {
	code: string;
	message: string;
}

export interface Snapshot {
	playerId: string;
	phase: string | null;
	meSeat: number | null;
	lobby: LobbyView | null;
	lobbyCode: string | null;
	publicLobbies: PublicLobbyView[];
	queue: QueueView;
	matchFound: MatchFoundView | null;
	countdown: RoundCountdownView | null;
	round: RoundView | null;
	totals: PointsView[];
	ranking: RankView[];
	presence: PresenceView[];
	rttMs: number | null;
	lastError: ServerErrorView | null;
	lobbyClosed: string | null;
	premove: Uint8Array | null;
}
