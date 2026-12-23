import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";

const { Viewer, rebase_folio } = createRequire(import.meta.url)("../target/page-tests/pages.js");
const fixture = name => readFileSync(new URL("./fixtures/folio/" + name + ".json", import.meta.url));
const encode = value => Buffer.from(JSON.stringify(value));
const save = viewer => Buffer.from(viewer.saved_page_for_test());

for (const name of ["v1-legacy", "v1", "v2", "v3"]) {
    const input = fixture(name);
    const golden = fixture(name === "v1-legacy" ? "v1" : name);
    const expected = golden.at(-1) === 10 ? golden.subarray(0, -1) : golden;
    const viewer = new Viewer(input);
    const bytes = save(viewer);
    assert.deepEqual(bytes, expected, name);
    const reopened = new Viewer(bytes);
    viewer.free();
    assert.deepEqual(save(reopened), expected, name + " reopened");
    const page = JSON.parse(expected);
    const objects = JSON.parse(reopened.objects());
    assert.deepEqual(objects.map(o => o.id), page.drawing.rectangles.map(r => r.id));
    if (name === "v3") {
        assert.deepEqual(objects.map(o => o.angle), [0.5, 0.5, 0]);
        const lines = JSON.parse(reopened.lines());
        assert.equal(lines.length, 1);
        assert.deepEqual(lines[0].style, page.links["51"].style);
        assert.ok(lines[0].path.length > 0);
    }
    reopened.free();
}

const current = new Viewer(fixture("v2"));
current.pan(40, -20);
const viewport = current.viewport();
const before = save(current);
function reject(input) {
    const original = Buffer.from(input);
    assert.throws(() => new Viewer(input), /Invalid Folio/);
    assert.deepEqual(input, original);
    assert.deepEqual(save(current), before);
    assert.deepEqual(current.viewport(), viewport);
}
reject(fixture("v4"));
reject(Buffer.alloc(0));
reject(fixture("v1-legacy").subarray(0, 80));
for (const damage of [
    page => { page.version = 2; },
    page => { page.drawing.version = 2; },
    page => { page.drawing.connectors[0].start.rect = 99; },
    page => { page.groups[0].members[0] = 99; },
    page => { page.runs["7"][0].end = 2; },
    page => { page.media["30"].source = ""; },
]) {
    const page = JSON.parse(fixture("v3"));
    damage(page);
    reject(encode(page));
}
current.free();

const base = JSON.parse(fixture("checkpoint"));
const [first, second] = base.order.rectangles;
const local = structuredClone(base);
local.notes[first] = "Edited";
const head = structuredClone(base);
head.rectangles[second].origin = [340, 100];
const merged = JSON.parse(Buffer.from(rebase_folio(encode([base, local, head]))));
head.notes[first] = "Edited";
assert.deepEqual(merged, head);
console.log("Wasm Folio page bytes, rejection, viewer geometry and stable references passed.");
