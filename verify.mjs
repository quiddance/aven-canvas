// Run with Node from the canvas workspace. No JS dependencies for the V8 run.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const target = resolve(process.env.CARGO_TARGET_DIR ?? "target");
const wasm = readFileSync(target + "/wasm32-unknown-unknown/release/canvas_replay.wasm");

function native(lines) {
    const result = spawnSync(target + "/release/canvas-replay", [], {
        input: lines.join("\n") + "\n",
        encoding: "utf8",
        maxBuffer: 16 * 1024 * 1024,
    });
    if (result.error) throw result.error;
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trimEnd().split("\n");
}

// This exact driver also runs in a fresh browser page.
async function runWasm({ bytes, lines }) {
    const { instance } = await WebAssembly.instantiate(new Uint8Array(bytes), {});
    const api = instance.exports;
    const encoder = new TextEncoder();
    const decoder = new TextDecoder("utf-8", { fatal: true });
    return lines.map(line => {
        const request = encoder.encode(line);
        const ptr = api.reserve(request.length);
        new Uint8Array(api.memory.buffer, ptr, request.length).set(request);
        const len = api.step();
        // step can grow memory, invalidating previous views.
        return decoder.decode(new Uint8Array(api.memory.buffer, api.response(), len));
    });
}

// Hand-authored v1 document fragments pin the exact wire bytes, including
// numeric spellings and stacking order, independently of either executable.
const original = '{"id":30,"origin":[0.0,0.0],"size":[20.0,10.0]}';
const moved = '{"id":30,"origin":[106.0,60.0],"size":[20.0,10.0]}';
const second = '{"id":20,"origin":[100.0,40.0],"size":[16.0,12.0]}';
const third = '{"id":10,"origin":[106.0,80.0],"size":[18.0,9.0]}';
const link = '{"id":40,"start":{"rect":30,"side":"right"},"end":{"rect":20,"side":"left"}}';
const document = (rects, links = []) =>
    '{"version":1,"rectangles":[' + rects.join(",") + '],"connectors":[' + links.join(",") + "]}";
const empty = document([]);
const connected = document([original, second], [link]);
const before = document([original, second, third], [link]);
const after = document([moved, second, third], [link]);
const snapshot = (document, start, preview = null) => ({
    document, preview, segments: start ? [{ id: 40, start, end: [100, 46] }] : [],
});
const initial = snapshot(before, [20, 5]);
const grabbed = snapshot(before, [20, 5], { id: 30, origin: [0, 0], snapped_to: [null, null] });
const tie = snapshot(before, [126, 65], { id: 30, origin: [106, 60], snapped_to: [10, null] });
const committed = snapshot(after, [126, 65]);
const edit = command => ({ edit: command });
const golden = [
    [{ open: empty }, snapshot(empty)],
    [edit({ rectangle: JSON.parse(original) }), snapshot(document([original]))],
    [edit({ rectangle: JSON.parse(second) }), snapshot(document([original, second]))],
    [edit({ connect: JSON.parse(link) }), snapshot(connected, [20, 5])],
    [edit({ rectangle: JSON.parse(third) }), initial],
    [edit({ begin: [5, 3] }), grabbed],
    // Proposed x=103 is equidistant from 100 and 106. Lower ID 10 wins.
    [edit({ move: [108, 63] }), tie],
    [edit("cancel"), initial],
    [edit({ begin: [5, 3] }), grabbed],
    [edit({ move: [108, 63] }), tie],
    [edit("commit"), committed],
    [edit("undo"), initial],
    [edit("redo"), committed],
    [{ open: after }, committed],
    [edit("undo"), { error: "NoHistory" }],
    [{ open: before.replace('"version":1', '"version":2') }, { error: "UnsupportedVersion" }],
    [edit({ rectangle: JSON.parse(original) }), { error: "DuplicateId" }],
    [edit({ begin: [110, 62] }), snapshot(after, [126, 65], {
        id: 30, origin: [106, 60], snapped_to: [null, null],
    })],
    [edit({ move_on_grid: [[129, 77], 24] }), snapshot(after, [140, 77], {
        id: 30, origin: [120, 72], snapped_to: [null, null],
    })],
    [edit({ move_on_grid: [[-22, -35], 24] }), snapshot(after, [-4, -43], {
        id: 30, origin: [-24, -48], snapped_to: [null, null],
    })],
    [edit("cancel"), committed],
];

// Exercise positive and negative coordinates, half steps, sub-grid noise,
// large camera-independent positions and repeated reloads across both ABIs.
function numericTrace() {
    const requests = [{ open: connected }];
    let seed = 1777;
    const sample = () => {
        seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
        return (seed / 2 ** 32 - 0.5) * 1.9e9;
    };
    const points = [[0.1, -0.1], [1 / 2048, -1 / 2048], [1e-12, -1e-12], [1e9, -1e9]];
    for (let i = 0; i < 128; i++) points.push([sample(), sample()]);
    for (const p of points) {
        requests.push(edit({ begin: [0, 0] }), edit({ move: p }), edit("commit"));
        // Always restart the next run from the same base, even after a no-op.
        requests.push({ open: connected });
    }
    return requests;
}

function compare(label, actual, expected) {
    if (actual === expected) return;
    const a = JSON.parse(actual);
    const b = JSON.parse(expected);
    if (a.document && b.document) {
        assert.deepStrictEqual(JSON.parse(a.document), JSON.parse(b.document), label + " geometry");
    }
    assert.deepStrictEqual(a, b, label + " response");
    assert.equal(actual, expected, label + " byte encoding");
}

async function verify(label, run) {
    const requests = [...golden.map(([request]) => request), ...numericTrace()];
    const lines = requests.map(r => JSON.stringify(r));
    const left = native(lines);
    const right = await run(lines);
    assert.equal(left.length, requests.length);
    assert.equal(right.length, requests.length);
    const fromNative = [];
    const fromWasm = [];
    const saved = [];
    for (let i = 0; i < lines.length; i++) {
        const where = label + " step " + i + " " + lines[i];
        compare(where, right[i], left[i]);
        const result = JSON.parse(left[i]);
        if (i < golden.length) {
            // Keep the canonical document as a byte-exact string. Derived
            // coordinates in the fixture are JS numbers (20 and 20.0 are equal).
            assert.deepStrictEqual(result, golden[i][1], where + " golden");
        } else {
            assert.ok(result.document, where);
            if (requests[i].edit === "commit") {
                const position = JSON.parse(result.document).rectangles[0].origin;
                const input = requests[i - 1].edit.move;
                // This trace starts at zero and stays outside the snap radius.
                // A shared no-op implementation must fail even if both builds agree.
                for (const axis of [0, 1]) {
                    assert.ok(Math.abs(position[axis] - input[axis]) <= 1 / 2048, where);
                    assert.ok(Number.isInteger(position[axis] * 1024), where);
                }
                assert.deepStrictEqual(result.segments[0].start, [position[0] + 20, position[1] + 5], where);
            }
        }
        if (result.document && !result.preview) {
            saved.push(left[i]);
            fromNative.push(JSON.stringify({ open: result.document }));
            fromWasm.push(JSON.stringify({ open: JSON.parse(right[i]).document }));
        }
    }
    const reopenedWasm = await run(fromNative);
    const reopenedNative = native(fromWasm);
    assert.equal(reopenedWasm.length, fromNative.length);
    assert.equal(reopenedNative.length, fromWasm.length);
    for (let i = 0; i < fromNative.length; i++) {
        const where = label + " cross-reload " + i;
        compare(where, reopenedWasm[i], reopenedNative[i]);
        compare(where + " original", reopenedWasm[i], saved[i]);
    }
    console.log(label + " passed: " + golden.length + " golden, " +
        (lines.length - golden.length) + " numeric steps, " + fromNative.length +
        " byte-identical reloads in each direction");
}

await verify("native / " + (process.versions.bun ? "Bun" : "Node") + " WASM",
    lines => runWasm({ bytes: wasm, lines }));
if (process.argv.includes("--chromium")) {
    const { chromium } = createRequire(import.meta.url)("playwright");
    const browser = await chromium.launch({ headless: true });
    try {
        const page = await browser.newPage();
        await verify("native / Chromium WASM",
            lines => page.evaluate(runWasm, { bytes: [...wasm], lines }));
    } finally {
        await browser.close();
    }
}
