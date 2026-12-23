// Exercise the browser module as a Vite consumer without a dev server or app routes.
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const require = createRequire(import.meta.url);
const { build } = await import(require.resolve("vite"));
const { chromium } = require("playwright");
const root = resolve("target/vite-check");
await mkdir(root, { recursive: true });
await writeFile(resolve(root, "index.html"), `
<canvas width="1280" height="768"></canvas>
<script type="module">
    import init, { Preview } from "../renderer-web/canvas_render.js";
    await init();
    const preview = await Preview.create(document.querySelector("canvas"));
    const initial = preview.draw();
    preview.fit();
    document.body.dataset.counts = [initial, preview.draw()].join(",");
    preview.free();
</script>`);
const bundles = await build({
    root, configFile: false, publicDir: false,
    build: { write: false, target: "esnext" },
});
const assets = new Map([bundles].flat().flatMap(bundle =>
    bundle.output.map(file => ["/" + file.fileName, file.type === "chunk" ? file.code : file.source])
));
const browser = await chromium.launch({ headless: true, args: ["--enable-gpu", "--use-angle=metal"] });
try {
    const page = await browser.newPage();
    const errors = [];
    page.on("pageerror", error => errors.push(String(error)));
    await page.route("**/*", route => {
        const url = new URL(route.request().url());
        const body = assets.get(url.pathname);
        if (url.origin !== "https://folio.test" || !body) {
            errors.push("Unexpected request " + url);
            return route.abort();
        }
        const contentType = url.pathname.endsWith(".wasm") ? "application/wasm"
            : url.pathname.endsWith(".js") ? "text/javascript" : "text/html";
        return route.fulfill({ contentType, body: Buffer.from(body) });
    });
    await page.goto("https://folio.test/index.html");
    await page.waitForSelector("body[data-counts]", { timeout: 10000, state: "attached" })
        .catch(error => { throw new Error(errors.join("\n") || error.message); });
    assert.deepEqual(errors, []);
    assert.equal(await page.locator("body").getAttribute("data-counts"), "40,10000");
    console.log("Bundled WebGPU preview passed at 40 and 10,000 visible cards");
} finally {
    await browser.close();
}
