// The one gateway connection (PRO-1, PRO-2, PRO-10).
//
// The UI never decodes or encodes a protocol frame: `ClientSession` owns the
// mirror and the premove rule (LAT-4), and every server frame goes through
// `apply_frame`, whose return value is exactly what this call must send back
// (T-LAT-3). A browser authenticates the upgrade with the session cookie, so
// no ticket is fetched here (SEC-6, SEC-7).

import init, { ClientSession } from "../wasm/superminigames_client.js";
import type { Snapshot } from "./types";

let ready: Promise<unknown> | null = null;

async function loadWasm(): Promise<void> {
	ready ??= init();
	await ready;
}

function gatewayUrl(): string {
	const configured = import.meta.env.VITE_WS_URL;
	if (configured) return configured;
	const scheme = location.protocol === "https:" ? "wss:" : "ws:";
	return `${scheme}//${location.host}/ws`;
}

export class Connection {
	readonly session: ClientSession;
	private socket: WebSocket | null = null;
	private pingSentAt = 0;
	private pingTimer: ReturnType<typeof setInterval> | null = null;

	constructor(playerId: string) {
		this.session = new ClientSession(playerId);
	}

	/** Open the gateway and keep it open until `close` (PRO-1, PRO-10). */
	open(
		onFrame: (snapshot: Snapshot) => void,
		onClose: (reason: string) => void,
	): void {
		const socket = new WebSocket(gatewayUrl());
		socket.binaryType = "arraybuffer";
		this.socket = socket;

		socket.addEventListener("open", () => {
			onFrame(this.snapshot());
			this.pingTimer = setInterval(() => this.ping(), 5_000);
		});
		socket.addEventListener("message", (event) => {
			const frame = new Uint8Array(event.data as ArrayBuffer);
			let outgoing: unknown[];
			try {
				outgoing = this.session.apply_frame(frame);
			} catch (error) {
				onClose(`unreadable frame: ${String(error)}`);
				return;
			}
			// A `Pong` is a frame like any other, so the round trip is measured from
			// the reply that arrives first (UIX-4). It is display only (LAT-8).
			if (this.pingSentAt !== 0) {
				this.session.set_rtt_ms(
					Math.max(0, Math.round(performance.now() - this.pingSentAt)),
				);
				this.pingSentAt = 0;
			}
			for (const item of outgoing) {
				this.send(item as Uint8Array);
			}
			onFrame(this.snapshot());
		});
		socket.addEventListener("close", (event) => {
			this.stopTimers();
			onClose(event.reason || `closed (${event.code})`);
		});
		socket.addEventListener("error", () => {
			this.stopTimers();
			onClose("connection failed");
		});
	}

	/** The mirror as the screens paint it (UIX-1 to UIX-7). */
	snapshot(): Snapshot {
		return this.session.snapshot() as Snapshot;
	}

	send(frame: Uint8Array): void {
		if (this.socket?.readyState === WebSocket.OPEN) {
			this.socket.send(frame);
		}
	}

	close(): void {
		this.stopTimers();
		this.socket?.close();
		this.socket = null;
	}

	private ping(): void {
		this.pingSentAt = performance.now();
		this.send(this.session.cmd_ping(Date.now()));
	}

	private stopTimers(): void {
		if (this.pingTimer !== null) {
			clearInterval(this.pingTimer);
			this.pingTimer = null;
		}
	}
}

/** Instantiate the WASM module once, before the first `Connection`. */
export async function initWasm(): Promise<void> {
	await loadWasm();
}

export { ClientSession };
