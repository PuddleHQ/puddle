// SPDX-License-Identifier: AGPL-3.0-or-later
// The readout of `watchPage`, which a step gives when it runs out of time, on a page in each state
// it tells apart: one that runs, one whose clock stands still, one whose main thread never returns.
import { expect, test } from "./fixture";
import { watchPage } from "./support";

const PAGE = `<!doctype html><title>stuck</title><p>a page</p>
<script>function spin() { for (;;) {} }</script>`;

test("a page that runs: it answers, and its timers and frames fire", async ({
  page,
}) => {
  await page.setContent(PAGE);
  const watch = await watchPage(page);
  const holds = await watch.readout(
    () => document.querySelector("p")?.textContent,
  );
  // eslint-disable-next-line e2e/awaited-read -- the readout is one report of a page held in one state
  expect(holds).toBe(
    'the page answers; setTimeout(0) fires; requestAnimationFrame fires; it reads "a page"',
  );
});

test("a page whose clock stands still: it answers, but no timer or frame fires", async ({
  page,
}) => {
  await page.setContent(PAGE);
  await page.clock.install({ time: new Date("2026-10-07T12:00:00Z") });
  await page.clock.pauseAt(new Date("2026-10-07T12:00:01Z"));
  const watch = await watchPage(page);
  const holds = await watch.readout(
    () => document.querySelector("p")?.textContent,
  );
  // eslint-disable-next-line e2e/awaited-read -- the readout is one report of a page held in one state
  expect(holds).toBe(
    'the page answers; setTimeout(0) does not fire within 2000 ms; requestAnimationFrame does not fire within 2000 ms; it reads "a page"',
  );
});

test("a page whose main thread never returns: the readout names the function it runs", async ({
  page,
  browserName,
}) => {
  await page.setContent(PAGE);
  const watch = await watchPage(page);
  await page.evaluate(() => {
    setTimeout(() => (window as unknown as { spin: () => void }).spin(), 0);
  });
  const holds = await watch.readout(() => 1);
  if (browserName === "chromium") {
    // eslint-disable-next-line e2e/awaited-read -- the readout is one report of a page held in one state
    expect(holds).toMatch(
      /^the page does not answer within 2000 ms; its main thread is running:\n {4}spin :1:19\n/,
    );
  } else {
    // eslint-disable-next-line e2e/awaited-read -- the readout is one report of a page held in one state
    expect(holds).toBe(
      `the page does not answer within 2000 ms (${browserName} has no debugger to say what it runs)`,
    );
  }
});
