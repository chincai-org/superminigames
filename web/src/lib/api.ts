// The REST calls the shell makes before it opens the gateway (PLAN 3.2).
// Auth is the server's: the browser keeps the `__Host-smg_session` cookie and
// the UI never sees a token (SEC-6). The gateway needs no ticket from a browser
// because the cookie is presented with the upgrade (SEC-7).

export interface Me {
	player_id: string;
	username: string;
	email: string;
}

export interface LoginResponse {
	player_id: string;
	username: string;
}

export class ApiError extends Error {
	constructor(
		readonly status: number,
		readonly code: string,
		message: string,
	) {
		super(message);
		this.name = "ApiError";
	}
}

const base = import.meta.env.VITE_API_BASE ?? "";

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
	const response = await fetch(`${base}${path}`, {
		credentials: "same-origin",
		headers: { "content-type": "application/json", ...(init.headers ?? {}) },
		...init,
	});
	if (!response.ok) {
		let code = "http_error";
		let message = response.statusText;
		// PLAN 3.1: every rejection is the envelope
		// `{"error":{"code":"...","message":"..."}}`; a body-less error keeps
		// the status text (SEC-5).
		try {
			const body = (await response.json()) as {
				error?: { code?: string; message?: string };
			};
			code = body.error?.code ?? code;
			message = body.error?.message ?? message;
		} catch {
			// A body-less error keeps the status text.
		}
		throw new ApiError(response.status, code, message);
	}
	if (
		response.status === 204 ||
		response.headers.get("content-length") === "0"
	) {
		return undefined as T;
	}
	return (await response.json()) as T;
}

export const api = {
	me: () => request<Me>("/api/v1/me"),
	login: (username: string, password: string) =>
		request<LoginResponse>("/api/v1/login", {
			method: "POST",
			body: JSON.stringify({ username, password }),
		}),
	register: (username: string, email: string, password: string) =>
		request<void>("/api/v1/register", {
			method: "POST",
			body: JSON.stringify({ username, email, password }),
		}),
	logout: () => request<void>("/api/v1/logout", { method: "POST" }),
	resendVerification: (email: string) =>
		request<void>("/api/v1/email/resend", {
			method: "POST",
			body: JSON.stringify({ email }),
		}),
	forgotPassword: (email: string) =>
		request<void>("/api/v1/password/forgot", {
			method: "POST",
			body: JSON.stringify({ email }),
		}),
	changePassword: (currentPassword: string, newPassword: string) =>
		request<void>("/api/v1/password/change", {
			method: "POST",
			body: JSON.stringify({ current_password: currentPassword, new_password: newPassword }),
		}),
};
