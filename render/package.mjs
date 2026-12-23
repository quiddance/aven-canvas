import { readFileSync, writeFileSync } from "node:fs";
const bindings = readFileSync("target/renderer-web/canvas_render.js","utf8");
const wasm = readFileSync("target/renderer-web/canvas_render_bg.wasm","base64");
const html = readFileSync("render/preview.html","utf8")
    .replace("/* BINDINGS */", () => bindings)
    .replace("WASM_BASE64", () => wasm);
writeFileSync("target/folio-preview.html",html);
