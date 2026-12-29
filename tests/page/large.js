// Opens a page of `forklore page` in a real browser, and holds what it shows of a large store
// against what is in it. The store is the one that the test `a_large_store` makes.
//
//   node tests/page/large.js ADDRESS LINES [CHROME]
//
// ADDRESS is http://... of a running `forklore page`, or file://... of a saved one.

const { chromium } = require("playwright-core");

const [address, lines, chrome] = [process.argv[2], Number(process.argv[3]), process.argv[4]];
const [half, most] = [lines / 2, lines / 4];
const n = (number) => number.toLocaleString("en");
const wrong = [];
const expect = (what, found, wanted) => {
  if (found !== wanted) wrong.push(`${what}: ${JSON.stringify(found)}, not ${JSON.stringify(wanted)}`);
};

(async () => {
  const browser = await chromium.launch(chrome ? { executablePath: chrome } : { channel: "chrome" });
  const page = await browser.newPage();
  page.on("pageerror", (error) => wrong.push(`the page: ${error}`));
  const rows = page.locator("#log .line .body");
  const shown = async (text) => {
    const start = Date.now();
    await page.waitForFunction((text) => document.querySelector("#log .line .body")?.textContent === text, text, { timeout: 60000 })
      .catch(() => wrong.push(`${JSON.stringify(text)} is not the first line on the screen`));
    return Date.now() - start;
  };
  const step = async (what, click, first, where) => {
    const start = Date.now();
    await click();
    await shown(first);
    console.log(`${what}: ${Date.now() - start} ms`);
    await page.waitForFunction((where) => document.querySelector("#where").textContent === where, where, { timeout: 10000 })
      .catch(async () => expect(what, await page.locator("#where").textContent(), where));
    expect(`${what}, lines on the screen`, (await rows.count()) <= 1500, true);
  };
  const button = (name) => () => page.getByRole("button", { name, exact: true }).click();
  const machine = (name) => () => page.locator("#tree button").filter({ has: page.locator(`.name[title="${name}"]`) }).click();

  await step("open", () => page.goto(address, { waitUntil: "commit" }), "order 1 paid by card", `1 to 1,500 of ${n(lines)}`);
  expect("the sum", await page.locator("#sum").textContent(), `3 machines, ${n(lines)} lines, every hash and parent checked`);
  await step("next", button("Next"), "order 1501 paid by card", `1,501 to 3,000 of ${n(lines)}`);
  const last = Math.floor((lines - 1) / 1500) * 1500;
  await step("last", button("Last"), `order ${last + 1} paid by card`, `${n(last + 1)} to ${n(lines)} of ${n(lines)}`);

  // The rolled back copy has the first half from the original, and its own is undone.
  await step("a copy", machine("shop-2"), "order 1 paid by card", `1 to 1,500 of ${n(most * 3 - 1)}`);
  await step("only its undone lines", button(`Inherited ${n(half)}`), `order ${half + 1} paid by card`, `1 to 1,500 of ${n(most - 1)}`);
  expect("a note", await page.locator("#log .line .why").first().textContent(), "undone");
  await page.locator("#kinds button").first().click();

  // The other copy ends with one line that is in the store in nine pieces.
  await step("the other copy", machine("shop-3"), "order 1 paid by card", `1 to 1,500 of ${n(half + most + 1)}`);
  await button("Last")();
  await page.waitForFunction(() => document.querySelector("#log .line.long"), null, { timeout: 60000 }).catch(() => wrong.push("no long line"));
  const long = await rows.last().textContent();
  expect("the long line's length", long.length, 1 + 4 * 16384);
  expect("the long line", /^xé+$/.test(long), true);

  const memory = await page.evaluate(() => performance.memory.usedJSHeapSize);
  console.log(`memory of the page: ${Math.round(memory / 1048576)} MiB`);
  await browser.close();
  for (const one of wrong) console.log("WRONG", one);
  console.log(wrong.length ? "failed" : `ok: ${n(lines)} lines`);
  process.exit(wrong.length ? 1 : 0);
})();
