// Run from the repository root. All browser requests are fulfilled from this worktree.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { crc32, deflateSync } from "node:zlib";

const { chromium } = createRequire(import.meta.url)("playwright");
const output = "target/render-results";
const web = "target/renderer-web";
const assets = {
    "/": ["text/html", Buffer.from("<!doctype html><title>Folio GPU benchmark</title>")],
    "/canvas_render.js": ["text/javascript", readFileSync(web + "/canvas_render.js")],
    "/canvas_render_bg.wasm": ["application/wasm", readFileSync(web + "/canvas_render_bg.wasm")],
};

function png(width, height, data) {
    const uint = n => { const b = Buffer.alloc(4); b.writeUInt32BE(n); return b; };
    const chunk = (id, bytes) => {
        const body = Buffer.concat([Buffer.from(id), bytes]);
        return Buffer.concat([uint(bytes.length), body, uint(crc32(body))]);
    };
    const rows = Buffer.alloc(data.length + height);
    for (let row = 0; row < height; row++) {
        const offset = row * width * 4;
        data.copy(rows, offset + row + 1, offset, offset + width * 4);
    }
    return Buffer.concat([
        Buffer.from("89504e470d0a1a0a", "hex"),
        chunk("IHDR", Buffer.concat([uint(width), uint(height), Buffer.from([8, 6, 0, 0, 0])])),
        chunk("IDAT", deflateSync(rows)), chunk("IEND", Buffer.alloc(0)),
    ]);
}

function checkPixels(index, { name, extent: [w, h] }, pixels) {
    const native = readFileSync(output + "/" + index + ".rgba");
    assert.equal(native.length, 4 * w * h);
    assert.equal(pixels.length, native.length);
    let different = 0, max = 0, sum = 0, painted = 0;
    for (let i = 0; i < pixels.length; i += 4) {
        let delta = 0;
        for (let c = 0; c < 4; c++) {
            const d = Math.abs(native[i + c] - pixels[i + c]);
            delta = Math.max(delta, d);
            sum += d;
        }
        if (native.readUInt32LE(i) !== 0xffeaf2f5) painted++;
        if (delta > 0) different++;
        max = Math.max(max, delta);
        assert.equal(pixels[i+3], 255);
    }
    assert.ok(painted > w*h*0.05 && painted < w*h*0.98, "unexpected coverage for " + name);
    writeFileSync(output + "/" + name + ".png", png(w, h, native));
    if (different) writeFileSync(output + "/" + name + "-web.png", png(w, h, pixels));
    const mae = sum / pixels.length;
    assert.ok(mae < 0.1 && different < w*h*0.01, "review image mismatch for " + name);
    return { different, max, mae };
}

function stats({ frames }) {
    const metric = i => frames.map(f => f[i]).sort((a, b) => a - b);
    const times = metric(4);
    const p = (percent, values = times) => +values[Math.ceil(percent / 100 * values.length) - 1].toFixed(3);
    return { scene95: p(95, metric(2)), submit95: p(95, metric(3)),
        p50: p(50), p95: p(95), p99: p(99), over8: times.filter(t=>t>1000/120).length,
        over16: times.filter(t=>t>1000/60).length };
}

mkdirSync(output, { recursive: true });
const raw = execFileSync("target/release/native", [output], { encoding: "utf8" });
const native = raw.trim().split("\n").map(l => JSON.parse(l));
assert.match(native[0].adapter, /^Metal /);
const browser = await chromium.launch({ headless: true, args: ["--enable-gpu", "--use-angle=metal"] });
const errors = [];
try {
    const page = await browser.newPage();
    page.on("pageerror", e => { errors.push(String(e)); console.error(e); });
    page.on("console", m => {
        if (m.type() === "error") errors.push(m.text());
        if (["error","warning"].includes(m.type())) console.error(m.text());
    });
    await page.route("**/*", route => {
        const url = new URL(route.request().url());
        const asset = url.origin === "https://folio.test" && assets[url.pathname];
        if (!asset) return route.abort();
        const [contentType, body] = asset;
        return route.fulfill({ contentType, body, headers: {
            "Cross-Origin-Opener-Policy": "same-origin", "Cross-Origin-Embedder-Policy": "require-corp",
        }});
    });
    await page.goto("https://folio.test/");
    const info = await page.evaluate(async () => {
        const adapter = await navigator.gpu?.requestAdapter();
        if (!adapter || adapter.info.isFallbackAdapter) throw Error("Hardware WebGPU unavailable");
        const mod = await import("/canvas_render.js");
        await mod.default();
        window.bench = await mod.Benchmark.create();
        const { vendor, architecture, isFallbackAdapter } = adapter.info;
        return { vendor, architecture, isFallbackAdapter, isolated: crossOriginIsolated, cases: bench.cases() };
    });
    assert.equal(info.cases, native.length);
    console.log(native[0].adapter, browser.version(), info);
    const browserRuns = [], summary = [];
    for (const [i, host] of native.entries()) {
        const guest = JSON.parse(await page.evaluate(i => bench.run(i), i));
        assert.equal(guest.name, host.name);
        assert.deepEqual(guest.extent, host.extent);
        assert.deepEqual(guest.frames.map(f=>f.slice(0,2)),host.frames.map(f=>f.slice(0,2)));
        assert.equal(guest.frames.length,120);
        // Readback and transfer are outside the timed region.
        const bytes = await page.evaluate(async () => {
            const data = await bench.pixels();
            let binary = "";
            for (let j = 0; j < data.length; j += 16384)
                binary += String.fromCharCode(...data.subarray(j, j + 16384));
            return btoa(binary);
        });
        const pixel = checkPixels(i,host,Buffer.from(bytes,"base64"));
        const row = { name:host.name, native:stats(host), web:stats(guest), pixel };
        console.log(JSON.stringify(row));
        browserRuns.push(guest);
        summary.push(row);
    }
    assert.deepEqual(errors, []);
    const metadata = { chromium:browser.version(), info, wasmBytes:assets["/canvas_render_bg.wasm"][1].length };
    writeFileSync(output + "/samples.json", JSON.stringify({metadata, native, web:browserRuns}));
    writeFileSync(output + "/summary.json", JSON.stringify({metadata,summary},null,2)+"\n");
} finally {
    await browser.close();
}
