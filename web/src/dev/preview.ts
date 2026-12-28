import { mount } from "svelte";
import Preview from "./Preview.svelte";

const target = document.getElementById("app");
if (!target) throw new Error("no #app");
mount(Preview, { target });
