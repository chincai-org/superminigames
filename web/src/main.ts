import { mount } from "svelte";
import App from "./App.svelte";
import { initTheme } from "./lib/theme";
import "./app.css";

// The colour scheme is applied before the first paint so a stored override
// never flashes the OS scheme first.
initTheme();

const app = mount(App, { target: document.getElementById("app")! });

export default app;
