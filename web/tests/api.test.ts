// TEST: T-PRO-8
// REQ: PRO-8, PLAN 3.1
//
// PRO-8/PLAN 3.1: every HTTP rejection is the envelope
// `{"error":{"code":"...","message":"..."}}`, so the shell surfaces the
// server's message (a wrong current password reads as the server's sentence, not
// the status text `Unauthorized`).
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, ApiError } from "../src/lib/api";

afterEach(() => {
	vi.unstubAllGlobals();
});

describe("api error envelope", () => {
	it("t_pro_8_reads_code_and_message_from_the_error_envelope", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn(
				async () =>
					new Response(
						JSON.stringify({
							error: {
								code: "invalid_credentials",
								message: "invalid credentials",
							},
						}),
						{ status: 401, statusText: "Unauthorized" },
					),
			),
		);
		const problem = await api
			.changePassword("wrong", "another one")
			.catch((error: unknown) => error);
		expect(problem).toBeInstanceOf(ApiError);
		expect((problem as ApiError).status).toBe(401);
		expect((problem as ApiError).code).toBe("invalid_credentials");
		expect((problem as ApiError).message).toBe("invalid credentials");
	});

	it("t_pro_8_keeps_the_status_text_when_the_body_is_empty", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn(
				async () =>
					new Response(null, { status: 502, statusText: "Bad Gateway" }),
			),
		);
		const problem = await api.me().catch((error: unknown) => error);
		expect(problem).toBeInstanceOf(ApiError);
		expect((problem as ApiError).message).toBe("Bad Gateway");
	});
});
