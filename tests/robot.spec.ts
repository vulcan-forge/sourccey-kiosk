import { test, expect } from "@playwright/test";
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    let mode = sessionStorage.getItem("fixtureMode") ?? "idle",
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
    let audio = {
      session_id: "audio-session",
      playback_allowed: true,
      microphone_allowed: true,
      playback_enabled: false,
      microphone_enabled: false,
      executor_available: true,
      execution_fenced: false,
      microphone_connected: true,
      speaker_connected: true,
      capturing: false,
      playing: false,
      volume_supported: true,
      volume_percent: 50,
      capabilities: { independent_switches: true, continuous_listening: true },
    };
    const actions: Record<string, unknown>[] = [];
    Object.assign(window, {
      isTauri: true,
      actions,
      controlOwner: null,
      liftReady: true,
      actionsReady: true,
      __TAURI_INTERNALS__: {
        invoke: async (
          command: string,
          { input, idle }: { input?: Record<string, unknown>; idle?: boolean },
        ) => {
          if (command === "set_screen_idle") {
            actions.push({ op: "screenIdle", idle });
            if (idle && Reflect.get(window, "delayScreenDim")) {
              await new Promise<void>((resolve) =>
                Object.assign(window, { finishScreenDim: resolve }),
              );
            }
            return {
              hardware_dimmed:
                Reflect.get(window, "screenDimmingAvailable") !== false,
              restored: true,
            };
          }
          if (!input) return {};
          actions.push(input);
          switch (input.op) {
            case "audioTest":
              return input.direction === "playback"
                ? { played: true }
                : { level: -22 };
            case "audioStatus":
              if (Reflect.get(window, "audioFailure"))
                throw Error("Audio service disconnected");
              return Reflect.get(window, "audioState") ?? audio;
            case "audioDirection":
              if (Reflect.get(window, "audioChangeFailure"))
                throw Error("Audio request failed");
              audio = {
                ...audio,
                [input.direction + "_enabled"]: input.enabled,
                capturing:
                  input.direction === "microphone" && !input.enabled
                    ? false
                    : audio.capturing,
              };
              return audio;
            case "audioVolume":
              if (Reflect.get(window, "audioChangeFailure"))
                throw Error("Mixer readback failed");
              audio = {
                ...audio,
                volume_percent:
                  Math.floor(Number(input.volume_percent) / 2) * 2,
              };
              return audio;
            case "status":
              if (Reflect.get(window, "statusFailure")) throw Error("offline");
              if (Reflect.get(window, "hardwareSample"))
                return {
                  protocol: 1,
                  mode,
                  epoch: "fixture",
                  message: "",
                  sample: Reflect.get(window, "hardwareSample"),
                };
              return {
                protocol: 1,
                pair_prompt: Reflect.get(window, "pairPrompt"),
                mode,
                epoch: sessionStorage.getItem("fixtureEpoch") ?? "fixture",
                ...(sessionStorage.getItem("nativeHost")
                  ? {
                      runtime: { implementation: "native", version: "0.1.0" },
                      untorque_available:
                        mode === "observe" &&
                        sessionStorage.getItem("nativeHost") === "maintenance",
                      maintenance_available: true,
                      maintenance_handoff: true,
                      qa_sections: ["lidar", "wheels"],
                    }
                  : {}),
                message: "",
                sample:
                  mode !== "idle"
                    ? {
                        pid: 42,
                        control: {
                          actions_enabled:
                            mode === "remote" &&
                            Reflect.get(window, "actionsReady"),
                          owner: Reflect.get(window, "controlOwner"),
                          drivers: Reflect.get(window, "drivers"),
                        },
                        capabilities: {
                          connector: Reflect.get(window, "profile"),
                          command_expiry: true,
                          stop_motion: true,
                          base_ready: true,
                          lift_ready: Reflect.get(window, "liftReady"),
                          arms: {},
                        },
                      }
                    : {},
              };
            case "observe":
              mode = "observe";
              sessionStorage.setItem("fixtureMode", mode);
              Object.assign(window, { controlOwner: null });
              return {};
            case "remote":
              mode = "remote";
              sessionStorage.setItem("fixtureMode", mode);
              Object.assign(window, { controlOwner: null });
              return { session: "fresh" };
            case "disarm":
              mode = "observe";
              sessionStorage.setItem("fixtureMode", mode);
              Object.assign(window, { controlOwner: null });
              return {};
            case "local":
              mode = "local";
              return { session: "fresh" };
            case "stop":
              mode = "idle";
              sessionStorage.setItem("fixtureMode", mode);
              Object.assign(window, { controlOwner: null });
              return {};
            case "deviceStats":
              Reflect.set(
                window,
                "deviceReads",
                (Reflect.get(window, "deviceReads") ?? 0) + 1,
              );
              return Reflect.get(window, "deviceSample");
            case "system":
              return {
                ip: Reflect.get(window, "networkData")?.ip ?? "",
                username: "testrobot",
                thermal: { temperature_celsius: null, fan_speed_rpm: null },
                devices: Reflect.get(window, "hardwareDevices") ?? {},
                passwordChanged: false,
              };
            case "calibration":
              return { left: { saved: true }, right: { saved: true } };
            case "network":
              if (Reflect.get(window, "pauseWifi")) {
                await new Promise<void>((resolve) =>
                  Object.assign(window, { finishWifi: resolve }),
                );
              }
              return { ...network(), ...Reflect.get(window, "networkData") };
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
            case "robotCode":
              if (input.name === "start")
                return { code: "ABCD1234EF56", expiresIn: 300 };
              if (input.name === "poll") return { check: "DEF012" };
              if (input.name !== "confirm" || input.check !== "DEF012")
                throw Error();
              return {
                environment: "production",
                portal: "app.vulcanrobotics.ai",
                status: "claimed",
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
test("one action button enables drive, sends release on blur and keeps observations on stop", async ({
  page,
}) => {
  await page.goto("/robot/");
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  const forward = page.getByRole("button", { name: /Forward/ });
  await expect(forward).toBeEnabled();
  await expect(page.getByText("Lift up")).toBeEnabled();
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
  await page.getByRole("button", { name: "Stop Robot", exact: true }).click();
  await expect(forward).toHaveCount(0);
  await page.reload();
  await expect(
    page.getByRole("button", { name: "Start Robot", exact: true }),
  ).toBeEnabled();
  await expect(forward).toHaveCount(0);
});
test("network summaries keep long addresses in adapter details", async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 480 });
  const ipv6 = "2001:db8:1234:5678:9abc:def0:1234:5678";
  const mac = "02:00:00:00:00:01";
  await page.addInitScript(
    ({ ipv6, mac }) =>
      Object.assign(window, {
        networkData: {
          ip: ipv6 + " 192.0.2.7",
          devices: [
            ["wlan0", "wifi", "connected", "Workshop"],
            ["eth0", "ethernet", "disconnected", ""],
          ],
          addresses: {
            wlan0: { mac, ips: ["192.0.2.7", ipv6] },
            eth0: { mac: "02:00:00:00:00:02", ips: [] },
          },
        },
      }) && true,
    { ipv6, mac },
  );
  await page.goto("/settings/network/");
  const summary = page.locator("#network");
  await expect(summary).toContainText("192.0.2.7");
  await expect(summary).not.toContainText(ipv6);
  await expect(summary).not.toContainText(mac);
  await page.screenshot({ path: test.info().outputPath("summary.png") });
  await summary.getByRole("button", { name: "Network details" }).click();
  const dialog = page.getByRole("dialog");
  const wifi = dialog.locator("section").filter({ hasText: "wlan0" });
  await expect(wifi).toContainText(mac);
  await expect(wifi).toContainText(ipv6);
  await expect(dialog.getByText("02:00:00:00:00:02")).toBeVisible();
  await page.screenshot({ path: test.info().outputPath("details.png") });
  expect(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true,
  );
  await dialog.getByRole("button", { name: "Close dialog" }).click();
  const quick = page.getByRole("button", { name: "Open network settings" });
  await expect(quick).toContainText("192.0.2.7");
  await expect(quick).not.toContainText(ipv6);
  await quick.click();
  await dialog.getByRole("button", { name: "View network details" }).click();
  await expect(wifi).toContainText(mac);
  await dialog.getByRole("button", { name: "Back" }).click();
  await expect(dialog).not.toContainText(mac);
});

test("touch keyboard edits a network password without persisting it", async ({
  page,
}) => {
  await page.goto("/settings/network/");
  await page.getByRole("button", { name: /^Wi-Fi / }).click();
  await page.getByRole("button", { name: /Workshop/ }).click();
  const input = page
    .getByRole("dialog")
    .getByLabel("Network password", { exact: true });
  await expect(input).toHaveAttribute("type", "password");
  await input.click();
  await page.getByRole("button", { name: "a", exact: true }).click();
  await page.getByRole("button", { name: "Show network password" }).click();
  await expect(input).toHaveAttribute("type", "text");
  await expect(input).toHaveValue("a");
  for (const name of ["b", "⌫", "c", "Done"])
    await page.getByRole("button", { name, exact: true }).click();
  await page.getByRole("button", { name: "Hide network password" }).click();
  await expect(input).toHaveAttribute("type", "password");
  await expect(input).toHaveValue("ac");
  await expect(page.getByRole("dialog")).toContainText("Workshop");
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
});
test("Studio part grants require selection for the current host", async ({ page }) => {
  await page.goto("/robot/");
  await page.evaluate(() => sessionStorage.setItem("fixtureMode","observe"));
  await page.addInitScript(() => {
    Reflect.set(window,"profile",{version:1,device:"bench",boot:"session",revision:"one",parts:["base","lift"]});
  });
  await page.reload();
  const base=page.getByRole("checkbox",{name:"Base"});
  await expect(base).not.toBeChecked();
  await base.check();
  await page.evaluate(()=>Reflect.set(window,"profile",{version:1,device:"bench",boot:"next",revision:"one",parts:["base","lift"]}));
  await expect(base).not.toBeChecked();
  await page.getByRole("checkbox",{name:"Lift"}).check();
  await page.getByRole("button",{name:"Start Robot",exact:true}).click();
  await expect.poll(()=>page.evaluate(()=>Reflect.get(window,"actions").find((x:{op:string})=>x.op==="remote"))).toMatchObject({studioParts:["lift"],studioBoot:"next"});
});

test("connector limits touchscreen axes and reports Studio access", async ({page}) => {
  await page.goto("/robot/");
  await page.evaluate(() => Reflect.set(window, "profile",
    {version:1,device:"bench",boot:"session",revision:"one",parts:["base"]}));
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  await expect(page.getByRole("group", {name:"Studio access"})).toContainText("Base · Ready");
  await expect(page.getByText("Lift up")).toBeDisabled();
  await page.evaluate(() => Reflect.set(window, "drivers", {base:"lan"}));
  await expect(page.getByRole("group", {name:"Studio access"})).toContainText("Base · Studio");
  await expect(page.getByText("Remote driver active. Wait for release.")).toBeVisible();
});

test("offline controls stay disabled", async ({ page }) => {
  await page.addInitScript(() => Object.assign(window, { isTauri: false }));
  await page.goto("/robot/");
  await expect(
    page.getByRole("button", { name: "Start Robot", exact: true }),
  ).toBeDisabled();
  await expect(page.getByText("Advanced robot settings")).toHaveCount(0);
  await page.locator(".robot-logs > summary").click();
  await expect(page.getByLabel("Robot service log output")).toHaveText(
    "Start Robot for logs",
  );
});

test("developer maintenance links to the guided calibration without starting a job", async ({
  page,
}) => {
  await page.goto("/settings/developer/");
  await page.evaluate(() => sessionStorage.setItem("fixtureMode", "observe"));
  await page.reload();
  await page.getByText("Robot maintenance", { exact: true }).click();
  await expect(
    page.getByRole("link", { name: "Calibration guide" }),
  ).toHaveAttribute("href", "/robot/calibrate/");
  await expect(
    page.getByRole("button", { name: "Stop robot host", exact: true }),
  ).toBeEnabled();
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).some((action) =>
        ["remote", "stop", "calibrate", "full", "untorque"].includes(action.op),
      ),
    ),
  ).toBe(false);
});

test("native torque release requires an unchanged confirmation with actions off", async ({
  page,
}) => {
  await page.goto("/settings/developer/");
  await page.evaluate(() => {
    sessionStorage.setItem("nativeHost", "maintenance");
    sessionStorage.setItem("fixtureMode", "observe");
  });
  await page.reload();
  await page.getByText("Robot maintenance", { exact: true }).click();
  const release = page.getByRole("button", { name: "Release arm torque" });
  await expect(
    page.getByRole("button", { name: "Stop robot host" }),
  ).toHaveCount(0);
  await release.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("Support both arms");
  const confirm = dialog.getByRole("button", { name: "Confirm" });
  await expect(confirm).toBeEnabled();
  await page.evaluate(() => sessionStorage.setItem("fixtureEpoch", "changed"));
  await expect(confirm).toBeDisabled();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await release.click();
  await confirm.click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        Reflect.get(window, "actions").filter((a: { op: string }) =>
          ["untorque", "remote", "stop", "drive"].includes(a.op),
        ),
      ),
    )
    .toEqual([{ op: "untorque", confirmed: true, epoch: "changed" }]);
});

test("native sensor tests remain available when motor maintenance is disabled", async ({
  page,
}) => {
  await page.goto("/settings/qa/");
  await page.evaluate(() => {
    sessionStorage.setItem("fixtureMode", "observe");
    sessionStorage.setItem("nativeHost", "observe");
  });
  await page.reload();
  await expect(page.getByText(/Motor maintenance is disabled/)).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Run QA", exact: true }),
  ).toBeDisabled();
  await page.locator(".qa-individual summary").click();
  await expect(
    page.getByRole("button", { name: "Test Wheels" }),
  ).toBeDisabled();
  await expect(page.getByRole("button", { name: "Test LiDAR" })).toBeEnabled();
});

test("home pairing automatically confirms a redeemed code", async ({
  page,
}) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Pair robot", exact: true }).click();
  await expect(page.getByLabel("Vulcan pairing code")).toHaveCount(0);
  await expect(page.getByText("ABCD-1234-EF56")).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Confirm pairing" }),
  ).toHaveCount(0);
  await expect(
    page.getByText("Paired with app.vulcanrobotics.ai"),
  ).toBeVisible();
  await expect(page.getByText("DEF012")).toHaveCount(0);
});
test("General shows a robot code without a reverse pairing form", async ({
  page,
}) => {
  await page.goto("/settings/");
  await expect(
    page.getByRole("heading", { name: "Pair robot", exact: true }),
  ).toBeVisible();
  await expect(page.getByLabel("Vulcan pairing code")).toHaveCount(0);
  await page.getByRole("button", { name: "Show pairing code" }).click();
  await expect(page.getByText("ABCD-1234-EF56")).toBeVisible();
});
test("a local prompt opens once on Home", async ({ page }) => {
  await page.addInitScript(() =>
    Object.assign(window, { pairPrompt: "prompt-1" }),
  );
  await page.goto("/");
  await expect(page.getByText("ABCD-1234-EF56")).toBeVisible();
  await page.getByRole("button", { name: "Close dialog" }).click();
  await page.reload();
  await expect(page.getByText("Welcome back.")).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});
test("pairing requests stay hidden during control", async ({ page }) => {
  await page.goto("/");
  await page.evaluate(() => sessionStorage.setItem("fixtureMode", "remote"));
  await page.addInitScript(() =>
    Object.assign(window, { pairPrompt: "prompt-1" }),
  );
  await page.reload();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          Reflect.get(window, "actions").filter(
            (a: { op: string }) => a.op === "status",
          ).length,
      ),
    )
    .toBeGreaterThan(1);
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("Robot has one action toggle and live logs, and stopping preserves observations", async ({
  page,
}) => {
  await page.goto("/robot/");
  await page.evaluate(() => sessionStorage.setItem("fixtureMode", "observe"));
  await page.reload();
  const start = page.getByRole("button", {
    name: "Start Robot",
    exact: true,
  });
  await expect(start).toBeEnabled();
  await expect(page.getByLabel("Robot service log output")).toHaveCount(0);
  await expect(page.locator(".robot-logs")).not.toHaveAttribute("open");
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).some(
        (action) => action.op === "logs",
      ),
    ),
  ).toBe(false);
  await page.locator(".robot-logs > summary").click();
  await expect(page.getByLabel("Robot service log output")).toContainText(
    "Fixture:",
  );
  const clear = page
    .locator(".robot-logs")
    .getByRole("button", { name: "Clear logs" });
  await expect(clear).toHaveText("Clear logs");
  await clear.click();
  await expect(clear).toBeDisabled();
  await expect(page.getByLabel("Robot service log output")).toHaveText(
    "No new logs",
  );
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /Forward/ })).toHaveCount(0);
  await start.click();
  const stop = page.getByRole("button", { name: "Stop Robot", exact: true });
  await expect(stop).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByText("Robot started", { exact: true })).toBeVisible();
  const main = await page.locator(".robot-controls").boundingBox();
  const controls = await page
    .getByRole("region", { name: "Manual robot controls" })
    .boundingBox();
  expect(controls!.y).toBeGreaterThanOrEqual(main!.y + main!.height);
  await expect(
    page.locator(".robot-action-bar").getByRole("button"),
  ).toHaveCount(1);
  await stop.click();
  await expect(start).toBeEnabled();
  await expect(page.getByText("Robot stopped", { exact: true })).toBeVisible();
  await page.reload();
  await expect(start).toBeEnabled();
  await expect(page.getByLabel("Robot service log output")).toHaveCount(0);
  await page.locator(".robot-logs > summary").click();
  await expect(page.getByLabel("Robot service log output")).toContainText(
    "Fixture:",
  );
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).some((a) =>
        ["stop", "local", "drive", "observe"].includes(a.op),
      ),
    ),
  ).toBe(false);
});

test("arrow keys and lift keys stop on release, and unavailable axes stay disabled", async ({
  page,
}) => {
  await page.goto("/robot/");
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  await expect(page.getByRole("button", { name: /Forward/ })).toBeEnabled();
  const latest = () =>
    page.evaluate(
      () =>
        (Reflect.get(window, "actions") as { op: string; key: string }[])
          .filter((a) => a.op === "drive")
          .at(-1)?.key,
    );
  await page.keyboard.down("ArrowUp");
  await expect.poll(latest).toBe("w");
  await page.keyboard.down("ArrowLeft");
  await expect.poll(latest).toBe("wa");
  await page.keyboard.up("ArrowLeft");
  await page.keyboard.up("ArrowUp");
  await expect.poll(latest).toBe("");
  for (const [key, command] of [
    ["PageUp", "q"],
    ["PageDown", "e"],
  ]) {
    await page.keyboard.down(key);
    await expect.poll(latest).toBe(command);
    await page.keyboard.up(key);
    await expect.poll(latest).toBe("");
  }
  await page.evaluate(() => Object.assign(window, { liftReady: false }));
  await expect(
    page.getByRole("button", { name: "Lift up", exact: true }),
  ).toBeDisabled();
  await page.keyboard.press("PageUp");
  await expect.poll(latest).toBe("");
});

test("shared drivers pause the touchscreen until release without stopping the robot", async ({
  page,
}) => {
  await page.goto("/robot/");
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  const forward = page.getByRole("button", { name: /Forward/ });
  await expect(forward).toBeEnabled();
  await page.evaluate(() =>
    Object.assign(window, { drivers: { base: "lan", left: "cloud" } }),
  );
  await expect(
    page.getByText("Remote driver active. Wait for release."),
  ).toBeVisible();
  await expect(forward).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "Stop Robot", exact: true }),
  ).toBeEnabled();
  await page.evaluate(() => Object.assign(window, { drivers: {} }));
  await expect(forward).toBeEnabled();
});

test("workstation ownership hides manual input until an explicit stop and start", async ({
  page,
}) => {
  await page.goto("/robot/");
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  await expect(page.getByRole("button", { name: /Forward/ })).toBeEnabled();
  await page.evaluate(() => Object.assign(window, { controlOwner: "cloud" }));
  await expect(
    page.getByText("The workstation owns this session.", { exact: false }),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: /Forward/ })).toHaveCount(0);
  await page.keyboard.press("ArrowUp");
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).some(
        (a) => a.op === "drive",
      ),
    ),
  ).toBe(false);
  await page.getByRole("button", { name: "Stop Robot", exact: true }).click();
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  await expect(page.getByRole("button", { name: /Forward/ })).toBeEnabled();
});

test("tap and diagonal manual controls stop on focus loss and never resume after a reload", async ({
  page,
}) => {
  await page.goto("/robot/");
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  await page
    .getByText("Drive options · Medium · Hold to drive", { exact: true })
    .click();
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
    page.getByRole("button", { name: "Stop Robot", exact: true }),
  ).toBeEnabled();
  await expect(
    page.getByRole("button", { name: "↖ NW", exact: true }),
  ).toHaveCount(0);
});

test("compact Home keeps its overview visible and removes redundant actions", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1024, height: 600 });
  await page.goto("/");
  await expect(
    page.getByRole("heading", { name: "Welcome back." }),
  ).toBeVisible();
  await expect(
    page.getByRole("link", { name: "Robot controls →" }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("link", { name: /Secure your robot/ }),
  ).toHaveAttribute("href", "/settings/#password");
  await expect(page.locator("main > .strip")).toHaveCount(0);
  await expect(
    page.getByRole("heading", { name: "Pair robot", exact: true }),
  ).toHaveCount(0);
  await expect(page.getByText("About this kiosk", { exact: true })).toHaveCount(
    0,
  );
  await expect(page.getByText("Software updates", { exact: true })).toHaveCount(
    0,
  );
  const overview = await page.locator(".welcome-panel").boundingBox();
  expect(overview!.y + overview!.height).toBeLessThan(400);
  const sidebar = await page
    .getByRole("navigation", { name: "Main" })
    .boundingBox();
  expect(sidebar!.width).toBeLessThan(200);
  const buttons = await page.locator(".header-status button").all();
  const sizes = await Promise.all(
    buttons.map((button) => button.boundingBox()),
  );
  expect(buttons).toHaveLength(3);
  await expect(buttons[0]).toHaveAccessibleName("Device stats");
  await expect(buttons[1]).toHaveAccessibleName("Battery information");
  await expect(buttons[2]).toHaveAccessibleName("Open network settings");
  expect(sizes[0]!.x).toBeLessThan(sizes[1]!.x);
  expect(sizes[1]!.x).toBeLessThan(sizes[2]!.x);
  expect(sizes[0]!.height).toBeGreaterThanOrEqual(44);
  expect(sizes[0]!.height).toBe(sizes[1]!.height);
  expect(sizes[0]!.width).toBe(sizes[1]!.width);
});

for (const viewport of [
  { width: 1024, height: 600 },
  { width: 800, height: 480 },
]) {
  test(`header dialogs fit and keep Close reachable at ${viewport.width}×${viewport.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await page.goto("/");
    await page
      .getByRole("button", { name: "Battery information", exact: true })
      .click();
    const battery = page.getByRole("dialog", {
      name: "Battery Information",
      exact: true,
    });
    await expect(
      battery.getByText("Rated capacity", { exact: true }),
    ).toBeVisible();
    await battery.getByRole("button", { name: "Close dialog" }).click();
    await page
      .getByRole("button", { name: "Open network settings", exact: true })
      .click();
    const network = page.getByRole("dialog", {
      name: "Network Settings",
      exact: true,
    });
    await network.getByRole("button", { name: "Other network" }).click();
    await expect(
      network.getByLabel("Network name", { exact: true }),
    ).toBeVisible();
    const before = await network
      .getByRole("button", { name: "Close dialog" })
      .boundingBox();
    await network.locator(".modal-body").evaluate((element) => {
      element.scrollTop = element.scrollHeight;
    });
    const after = await network
      .getByRole("button", { name: "Close dialog" })
      .boundingBox();
    expect(after).toEqual(before);
    const bounds = await network.boundingBox();
    expect(bounds!.y).toBeGreaterThanOrEqual(0);
    expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(viewport.height);
    const password = network.getByLabel("Network password", { exact: true });
    await password.click();
    await expect(password).toBeInViewport({ ratio: 1 });
    await expect(
      network.getByRole("button", { name: "Close dialog" }),
    ).toBeInViewport({ ratio: 1 });
    await network.getByRole("button", { name: "Done", exact: true }).click();
    await network.getByRole("button", { name: "Close dialog" }).click();
    await expect(
      page.getByRole("button", { name: "Open network settings", exact: true }),
    ).toBeFocused();
  });
}

test("Home detail dialogs and preserved settings pages work in the local preview", async ({
  page,
}) => {
  await page.goto("/");
  await page
    .getByRole("button", { name: "Open device performance and thermals" })
    .click();
  await expect(
    page.getByRole("dialog", { name: "Device performance" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Close dialog" }).click();
  await page.getByRole("button", { name: "Open network details" }).click();
  await expect(
    page.getByRole("dialog", { name: "Network Settings" }),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: /Workshop/ })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await page
    .getByRole("navigation", { name: "Settings categories" })
    .getByRole("link", { name: /Network/ })
    .click();
  await expect(
    page.getByRole("heading", { name: "Robot Wi-Fi Router", exact: true }),
  ).toBeVisible();
  await page
    .getByRole("navigation", { name: "Settings categories" })
    .getByRole("link", { name: /System/ })
    .click();
  await page.getByRole("link", { name: "Open Logs", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Clear Logs", exact: true }),
  ).toBeVisible();
  await page
    .getByRole("link", { name: "Back to System", exact: false })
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
  await page.goto("/settings/network/");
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
  await page.getByRole("button", { name: "Clear Logs", exact: true }).click();
  await page
    .getByRole("dialog")
    .getByRole("button", { name: "Clear logs" })
    .click();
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
  await expect(input).toHaveCount(0);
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

test("enabling actions keeps Stop available and waits for actual hardware readiness", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, { actionsReady: false }),
  );
  await page.goto("/robot/");
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Stop Robot", exact: true }),
  ).toBeEnabled();
  await expect(page.getByRole("button", { name: /Forward/ })).toHaveCount(0);
  await page.keyboard.press("ArrowUp");
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).some(
        (a) => a.op === "drive",
      ),
    ),
  ).toBe(false);
  await page.getByRole("button", { name: "Stop Robot", exact: true }).click();
  await page.locator(".robot-logs > summary").click();
  await expect(page.getByLabel("Robot service log output")).toContainText(
    "Fixture:",
  );
});

test("Robot toggle and logs fit the Pi touchscreen without scrolling", async ({
  page,
}) => {
  await page.setViewportSize({ width: 800, height: 480 });
  await page.goto("/robot/");
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Stop Robot", exact: true }),
  ).toBeInViewport();
  await expect(page.locator(".robot-logs > summary")).toBeInViewport();
  await page.locator(".robot-logs > summary").click();
  await expect(page.getByLabel("Robot service log output")).toBeInViewport();
  await expect(page.getByText("Advanced robot settings")).toHaveCount(0);
});

test("three idle minutes dim the screen and the first tap only wakes it", async ({
  page,
}) => {
  await page.clock.install();
  await page.clock.pauseAt(new Date(Date.now() + 1000));
  await page.goto("/robot/");
  const start = page.getByRole("button", {
    name: "Start Robot",
    exact: true,
  });
  await expect(start).toBeEnabled();
  const box = (await start.boundingBox())!;
  await page.clock.fastForward(3 * 60_000 - 1);
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toHaveCount(0);
  await page.clock.fastForward(2);
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toBeVisible();
  const cover = await page
    .getByRole("dialog", { name: "Screen resting" })
    .boundingBox();
  expect(cover).toEqual({ x: 0, y: 0, ...page.viewportSize()! });
  await expect
    .poll(() =>
      page.evaluate(() =>
        (Reflect.get(window, "actions") as { op: string; idle: boolean }[])
          .filter((a) => a.op === "screenIdle")
          .map((a) => a.idle),
      ),
    )
    .toEqual([true]);
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toHaveCount(0);
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).some(
        (a) => a.op === "remote" || a.op === "drive",
      ),
    ),
  ).toBe(false);
  await expect
    .poll(() =>
      page.evaluate(() =>
        (Reflect.get(window, "actions") as { op: string; idle: boolean }[])
          .filter((a) => a.op === "screenIdle")
          .map((a) => a.idle),
      ),
    )
    .toEqual([true, false]);
  await start.click();
  await page.clock.fastForward(501);
  await expect(
    page.getByRole("button", { name: "Stop Robot", exact: true }),
  ).toBeEnabled();
});

test("idle stops latched movement and a held wake key cannot restart it", async ({
  page,
}) => {
  await page.clock.install();
  await page.goto("/robot/");
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  await page
    .getByText("Drive options · Medium · Hold to drive", { exact: true })
    .click();
  await page.getByRole("button", { name: "Tap to latch", exact: true }).click();
  await page.getByRole("button", { name: "↑ Forward", exact: true }).click();
  const latest = () =>
    page.evaluate(
      () =>
        (Reflect.get(window, "actions") as { op: string; key: string }[])
          .filter((a) => a.op === "drive")
          .at(-1)?.key,
    );
  await expect.poll(latest).toBe("w");
  await page.clock.fastForward(3 * 60_000 + 1);
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toBeVisible();
  await expect.poll(latest).toBe("");
  await page.keyboard.down("ArrowUp");
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toHaveCount(0);
  await page.keyboard.down("ArrowUp");
  await expect.poll(latest).toBe("");
  await page.keyboard.up("ArrowUp");
  await page.keyboard.down("ArrowUp");
  await expect.poll(latest).toBe("w");
  await page.keyboard.up("ArrowUp");
  await expect.poll(latest).toBe("");
});

test("physically held controls count as activity and release restarts the idle timeout", async ({
  page,
}) => {
  await page.clock.install();
  await page.goto("/robot/");
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "↑ Forward", exact: true }),
  ).toBeEnabled();
  await page.keyboard.down("ArrowUp");
  await page.clock.fastForward(3 * 60_000 + 1);
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toHaveCount(0);
  await page.keyboard.up("ArrowUp");
  await page.clock.fastForward(3 * 60_000 + 1);
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toBeVisible();
});

test("resting suspends passive inventory and audio polls while battery updates stay live", async ({
  page,
}) => {
  await page.clock.install();
  await page.goto("/");
  const calls = () =>
    page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).map((a) => a.op),
    );
  await expect.poll(calls).toContain("audioStatus");
  await page.clock.fastForward(3 * 60_000 + 1);
  const resting = page.getByRole("dialog", { name: "Screen resting" });
  await expect(resting).toBeVisible();
  const before = (await calls()).length;
  await page.evaluate(() =>
    Reflect.set(window, "hardwareSample", {
      battery: { voltage: 13.2, state_of_charge: 71, current_a: 1 },
    }),
  );
  await page.clock.runFor(12_000);
  await expect(resting).toContainText("71%");
  const during = (await calls()).slice(before);
  expect(during).toContain("status");
  expect(during).not.toContain("system");
  expect(during).not.toContain("audioStatus");
  await page.getByRole("button", { name: "Touch to wake" }).click();
  const resumed = () => calls().then((ops) => ops.slice(before + during.length));
  await expect.poll(resumed).toContain("system");
  await expect.poll(resumed).toContain("audioStatus");
});

test("poll deduplication preserves motor and gauge freshness thresholds", async ({
  page,
}) => {
  await page.goto("/");
  await page.locator(".hardware-summary").click();
  const update = async (age: number) => {
    await page.evaluate(
      (age_s) =>
        Reflect.set(window, "hardwareSample", {
          motors: { left_shoulder_pan: { connected: true, age_s } },
          battery: { voltage: 13.2, state_of_charge: 72, age_s },
        }),
      age,
    );
    await page.getByRole("button", { name: "Refresh hardware connections" }).click();
  };
  const motor = page.locator(".hardware-connection").filter({ hasText: "Left shoulder pan" });
  const battery = page.getByRole("button", { name: "Battery information" });
  await update(9.99);
  await expect(motor).toContainText("Connected");
  await update(10);
  await expect(motor).toContainText("Not checked");
  await expect(battery).toContainText("72%");
  await update(15);
  await expect(battery).not.toContainText("72%");
});

test("idle battery shares live telemetry above dialogs without backlight control", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      screenDimmingAvailable: false,
      hardwareSample: {
        battery: { voltage: 13.2, state_of_charge: 76, current_a: 1.2 },
      },
    }),
  );
  await page.clock.install();
  await page.goto("/robot/");
  await page
    .getByRole("button", { name: "Battery information", exact: true })
    .click();
  await expect(
    page.getByRole("dialog", { name: "Battery Information", exact: true }),
  ).toBeVisible();
  await page.clock.fastForward(3 * 60_000 + 1);
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Touch to wake", exact: true }),
  ).toBeVisible();
  const resting = page.getByRole("dialog", { name: "Screen resting" });
  await expect(resting).toContainText("76%");
  await expect(resting.getByLabel("Battery level")).toHaveCSS(
    "color",
    "rgb(52, 211, 153)",
  );
  await expect(resting.locator("svg path")).toHaveCount(1);
  await page.screenshot({ path: test.info().outputPath("resting.png") });
  await page
    .getByRole("button", { name: "Touch to wake", exact: false })
    .click();
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("dialog", { name: "Battery Information", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Close dialog", exact: true }).click();
});

test.describe("touchscreen wake gesture", () => {
  test.use({ hasTouch: true });
  test("the first physical touch cannot start actions underneath the idle cover", async ({
    page,
  }) => {
    await page.clock.install();
    await page.goto("/robot/");
    const start = page.getByRole("button", {
      name: "Start Robot",
      exact: true,
    });
    await expect(start).toBeEnabled();
    const box = (await start.boundingBox())!;
    await page.clock.fastForward(3 * 60_000 + 1);
    await expect(
      page.getByRole("dialog", { name: "Screen resting" }),
    ).toBeVisible();
    await page.touchscreen.tap(box.x + box.width / 2, box.y + box.height / 2);
    await expect(
      page.getByRole("dialog", { name: "Screen resting" }),
    ).toHaveCount(0);
    expect(
      await page.evaluate(() =>
        (Reflect.get(window, "actions") as { op: string }[]).some(
          (a) => a.op === "remote" || a.op === "drive",
        ),
      ),
    ).toBe(false);
    await page.touchscreen.tap(box.x + box.width / 2, box.y + box.height / 2);
    await expect(
      page.getByRole("button", { name: "Stop Robot", exact: true }),
    ).toBeVisible();
  });
});

test("a slow dim request is restored in order before exposing robot controls", async ({
  page,
}) => {
  await page.clock.install();
  await page.goto("/robot/");
  // The static document can load before the idle effect installs its timers.
  await expect
    .poll(() =>
      page.evaluate(() =>
        (Reflect.get(window, "actions") as { op: string }[]).some(
          (action) => action.op === "status",
        ),
      ),
    )
    .toBe(true);
  await page.evaluate(() => Object.assign(window, { delayScreenDim: true }));
  await page.clock.fastForward(3 * 60_000 + 1);
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(() => typeof Reflect.get(window, "finishScreenDim")),
    )
    .toBe("function");
  await page
    .getByRole("button", { name: "Touch to wake", exact: false })
    .click();
  await expect(
    page.getByRole("button", { name: "Touch to wake", exact: true }),
  ).toBeDisabled();
  await expect(
    page.getByRole("button", { name: "Touch to wake", exact: true }),
  ).toBeVisible();
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string; idle: boolean }[])
        .filter((a) => a.op === "screenIdle")
        .map((a) => a.idle),
    ),
  ).toEqual([true]);
  await page.evaluate(() => Reflect.get(window, "finishScreenDim")());
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toHaveCount(0);
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string; idle: boolean }[])
        .filter((a) => a.op === "screenIdle")
        .map((a) => a.idle),
    ),
  ).toEqual([true, false]);
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).some(
        (a) => a.op === "remote" || a.op === "drive",
      ),
    ),
  ).toBe(false);
});

test("hardware uses live readings, refreshes both sources and clears stale connections", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      hardwareSample: {
        motors: {
          left_shoulder_pan: { connected: true, age_s: 0.2 },
          left_shoulder_lift: { connected: false, age_s: 0.2 },
          left_elbow_flex: { connected: true, age_s: 12 },
          right_gripper: { connected: false, age_s: 1 },
        },
        imu: true,
        lidar: false,
        battery: { voltage: 13.2, state_of_charge: 72 },
        cameras: { front_left: true, front_right: false },
        capabilities: {
          arms: { left: { ready: true }, right: { ready: false } },
        },
      },
      hardwareDevices: {
        audio: true,
        microphone: false,
        lidarFront: true,
        robotRightArm: true,
      },
    }),
  );
  await page.goto("/");
  await page.locator(".hardware-summary").click();
  await expect(page.locator(".hardware-connection")).toHaveCount(22);
  await expect(
    page.locator('.hardware-connection strong[data-connected="unknown"]'),
  ).toHaveCount(12);
  const row = (name: string) =>
    page
      .locator(".hardware-connection")
      .filter({ has: page.getByText(name, { exact: true }) });
  await expect(row("Speakers")).toContainText("Off");
  for (const name of ["IMU", "Battery"])
    await expect(row(name)).toContainText("Connected");
  for (const name of ["LiDAR"])
    await expect(row(name)).toContainText("Not connected");
  await expect(row("IMU").locator(".connection-dot")).toHaveCSS(
    "background-color",
    "rgb(52, 211, 153)",
  );
  await expect(row("LiDAR").locator(".connection-dot")).toHaveCSS(
    "background-color",
    "rgb(248, 113, 113)",
  );
  await expect(row("Front left camera")).toContainText("Connected");
  await expect(row("Front right camera")).toContainText("Not connected");
  await expect(row("Front bottom camera")).toContainText("Not checked");
  await expect(row("Left shoulder pan")).toContainText("Connected");
  await expect(row("Left shoulder lift")).toContainText("Not connected");
  await expect(row("Right gripper")).toContainText("Not connected");
  await expect(row("Left elbow flex")).toContainText("Not checked");
  await expect(row("Right shoulder pan").locator(".connection-dot")).toHaveCSS(
    "background-color",
    "rgb(116, 128, 147)",
  );
  await expect(row("Right shoulder pan")).toContainText("Not checked");
  for (const width of [1280, 800, 390]) {
    await page.setViewportSize({ width, height: width === 800 ? 480 : 844 });
    const columns = await page
      .locator(".hardware-grid")
      .evaluate(
        (grid) => getComputedStyle(grid).gridTemplateColumns.split(" ").length,
      );
    expect(columns).toBe(width > 700 ? 3 : 1);
    await expect(row("IMU").locator(".connection-status-text")).toHaveCSS(
      "position",
      width > 700 ? "absolute" : "static",
    );
    expect(
      await page
        .locator(".hardware-grid")
        .evaluate((grid) =>
          [...grid.children].every(
            (card) => card.scrollWidth <= card.clientWidth,
          ),
        ),
    ).toBe(true);
  }

  await expect(
    page.getByRole("button", { name: "Open battery details" }),
  ).toContainText("72%");
  await page.evaluate(() =>
    Object.assign(window, {
      hardwareSample: { imu: false, lidar: true, battery: null },
      hardwareDevices: { audio: false },
    }),
  );
  await page
    .getByRole("button", { name: "Refresh hardware connections" })
    .click();
  await expect(row("Front left camera")).toContainText("Not checked");
  await expect(row("IMU")).toContainText("No data");
  await expect(row("LiDAR")).toContainText("Connected");
  await expect(row("Battery")).toContainText("Not connected");
  await expect(row("Speakers")).toContainText("Not connected");
  await page.evaluate(() => Object.assign(window, { statusFailure: true }));
  await page
    .getByRole("button", { name: "Refresh hardware connections" })
    .click();
  await expect(row("LiDAR")).toContainText("Not checked");
  await expect(row("Left shoulder pan")).toContainText("Not checked");
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).some((a) =>
        ["remote", "local", "observe", "drive"].includes(a.op),
      ),
    ),
  ).toBe(false);
});

test("audio switches stay independent, never start capture and use actual volume readback", async ({
  page,
}) => {
  await page.goto("/settings/audio/");
  const mic = page.getByRole("switch", {
    name: "Microphone enabled",
    exact: true,
  });
  const speakers = page.getByRole("switch", {
    name: "Speakers enabled",
    exact: true,
  });
  await expect(mic).toBeEnabled();
  await expect(mic).not.toBeChecked();
  await expect(page.getByText("Not recording", { exact: true })).toBeVisible();
  await mic.click();
  await expect(mic).toBeChecked();
  await expect(speakers).not.toBeChecked();
  await speakers.click();
  await expect(speakers).toBeChecked();
  await expect(mic).toBeChecked();
  await mic.click();
  await expect(mic).not.toBeChecked();
  await expect(speakers).toBeChecked();
  await page.getByLabel("Speaker volume", { exact: true }).fill("75");
  await page.getByRole("button", { name: "Apply volume", exact: true }).click();
  await expect(page.locator("output[for='speaker-volume']")).toHaveText("74%");
  await expect(page.getByLabel("Speaker volume", { exact: true })).toHaveValue(
    "74",
  );
  const changes = await page.evaluate(() =>
    (Reflect.get(window, "actions") as { op: string }[]).filter(
      (action) =>
        !["status", "system", "deviceStats", "audioStatus", "screenIdle"].includes(
          action.op,
        ),
    ),
  );
  expect(changes.map((change) => change.op)).toEqual([
    "audioDirection",
    "audioDirection",
    "audioDirection",
    "audioVolume",
  ]);
});

test("home shows independent yellow disabled audio indicators that open Audio", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      hardwareDevices: { audio: true, microphone: true },
    }),
  );
  await page.goto("/");
  await page.locator(".hardware-summary").click();
  for (const name of ["Microphone", "Speakers"]) {
    const button = page.getByRole("button", { name: name + " Off" });
    await expect(button.locator(".connection-dot")).toHaveCSS(
      "background-color",
      "rgb(250, 204, 21)",
    );
    await button.click();
    const dialog = page.getByRole("dialog", { name, exact: true });
    await expect(dialog).toContainText("connected but switched off");
    await expect(dialog).toContainText("Idle");
    if (name === "Speakers") await expect(dialog).toContainText("50%");
    await dialog.getByRole("button", { name: "Close dialog" }).click();
  }
  await page.getByRole("button", { name: "Microphone Off" }).click();
  await page.getByRole("link", { name: "Open Audio settings" }).click();
  await expect(page).toHaveURL(/\/settings\/audio\//);
  await expect(
    page.getByRole("switch", { name: "Microphone enabled" }),
  ).toBeVisible();
});

test("audio reports unavailable mixers, policy restrictions and connection loss", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      audioState: {
        session_id: "sample",
        playback_allowed: false,
        microphone_allowed: true,
        playback_enabled: false,
        microphone_enabled: true,
        capturing: true,
        microphone_connected: true,
        speaker_connected: false,
        executor_available: true,
        volume_supported: false,
        volume_percent: null,
        volume_error: "No playback mixer available",
        capabilities: { independent_switches: true },
      },
    }),
  );
  await page.goto("/settings/audio/");
  await expect(
    page.getByText("Listening / recording", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("switch", { name: "Microphone enabled" }),
  ).toBeEnabled();
  await expect(
    page.getByRole("switch", { name: "Speakers enabled" }),
  ).toBeDisabled();
  await expect(
    page.getByLabel("Speaker volume", { exact: true }),
  ).toBeDisabled();
  await expect(
    page.getByText("No playback mixer available", { exact: true }),
  ).toBeVisible();
  await page.evaluate(() => Object.assign(window, { audioFailure: true }));
  await page.getByRole("button", { name: "Refresh audio status" }).click();
  await expect(page.locator(".feedback[role=alert]")).toContainText(
    "Audio service disconnected",
  );
  await expect(
    page.getByRole("switch", { name: "Microphone enabled" }),
  ).toBeDisabled();
  await expect(
    page.getByText("Listening / recording", { exact: true }),
  ).toHaveCount(0);
});

test("audio request failures are visible and do not display optimistic state", async ({
  page,
}) => {
  await page.goto("/settings/audio/");
  const mic = page.getByRole("switch", { name: "Microphone enabled" });
  await expect(mic).toBeEnabled();
  await page.evaluate(() =>
    Object.assign(window, { audioChangeFailure: true }),
  );
  await mic.click();
  await expect(page.locator(".feedback[role=alert]")).toContainText(
    "Audio request failed",
  );
  await expect(mic).not.toBeChecked();
});

test("settings split layout fits the Pi touchscreen and smaller screens", async ({
  page,
}) => {
  for (const width of [1280, 800, 390]) {
    await page.setViewportSize({ width, height: width === 800 ? 480 : 844 });
    await page.goto("/settings/audio/");
    await expect(
      page.getByRole("switch", { name: "Microphone enabled" }),
    ).toBeVisible();
    expect(
      await page
        .locator(".settings-workspace")
        .evaluate((el) => el.scrollWidth <= el.clientWidth),
    ).toBe(true);
    const sidebar = await page.locator(".settings-sidebar").boundingBox();
    const content = await page.locator(".settings-content").boundingBox();
    expect(sidebar && content).toBeTruthy();
    if (width > 600) expect(content!.x).toBeGreaterThanOrEqual(sidebar!.width);
    else
      expect(content!.y).toBeGreaterThanOrEqual(sidebar!.y + sidebar!.height);
  }
  await page.screenshot({ path: "/tmp/kiosk-audio-mobile.png" });
  await page.setViewportSize({ width: 800, height: 480 });
  await page.goto("/settings/audio/");
  await page.screenshot({ path: "/tmp/kiosk-audio-pi.png" });
});

test("battery follows live charge and rejects uncommissioned gauge readings", async ({
  page,
}) => {
  await page.goto("/");
  const tile = page.getByRole("button", { name: "Open battery details" });
  const header = page.getByRole("button", { name: "Battery information" });
  const update = (battery: Record<string, number>) =>
    page.evaluate(
      (b) => Object.assign(window, { hardwareSample: { battery: b } }) && true,
      battery,
    );
  for (const [soc, color] of [
    [0, "rgb(248, 113, 113)"],
    [9, "rgb(248, 113, 113)"],
    [10, "rgb(250, 204, 21)"],
    [25, "rgb(250, 204, 21)"],
    [26, "rgb(243, 236, 223)"],
    [75, "rgb(243, 236, 223)"],
    [76, "rgb(52, 211, 153)"],
  ] as const) {
    await update({ voltage: 13.2, state_of_charge: soc, current_a: 1.2 });
    for (const item of [tile, header]) {
      await expect(item.getByText(soc + "%", { exact: true })).toHaveCSS(
        "color",
        color,
      );
      await expect(item).toContainText("Charging");
      await expect(item.locator("svg").first().locator("path")).toHaveCount(1);
      await expect(item.locator("svg").first()).toHaveCSS("color", color);
      await expect(item.locator("rect").last()).toHaveAttribute(
        "width",
        String((18 * soc) / 100),
      );
    }
  }
  await update({ voltage: 13.2, state_of_charge: 63, current_a: -1 });
  await tile.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("Discharging");
  await expect(dialog).not.toContainText(/lightning bolt/i);
  await update({
    voltage: 13.84,
    current_a: 0.02,
    state_of_charge: 100,
    chem_id: 0x4203,
    max_error: 1,
    remaining_capacity_ah: 19.101,
    max_capacity_ah: 19.101,
  });
  await expect(tile).toContainText("Charging");
  await expect(header).toContainText("≈100%");
  await expect(header.locator("svg").first()).toHaveCSS(
    "color",
    "rgb(52, 211, 153)",
  );
  await expect(dialog).not.toContainText("Check gauge calibration");
  await expect(dialog.locator(".battery-warning")).toHaveCount(0);
  await expect(dialog).toContainText("10 Ah · 128 Wh");
  await expect(dialog).not.toContainText("19.10");
  await expect(dialog).not.toContainText("Unavailable");
  await expect(dialog).not.toContainText("Estimated charge");
  await dialog.screenshot({ path: test.info().outputPath("battery.png") });
  await update({
    voltage: 13.1,
    current_a: -0.7,
    state_of_charge: 65,
    remaining_capacity_ah: 6.5,
    max_capacity_ah: 10,
  });
  await expect(dialog).toContainText("6.50 / 10.00 Ah");
  await update({
    voltage: 0.747,
    state_of_charge: 100,
    current_a: 0.062,
    max_error: 100,
    chem_id: 263,
    max_capacity_ah: 0.008,
  });
  await expect(tile).toContainText("Check gauge");
  await expect(header).toContainText("Unavailable");
  await expect(dialog).toContainText("0x0107");
  await expect(dialog).toContainText("Unknown");
  await expect(dialog).not.toContainText("0.008");
  await expect(dialog).not.toContainText("undefined");
});

test("home distinguishes an ambiguous speaker from a switched off mic", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      hardwareDevices: { audio: true, microphone: true },
      audioState: {
        playback_enabled: false,
        microphone_enabled: false,
        microphone_connected: true,
        speaker_connected: false,
        speaker_error:
          "Select a stable ALSA device in the trusted audio profile",
        microphone_allowed: true,
        playback_allowed: true,
        executor_available: true,
        capabilities: { independent_switches: true },
      },
    }),
  );
  await page.goto("/");
  await page.locator(".hardware-summary").click();
  await expect(
    page.getByRole("button", { name: "Microphone Off" }),
  ).toContainText("Off");
  await page.getByRole("button", { name: "Speakers Check setup" }).click();
  await expect(page.getByRole("dialog")).toContainText(
    "Select a stable ALSA device",
  );
  await page.getByRole("link", { name: "Open Audio settings" }).click();
  await expect(page.getByText(/Multiple audio outputs/)).toBeVisible();
});

test("camera details distinguish USB detection from live frames without starting cameras", async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 1024, height: 600 });
  await page.addInitScript(() =>
    Object.assign(window, {
      hardwareDevices: {
        cameraFrontLeft: true,
        cameraFrontRight: true,
        cameraFrontBottom: true,
        cameraWristLeft: false,
        cameraWristRight: true,
      },
      hardwareSample: {
        cameras: {
          front_left: true,
          front_right: true,
          front_bottom: true,
          wrist_left: false,
          wrist_right: true,
        },
      },
    }),
  );
  await page.goto("/");
  await page.locator(".hardware-summary").click();
  const left = page.getByRole("button", {
    name: "Left wrist camera Not connected",
  });
  await expect(left.locator(".connection-dot")).toHaveCSS(
    "background-color",
    "rgb(248, 113, 113)",
  );
  for (const name of [
    "Front left",
    "Front right",
    "Front bottom",
    "Right wrist",
  ]) {
    await expect(
      page.getByRole("button", { name: name + " camera Connected" }),
    ).toBeVisible();
  }
  await page
    .locator(".hardware")
    .evaluate((element) => element.scrollIntoView({ block: "start" }));
  await page.screenshot({ path: testInfo.outputPath("cameras.png") });
  await left.click();
  const dialog = page.getByRole("dialog", { name: "Left wrist camera" });
  await expect(dialog).toContainText("Not detected");
  await expect(dialog).toContainText("No frames");
  await page.screenshot({ path: testInfo.outputPath("camera-detail.png") });
  await page.keyboard.press("Escape");
  await page.evaluate(
    () =>
      Object.assign(window, {
        hardwareDevices: { cameraWristLeft: true, cameraWristRight: true },
        hardwareSample: { cameras: { wrist_left: false } },
      }) && true,
  );
  await page
    .getByRole("button", { name: "Refresh hardware connections" })
    .click();
  await expect(
    page.getByRole("button", { name: "Right wrist camera Off" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Left wrist camera No data" }).click();
  await expect(dialog).toContainText("Detected");
  await expect(dialog).toContainText("No frames");
  await page.evaluate(
    () =>
      Object.assign(window, {
        hardwareSample: { cameras: { wrist_left: true } },
      }) && true,
  );
  await expect(dialog).toContainText("Receiving frames");
  expect(
    await page.evaluate(() =>
      Reflect.get(window, "actions").some((a: { op: string }) =>
        ["observe", "local", "remote", "drive"].includes(a.op),
      ),
    ),
  ).toBe(false);
});

test("idle IMU and arm details explain how to resume readings without starting hardware", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, { hardwareSample: { imu: null } }),
  );
  await page.goto("/");
  await page.locator(".hardware-summary").click();
  for (const name of ["IMU", "Left wrist flex", "Right gripper"]) {
    await page.getByRole("button", { name: name + " Not checked" }).click();
    const dialog = page.getByRole("dialog", { name });
    await expect(dialog).toContainText("Observations are off");
    await expect(dialog).toContainText("Start observations only");
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
  }
  expect(
    await page.evaluate(() =>
      Reflect.get(window, "actions").some((a: { op: string }) =>
        ["observe", "remote", "local"].includes(a.op),
      ),
    ),
  ).toBe(false);
});

test("IMU details stay current without sending control commands", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, { hardwareSample: { imu: false } }),
  );
  await page.goto("/");
  await page.locator(".hardware-summary").click();
  await page.getByRole("button", { name: "IMU No data" }).click();
  const dialog = page.getByRole("dialog", { name: "IMU" });
  await expect(dialog).toContainText("gpiod");
  await page.evaluate(
    () => Object.assign(window, { hardwareSample: { imu: true } }) && true,
  );
  await expect(dialog).toContainText("Connected");
  await expect(dialog).not.toContainText("gpiod");
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "actions") as { op: string }[]).filter((a) =>
        ["remote", "drive", "audioDirection"].includes(a.op),
      ),
    ),
  ).toEqual([]);
});

test("battery faults override a full gauge and audio is green only when connected and enabled", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      hardwareDevices: { audio: true, microphone: true },
      audioState: {
        speaker_connected: true,
        microphone_connected: true,
        playback_enabled: true,
        microphone_enabled: true,
        playback_allowed: true,
        microphone_allowed: true,
        executor_available: true,
      },
      hardwareSample: {
        battery: {
          voltage: 13.85,
          state_of_charge: 100,
          chem_id: 16899,
          current_a: 0.2,
          max_error: 90,
        },
      },
    }),
  );
  await page.goto("/");
  await page.locator(".hardware-summary").click();
  const row = (name: string) =>
    page
      .locator(".hardware-connection")
      .filter({ has: page.getByText(name, { exact: true }) });
  for (const name of ["Speakers", "Microphone"]) {
    await expect(row(name).locator(".connection-dot")).toHaveCSS(
      "background-color",
      "rgb(52, 211, 153)",
    );
  }
  const tile = page.getByRole("button", { name: "Open battery details" });
  await expect(tile).toContainText("Check gauge");
  await expect(tile).not.toContainText("Charging");
  await expect(row("Battery").locator(".connection-dot")).toHaveCSS(
    "background-color",
    "rgb(248, 113, 113)",
  );
  for (const item of [
    tile,
    row("Battery"),
    page.getByRole("button", { name: "Battery information" }),
  ]) {
    await expect(item.locator("svg").first()).toHaveCSS(
      "color",
      "rgb(248, 113, 113)",
    );
  }
  await page.evaluate(
    () => Object.assign(window, { hardwareSample: { battery: null } }) && true,
  );
  await expect(row("Battery")).toContainText("Not connected");
  await expect(tile.locator("svg").first()).toHaveCSS(
    "color",
    "rgb(248, 113, 113)",
  );
  await page.evaluate(
    () =>
      Object.assign(window, {
        hardwareSample: {
          battery: {
            voltage: 13.85,
            state_of_charge: 100,
            chem_id: 16899,
            current_a: -0.02,
            max_error: 1,
          },
        },
      }) && true,
  );
  await expect(tile).toContainText("100%");
  await expect(row("Battery").locator(".connection-dot")).toHaveCSS(
    "background-color",
    "rgb(52, 211, 153)",
  );
});

test("touch to wake timeout applies immediately and persists after reload", async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 1024, height: 600 });
  await page.clock.install();
  await page.goto("/settings/power/");
  const delay = page.getByRole("combobox", { name: "Touch to wake" });
  const cover = page.getByRole("dialog", { name: "Screen resting" });
  await expect(delay).toHaveValue("3");
  await page.screenshot({ path: testInfo.outputPath("timeout.png") });
  await delay.selectOption("1");
  await page.clock.fastForward(59_000);
  await expect(cover).toHaveCount(0);
  await page.clock.fastForward(2_000);
  await expect(cover).toBeVisible();
  await page.getByRole("button", { name: "Touch to wake" }).click();
  await delay.selectOption("120");
  await page.reload();
  await expect(delay).toHaveValue("120");
  await page.clock.fastForward(119 * 60_000);
  await expect(cover).toHaveCount(0);
  await page.clock.fastForward(61_000);
  await expect(cover).toBeVisible();
});

test("Never keeps the display on without extending latched drive", async ({
  page,
}) => {
  await page.clock.install();
  await page.goto("/settings/power/");
  const delay = page.getByRole("combobox", { name: "Touch to wake" });
  await delay.selectOption("0");
  await page.reload();
  await expect(delay).toHaveValue("0");
  await page.goto("/robot/");
  await page.getByRole("button", { name: "Start Robot", exact: true }).click();
  await page
    .getByText("Drive options · Medium · Hold to drive", { exact: true })
    .click();
  await page.getByRole("button", { name: "Tap to latch", exact: true }).click();
  await page.getByRole("button", { name: "↑ Forward", exact: true }).click();
  const latest = () =>
    page.evaluate(
      () =>
        Reflect.get(window, "actions")
          .filter((a: { op: string }) => a.op === "drive")
          .at(-1)?.key,
    );
  await expect.poll(latest).toBe("w");
  await page.clock.fastForward(180_100);
  await expect.poll(latest).toBe("");
  await page.clock.fastForward(5 * 60 * 60_000);
  await expect(
    page.getByRole("dialog", { name: "Screen resting" }),
  ).toHaveCount(0);
});
test("Wi-Fi scan keeps the active connection visible while scrolling every result", async ({
  page,
}) => {
  await page.setViewportSize({ width: 800, height: 480 });
  await page.goto("/");
  await page.evaluate(
    () =>
      Object.assign(window, {
        pauseWifi: true,
        networkData: {
          devices: [["wlan0", "wifi", "connected", "Auto home"]],
          wifi: [
            ["Home", "78", "WPA2", "*"],
            ["Home", "90", "WPA2", ""],
            ["Workshop", "15", "WPA2", ""],
            ["Workshop", "82", "WPA2", ""],
            ["Guest", "85", "", ""],
            ...Array.from({ length: 38 }, (_, i) => [
              "Network " + i,
              String(60 - i),
              "WPA3",
              "",
            ]),
          ],
          ip: "192.168.1.141",
        },
      }) && true,
  );
  await page.getByRole("button", { name: "Open network settings" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("status")).toContainText("Scanning");
  await page.waitForFunction(
    () => typeof Reflect.get(window, "finishWifi") === "function",
  );
  await page.evaluate(() => Reflect.get(window, "finishWifi")());
  const current = dialog.locator(".wifi-current");
  await expect(current).toContainText("Home");
  await expect(current).toContainText("WPA2 · 78% signal · 192.168.1.141");
  await expect(current).toContainText("Connected");
  const list = dialog.getByRole("region", { name: "Available networks" });
  await expect(
    dialog.getByRole("heading", { name: "Available networks (40)" }),
  ).toBeVisible();
  await expect(list.getByRole("button")).toHaveCount(40);
  await expect(list.getByRole("button").first()).toContainText("Guest");
  await expect(list.getByRole("button", { name: /Workshop/ })).toContainText(
    "82% signal",
  );
  await dialog.screenshot({ path: test.info().outputPath("wifi.png") });
  const pinned = await current.boundingBox();
  await list.getByRole("button").last().scrollIntoViewIfNeeded();
  await expect(list.getByRole("button").last()).toBeInViewport({ ratio: 1 });
  expect(await list.evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
  expect(await current.boundingBox()).toEqual(pinned);
  await list.getByRole("button", { name: /Guest/ }).click();
  await expect(dialog.getByLabel("Network password")).toHaveCount(0);
  await expect(
    dialog.getByRole("button", { name: "Join network" }),
  ).toBeEnabled();
  await dialog.getByRole("button", { name: "Back" }).click();
  await page.evaluate(
    () =>
      Object.assign(window, {
        pauseWifi: false,
        networkData: { wifi: [], wifiEnabled: false },
      }) && true,
  );
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(
    dialog.getByRole("button", { name: "Turn on Wi-Fi" }),
  ).toBeVisible();
});

test("audio tests require an enabled device and show measured results", async ({
  page,
}) => {
  await page.goto("/settings/audio/");
  for (const [name, label] of [
    ["speakers", "Speakers"],
    ["microphone", "Microphone"],
  ]) {
    const testButton = page.getByRole("button", { name: "Test " + name });
    await expect(testButton).toBeDisabled();
    await page.getByRole("switch", { name: label + " enabled" }).click();
    await testButton.click();
    await expect(
      page.getByText(
        name === "microphone" ? /Sound detected.*-22/ : /Two notes played/,
      ),
    ).toBeVisible();
  }
});
test("clear logs requires a local dialog and honors cancellation", async ({
  page,
}) => {
  await page.goto("/settings/logs/");
  const clear = page.getByRole("button", { name: "Clear Logs", exact: true });
  await clear.click();
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByLabel("Service log output")).toContainText("Fixture:");
  await clear.click();
  await page
    .getByRole("dialog")
    .getByRole("button", { name: "Clear logs" })
    .click();
  await expect(page.getByText("Logs cleared.")).toBeVisible();
});
test("power is a dedicated category and ethernet opens on demand", async ({
  page,
}) => {
  await page.goto("/settings/");
  await expect(page.getByLabel("Touch to wake")).toHaveCount(0);
  await page.getByRole("link", { name: /Battery Data/ }).click();
  await expect(
    page.getByRole("combobox", { name: "Touch to wake" }),
  ).toBeVisible();
  await page.goto("/settings/network/");
  await page.getByRole("button", { name: /^Ethernet/ }).click();
  await expect(page.getByRole("dialog", { name: "Ethernet" })).toBeVisible();
});

test("Chat connects to the local host and only navigates for hardware commands", async ({
  page,
}) => {
  await page.goto("/chat/");
  await page.getByRole("button", { name: "Discover robots" }).click();
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Connect an agent" }),
  ).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  const input = page.getByLabel("Message your robot");
  await input.fill("show cameras");
  await input.press("Enter");
  await expect(
    page.getByRole("link", { name: "View camera test" }),
  ).toBeVisible();
  await page.getByLabel("Robot section").selectOption("calibration");
  await expect(
    page.getByRole("link", { name: "Open guided calibration" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Close dialog" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  const ops = await page.evaluate(() =>
    (Reflect.get(window, "actions") as { op: string }[]).map((v) => v.op),
  );
  expect(
    ops.filter((op) =>
      ["drive", "remote", "qa", "calibrate", "qaSection"].includes(op),
    ),
  ).toEqual([]);
});

test("kiosk navigation keeps chat off the sidebar", async ({ page }) => {
  await page.goto("/");
  const nav = page.getByRole("navigation", { name: "Main" });
  await expect(nav.getByRole("link")).toHaveText(["Home", "Robot", "Settings"]);
});

test("Audio settings suspend background reads while the display rests", async ({
  page,
}) => {
  await page.clock.install();
  await page.goto("/settings/audio/");
  const reads = () =>
    page.evaluate(
      () =>
        (Reflect.get(window, "actions") as { op: string }[]).filter(
          (action) => action.op === "audioStatus",
        ).length,
    );
  await expect.poll(reads).toBeGreaterThan(0);
  await page.clock.fastForward(180_100);
  const wake = page.getByRole("button", { name: "Touch to wake" });
  await expect(wake).toBeVisible();
  const sleeping = await reads();
  await page.clock.runFor(15_000);
  expect(await reads()).toBe(sleeping);
  await wake.click();
  await expect.poll(reads).toBeGreaterThan(sleeping);
});

test("Navbar device stats share live readings with the detail panel", async ({
  page,
}) => {
  await page.setViewportSize({ width: 800, height: 480 });
  await page.addInitScript(() => {
    Object.assign(window, {
      deviceSample: {
        cpu: {
          percent: 32.5,
          cores: [
            { id: 0, percent: 0 },
            { id: 1, percent: 65 },
          ],
          frequency_mhz: 1500,
          max_mhz: 2400,
          load_average: [1, 0.5, 0.25],
        },
        thermal: {
          temperature_celsius: 51.5,
          critical_celsius: 95,
          fan_speed_rpm: 0,
        },
        ram: { used_bytes: 2 ** 30, total_bytes: 4 * 2 ** 30 },
        swap: { used_bytes: 0, total_bytes: 0 },
        storage: { used_bytes: 5 * 2 ** 30, total_bytes: 32 * 2 ** 30 },
      },
    });
  });
  const reads = () =>
    page.evaluate(() => Reflect.get(window, "deviceReads") ?? 0);
  await page.goto("/settings/power/");
  const device = page.getByRole("banner").getByRole("button", { name: "Device stats" });
  await expect(device).toContainText("52°C");
  await expect(device).toContainText("CPU 33% · RAM 25%");
  await expect(device).toBeInViewport({ ratio: 1 });
  await device.click();
  const panel = page.getByRole("dialog", { name: "Device performance" });
  for (const text of [
    "51.5 °C",
    "Critical at 95 °C",
    "0 RPM",
    "32.5% / 100%",
    "Core 0",
    "1500 / 2400 MHz",
    "1.00 / 4.00 GiB",
    "Off",
    "5.00 / 32.00 GiB",
    "1.00 · 0.50 · 0.25",
  ])
    await expect(panel).toContainText(text);
  await expect(
    panel.getByRole("button", { name: "Close dialog" }),
  ).toBeInViewport({ ratio: 1 });
  expect(
    await panel
      .locator(".modal-body")
      .evaluate(
        (el) =>
          el.scrollWidth <= el.clientWidth && el.scrollHeight <= el.clientHeight,
      ),
  ).toBe(true);
  await page.evaluate(() => Reflect.deleteProperty(window, "deviceSample"));
  await expect(panel).not.toContainText("51.5 °C");
  await expect(panel).toContainText("Unavailable");
  await expect(device).not.toContainText("52°C");
  await expect(device).toContainText("CPU — · RAM —");
  await panel.getByRole("button", { name: "Close dialog" }).click();
  await expect(device).toBeFocused();
  await expect.poll(reads).toBeGreaterThan(1);
});

test("Device stats pause with the screen and resume with one fresh sample", async ({ page }) => {
  await page.clock.install();
  await page.goto("/robot/");
  const reads = () => page.evaluate(() => Reflect.get(window, "deviceReads") ?? 0);
  await expect.poll(reads).toBeGreaterThan(0);
  await page.evaluate(() => {
    document.documentElement.dataset.screenIdle = "true";
    window.dispatchEvent(new Event("sourccey:screen-idle"));
  });
  const before = await reads();
  await page.clock.runFor(15000);
  expect(await reads()).toBe(before);
  await page.evaluate(() => {
    delete document.documentElement.dataset.screenIdle;
    window.dispatchEvent(new Event("sourccey:screen-awake"));
  });
  await expect.poll(reads).toBe(before + 1);
});
