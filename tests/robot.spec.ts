import { test, expect } from "@playwright/test";
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    let mode = "idle",
      hotspot = false,
      savedSSID = "Sourccey",
      savedPassword = "",
      logs = "Fixture: observation host idle";
    let environment = "production",
      customApi = "",
      customPortal = "";
    const network = () => ({
      devices: [],
      wifi: [["Workshop", "80", "WPA2"]],
      saved: [],
      ip: "",
      wifiEnabled: true,
      hotspot: {
        active: hotspot,
        configured: !!savedPassword,
        savedSSID,
        ssid: hotspot ? savedSSID : null,
        uuid: null,
      },
    });
    const env = () => ({
      environment,
      api:
        environment === "local" ? customApi : "https://app.vulcanrobotics.ai",
      portal:
        environment === "local"
          ? customPortal
          : "https://app.vulcanrobotics.ai",
      customApi,
      customPortal,
    });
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
            case "system":
              return {
                ip: "",
                username: "testrobot",
                thermal: { temperature_celsius: null, fan_speed_rpm: null },
                devices: {},
                passwordChanged: false,
              };
            case "calibration":
              return { left: { saved: true }, right: { saved: true } };
            case "network":
              return network();
            case "saveHotspot":
              savedSSID = String(input.name);
              savedPassword = String(input.password);
              return network();
            case "hotspot":
              hotspot = true;
              return network();
            case "wifiMode":
              hotspot = false;
              return network();
            case "hotspotSecret":
              return { password: savedPassword };
            case "join":
            case "activate":
            case "forget":
            case "radio":
              return network();
            case "environmentStatus":
              return env();
            case "environment":
              environment = String(input.name);
              if (input.api) customApi = String(input.api);
              if (input.portal) customPortal = String(input.portal);
              return env();
            case "logs":
              return logs;
            case "clearLogs":
              logs = "";
              return {};
            case "password":
              return {};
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
  const input = page
    .locator("#network")
    .getByLabel("Network password", { exact: true });
  await input.click();
  for (const name of ["a", "b", "⌫", "c", "Done"])
    await page.getByRole("button", { name, exact: true }).click();
  await expect(input).toHaveValue("ac");
  await expect(
    page.locator("#network").getByLabel("Network name", { exact: true }),
  ).toHaveValue("Workshop");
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

test("tap and diagonal manual controls stop on focus loss and never resume after a reload", async ({
  page,
}) => {
  await page.goto("/robot/");
  await page
    .getByRole("button", { name: "Start local drive", exact: true })
    .click();
  await page.getByRole("button", { name: "Confirm", exact: true }).click();
  await page.getByRole("button", { name: "Tap to latch", exact: true }).click();
  await page.getByRole("button", { name: "↖ NW", exact: true }).click();
  const latest = () =>
    page.evaluate(
      () =>
        (Reflect.get(window, "actions") as { op: string; key: string }[])
          .filter((a) => a.op === "drive")
          .at(-1)?.key,
    );
  await expect.poll(latest).toBe("wa");
  await page.waitForTimeout(220);
  await expect.poll(latest).toBe("wa");
  await page
    .getByRole("button", { name: "Battery information", exact: true })
    .click();
  await expect.poll(latest).toBe("");
  const before = await page.evaluate(
    () =>
      (Reflect.get(window, "actions") as { op: string; key: string }[]).filter(
        (a) => a.op === "drive",
      ).length,
  );
  await page.keyboard.press("w");
  await page.waitForTimeout(150);
  expect(
    await page.evaluate(
      (index) =>
        (Reflect.get(window, "actions") as { op: string; key: string }[])
          .filter((a) => a.op === "drive")
          .slice(index)
          .every((a) => a.key === ""),
      before,
    ),
  ).toBe(true);

  await page.getByRole("button", { name: "Close dialog", exact: true }).click();
  await expect.poll(latest).toBe("");
  await page.reload();
  await expect(
    page.getByRole("button", { name: "Start local drive", exact: true }),
  ).toBeEnabled();
  await expect(
    page.getByRole("button", { name: "↖ NW", exact: true }),
  ).toHaveCount(0);
});

test("Home detail dialogs and preserved settings pages work in the local preview", async ({
  page,
}) => {
  await page.goto("/");
  await page
    .getByRole("button", { name: "Open temperature and cooling details" })
    .click();
  await expect(
    page.getByRole("dialog", { name: "Temperature & Cooling" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Close dialog" }).click();
  await page.getByRole("button", { name: "Open network details" }).click();
  await expect(
    page.getByRole("dialog", { name: "Network Settings" }),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: /Workshop/ })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Robot Wi-Fi Router", exact: true }),
  ).toBeVisible();
  await page.getByRole("link", { name: "Open Logs", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Clear Logs", exact: true }),
  ).toBeVisible();
  await page
    .getByRole("link", { name: "Back to Settings", exact: false })
    .click();
  await page
    .getByRole("link", { name: "Open Developer Settings", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Developer Settings", exact: true }),
  ).toBeVisible();
});

test("saved robot Wi-Fi credentials support broadcast, explicit reveal and returning to Wi-Fi", async ({
  page,
}) => {
  await page.goto("/settings/");
  await page
    .getByLabel("Robot Network Name (SSID)", { exact: true })
    .fill("Robot trial network");
  const password = page.getByLabel("Robot Network Password", { exact: true });
  await password.fill("test-network-password");
  await page.getByRole("button", { name: "Done", exact: true }).click();
  await page
    .getByRole("button", { name: "Save Credentials", exact: true })
    .click();
  await expect(password).toHaveValue("");
  const broadcast = page.getByRole("switch", {
    name: "Broadcast Robot Wi-Fi",
    exact: true,
  });
  await broadcast.click();
  await expect(broadcast).toBeChecked();
  await page
    .getByRole("button", { name: "Show robot network password", exact: true })
    .click();
  await expect(password).toHaveValue("test-network-password");
  await expect(password).toHaveAttribute("type", "text");
  await broadcast.click();
  await expect(broadcast).not.toBeChecked();
  await expect(password).toHaveValue("");
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
});

test("custom environment and log controls persist through their native operations", async ({
  page,
}) => {
  await page.goto("/settings/developer/");
  await page.getByRole("button", { name: /Local \/ Custom/ }).click();
  await page
    .getByLabel("Local Portal URL", { exact: true })
    .fill("http://192.168.1.220:3000");
  await page
    .getByLabel("Local API URL", { exact: true })
    .fill("http://192.168.1.220:3000");
  await page.getByRole("button", { name: "Done", exact: true }).click();
  await page
    .getByRole("button", { name: "Save environment", exact: true })
    .click();
  await expect(page.getByRole("status")).toContainText("Environment saved");
  await page.goto("/settings/logs/");
  await expect(page.getByLabel("Service log output")).toContainText("Fixture");
  page.once("dialog", (dialog) => dialog.accept());
  await page.getByRole("button", { name: "Clear Logs", exact: true }).click();
  await expect(page.getByLabel("Service log output")).toHaveText(
    "No logs available.",
  );
});

test("the touch keyboard works inside the header network dialog", async ({
  page,
}) => {
  await page.goto("/");
  await page
    .getByRole("button", { name: "Open network settings", exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Network Settings",
    exact: true,
  });
  await dialog.getByRole("button", { name: /Workshop/ }).click();
  const input = dialog.getByLabel("Network password", { exact: true });
  await input.click();
  for (const name of ["a", "b", "⌫", "c", "Done"])
    await dialog.getByRole("button", { name, exact: true }).click();
  await expect(input).toHaveValue("ac");
  await dialog
    .getByRole("button", { name: "Join network", exact: true })
    .click();
  await expect(input).toHaveValue("");
  const join = await page.evaluate(() =>
    (
      Reflect.get(window, "actions") as {
        op: string;
        name: string;
        password: string;
      }[]
    ).find((a) => a.op === "join"),
  );
  expect(join).toMatchObject({ name: "Workshop", password: "ac" });
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
});
