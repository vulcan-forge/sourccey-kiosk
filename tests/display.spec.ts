import { test, expect } from "@playwright/test";

test("display revisions require a full response after loss of the host", async ({
  page,
}) => {
  await page.addInitScript(() => {
    Object.assign(window, {
      isTauri: true,
      phase: "start",
      __TAURI_INTERNALS__: {
        invoke: async (
          _: string,
          args?: { input?: { op: string; displayRevision?: number } },
        ) => {
          if (args?.input?.op !== "status") throw Error("unavailable");
          const revision = args.input.displayRevision;
          const phase = Reflect.get(window, "phase");
          if (phase === "lost") throw Error("disconnected");
          if (phase === "start" && revision === 1) {
            Reflect.set(window, "ack", true);
            return { unchanged: 1 };
          }
          if (revision !== 0) throw Error("needs a full refresh");
          return {
            displayRevision: phase === "start" ? 1 : 2,
            protocol: 1,
            mode: "idle",
            epoch: "test",
            sample: {
              battery: {
                voltage: 13,
                state_of_charge: phase === "start" ? 75 : 50,
              },
            },
          };
        },
      },
    });
  });
  await page.goto("/");
  const tile = page.getByRole("button", { name: "Open battery details" });
  await expect
    .poll(() => page.evaluate(() => Reflect.get(window, "ack")))
    .toBe(true);
  await expect(tile).toContainText("75%");
  await page.evaluate(() => Reflect.set(window, "phase", "lost"));
  await expect(tile).toContainText("Loading");
  await page.evaluate(() => Reflect.set(window, "phase", "reconnect"));
  await expect(tile).toContainText("50%");
});

test("one update poll shared across Setup and the header, suspended during sleep", async ({
  page,
}) => {
  await page.clock.install();
  await page.addInitScript(() => {
    let count = 0;
    Object.assign(window, {
      isTauri: true,
      updateCount: 0,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command !== "get_update_status") throw Error("unavailable");
          Reflect.set(window, "updateCount", ++count);
          return { state: "idle", message: "Ready" };
        },
      },
    });
  });
  await page.goto("/setup/");
  const calls = () =>
    page.evaluate(() => Reflect.get(window, "updateCount") as number);
  await expect.poll(calls).toBeGreaterThan(0);
  const start = await calls();
  await page.clock.runFor(4100);
  expect(await calls()).toBe(start + 2);
  await page.evaluate(() => {
    document.documentElement.dataset.screenIdle = "true";
    window.dispatchEvent(new Event("sourccey:screen-idle"));
  });
  await page.clock.runFor(30000);
  expect(await calls()).toBe(start + 2);
  await page.evaluate(() => {
    delete document.documentElement.dataset.screenIdle;
    window.dispatchEvent(new Event("sourccey:screen-awake"));
  });
  await expect.poll(calls).toBe(start + 3);
});
