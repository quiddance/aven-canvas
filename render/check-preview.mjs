import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const { chromium } = createRequire(import.meta.url)("playwright");
const browser = await chromium.launch({headless:true,args:["--enable-gpu","--use-angle=metal"]});
try {
    const page = await browser.newPage({viewport:{width:1280,height:912}});
    const errors = [];
    page.on("pageerror", e => errors.push(String(e)));
    page.on("console", m => {if (m.type()==="error") errors.push(m.text());});
    await page.route(/^https?:/,route => {
        errors.push("Unexpected network request " + route.request().url());
        return route.abort();
    });
    const built = pathToFileURL(resolve("target/folio-preview.html")).href;
    await page.goto(pathToFileURL(resolve("render/preview.html")).href, {waitUntil:"commit"});
    await page.waitForURL(built, {timeout:10000});
    await page.waitForSelector('canvas[data-visible="40"]', {timeout:10000});
    await page.reload();
    const canvas = page.locator("canvas");
    await page.waitForFunction(() => document.querySelector("canvas").dataset.visible ||
        document.querySelector("#message").textContent.includes("needs"), null, {timeout:10000});
    assert.deepEqual(errors,[]);
    const home = await canvas.getAttribute("data-visible");
    assert.equal(home, "40", await page.locator("#message").textContent());
    await page.screenshot({path:"target/preview.png"});
    const before = await canvas.screenshot();
    const { x,y,width } = await canvas.boundingBox();
    const move = (u,v) => page.mouse.move(x+u*width/1280,y+v*width/1280);
    await move(80,70);
    await page.mouse.down();
    await move(260,180);
    await page.mouse.up();
    const after = await canvas.screenshot();
    assert.ok(!before.equals(after), "drag did not update the scene");
    await page.locator("#fit").click();
    await page.waitForSelector('canvas[data-visible="10000"]');
    await page.locator("#home").click();
    await page.waitForSelector('canvas[data-visible="' + home + '"]');
    assert.ok(after.equals(await canvas.screenshot()), "resetting the camera lost the edit");
    await page.locator("#plus").click();
    await page.waitForFunction(() => document.querySelector("#zoom").textContent==="270%");
    await canvas.focus();
    const zoomed = await canvas.screenshot();
    await page.keyboard.press("ArrowRight");
    assert.ok(!zoomed.equals(await canvas.screenshot()), "keyboard pan did not repaint");
    assert.deepEqual(errors,[]);
    console.log("Source entry, standalone reload, WebGPU surface, drag, fit, home, zoom and no HTTP requests passed");
} finally {
    await browser.close();
}
