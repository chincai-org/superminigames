import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vite";

// PLAN section 7: Vite + Svelte, importing the `client` crate compiled to WASM.
// The dev server proxies the REST routes and the gateway so the browser talks to
// one origin, which SEC-6/SEC-7 need for the session cookie and the WS upgrade.
const serverUrl = process.env.VITE_SERVER_URL ?? "http://127.0.0.1:8080";

export default defineConfig({
	plugins: [svelte()],
	server: {
		port: 5173,
		proxy: {
			"/api": { target: serverUrl, changeOrigin: false },
			"/ws": { target: serverUrl.replace(/^http/, "ws"), ws: true },
		},
	},
	// `npm run preview` serves the built UI on one origin with the same proxy: that
	// is the shape the Tauri shell opens (apps/tauri/README.md, DEC-68).
	preview: {
		port: 4173,
		proxy: {
			"/api": { target: serverUrl, changeOrigin: false },
			"/ws": { target: serverUrl.replace(/^http/, "ws"), ws: true },
		},
	},
	build: {
		target: "es2022",
	},
});
