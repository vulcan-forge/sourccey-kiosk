import { test, expect } from "@playwright/test";
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    let mode = "idle";
    const actions: Record<string, unknown>[] = [];
    Object.assign(window, {
      isTauri: true,
      actions,
      __TAURI_INTERNALS__: {
        invoke: async (
          _command: string,
          { input }: { input: Record<string, unknown> },
        ) => {
          actions.push(input);
          switch (input.op) {
            case "status":
              return {
                protocol: 1,
                mode,
                epoch: "fixture",
                message: "",
                sample:
                  mode !== "idle"
                    ? {
                        pid: 42,
                        control: { actions_enabled: mode === "remote" },
                        capabilities: {
                          base_ready: true,
                          lift_ready: false,
                          arms: {},
                        },
                      }
                    : {},
              };
            case "observe":
              mode = "observe";
              return {};
            case "remote":
              mode = "remote";
              return {};
            case "disarm":
              mode = "observe";
              return {};
            case "local":
              mode = "local";
              return { session: "fresh" };
            case "stop":
              mode = "idle";
              return {};
            case "network":
              return {
                devices: [],
                wifi: [["Workshop", "80", "WPA2"]],
                saved: [],
                ip: "",
              };
            case "pairStatus":
              return {
                environment: "production",
                portal: "app.vulcanrobotics.ai",
              };
            case "pair":
              return {
                environment: "production",
                portal: "app.vulcanrobotics.ai",
                status: "claimed",
              };
            default:
              return {};
          }
        },
      },
    });
  });
});
test("local drive needs confirmation, sends release on blur and cannot resume on reload", async ({
  page,
}) => {
  await page.goto("/robot/");
  await page.getByText("Start local drive").click();
  await page.getByText("Confirm", { exact: true }).click();
  const forward = page.getByRole("button", { name: /Forward/ });
  await expect(forward).toBeEnabled();
  await expect(page.getByText("Lift up")).toBeDisabled();
  await expect(
    page.getByRole("button", { name: "Full calibration" }),
  ).toBeDisabled();
  await forward.hover();
  await page.mouse.down();
  const keys = () =>
    page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string; key: string }[])
        .filter((a) => a.op === "drive")
        .map((a) => a.key),
    );
  await expect.poll(async () => (await keys()).length).toBeGreaterThan(1);
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await expect.poll(async () => (await keys()).at(-1)).toBe("");
  await page.mouse.up();
  await page.getByText("Stop session").click();
  await expect(forward).toHaveCount(0);
  await page.reload();
  await expect(page.getByText("Start local drive")).toBeEnabled();
  await expect(forward).toHaveCount(0);
});
test("touch keyboard edits a network password without persisting it", async ({
  page,
}) => {
  await page.goto("/settings/");
  await page.getByRole("button", { name: /Workshop/ }).click();
  const input = page.getByLabel("Network password");
  await input.click();
  for (const name of ["a", "b", "⌫", "c", "Done"])
    await page.getByRole("button", { name, exact: true }).click();
  await expect(input).toHaveValue("ac");
  await expect(page.getByLabel("Network name")).toHaveValue("Workshop");
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
});
test("offline controls stay disabled", async ({ page }) => {
  await page.addInitScript(() => Object.assign(window, { isTauri: false }));
  await page.goto("/robot/");
  await expect(page.getByText("Start local drive")).toBeDisabled();
  await expect(page.getByText("Full calibration")).toBeDisabled();
});

test("Vulcan pairing submits the app code only through native IPC and clears the input", async ({
  page,
}) => {
  await page.goto("/");
  const code = page.getByLabel("Vulcan pairing code");
  await code.fill("a".repeat(32));
  await page.getByRole("button", { name: "Pair robot", exact: true }).click();
  await expect(
    page.getByText("Paired with app.vulcanrobotics.ai"),
  ).toBeVisible();
  await expect(code).toHaveValue("");
  const pair = await page.evaluate(() =>
    (Reflect.get(window, "actions") as { op: string; name: string }[]).find(
      (a) => a.op === "pair",
    ),
  );
  expect(pair?.name).toBe("a".repeat(32));
  expect(new URL(page.url()).search).toBe("");
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
});

test("observation viewing and workstation action enable are separate kiosk operations", async ({
  page,
}) => {
  await page.goto("/robot/");
  await page
    .getByRole("button", { name: "Start observations", exact: true })
    .click();
  await page.getByRole("button", { name: "Confirm", exact: true }).click();
  await expect(
    page.getByText("Observations are available. Motor actions are disabled."),
  ).toBeVisible();
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).some(
        (a) => a.op === "remote" || a.op === "drive",
      ),
    ),
  ).toBe(false);
  await page
    .getByRole("button", { name: "Start workstation control", exact: true })
    .click();
  await page.getByRole("button", { name: "Confirm", exact: true }).click();
  await page
    .getByRole("button", { name: "Disable workstation actions", exact: true })
    .click();
  await expect(
    page.getByText("Observations are available. Motor actions are disabled."),
  ).toBeVisible();
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).some(
        (a) => a.op === "stop" || a.op === "drive",
      ),
    ),
  ).toBe(false);
});
