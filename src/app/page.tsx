import { RobotMark } from "@/components/robot-mark";
import { SoftwareUpdates } from "@/components/software-updates";
import packageInfo from "../../package.json";

export default function Home() {
  return (
    <div className="mx-auto flex min-h-dvh max-w-400 flex-col px-5 sm:px-10 lg:px-14">
      <a
        href="#main"
        className="sr-only z-10 rounded bg-accent px-5 py-4 text-canvas focus:not-sr-only focus:absolute focus:top-4"
      >
        Skip to content
      </a>
      <header className="flex min-h-24 flex-wrap items-center justify-between gap-4 border-b border-line py-5">
        <a
          href="#main"
          aria-label="Sourccey Kiosk home"
          className="flex min-h-12 items-center gap-3 rounded-sm"
        >
          <RobotMark className="h-10 w-10 text-accent" />
          <span className="text-2xl font-semibold tracking-tight">
            sourccey<span className="text-accent">.</span>
          </span>
          <span className="ml-2 border-l border-line pl-4 font-mono text-xs tracking-[0.18em] text-muted uppercase">
            Kiosk
          </span>
        </a>
        <div className="flex items-center gap-2.5 rounded-full border border-line px-4 py-2.5 text-sm text-muted">
          <span className="h-2 w-2 rounded-full bg-muted" aria-hidden="true" />
          Runtime not connected
        </div>
      </header>
      <main
        id="main"
        className="flex flex-1 flex-col justify-center gap-8 py-10 lg:gap-10 lg:py-14"
      >
        <section
          aria-labelledby="welcome-heading"
          className="grid items-center gap-8 lg:grid-cols-[1fr_auto]"
        >
          <div>
            <p className="mb-4 font-mono text-xs tracking-[0.2em] text-accent uppercase">
              Your robot, at a glance
            </p>
            <h1
              id="welcome-heading"
              className="max-w-3xl text-4xl leading-[1.08] font-medium tracking-[-0.045em] sm:text-6xl"
            >
              Hello, Sourccey.
            </h1>
            <p className="mt-5 max-w-xl text-base leading-7 text-muted sm:text-lg">
              A home for your robot. Control, connections, and system health,
              all in one place.
            </p>
          </div>
          <div className="hidden h-36 w-36 items-center justify-center rounded-3xl border border-line bg-panel lg:flex">
            <RobotMark className="h-24 w-24 text-accent" />
          </div>
        </section>
        <section
          aria-label="Robot overview"
          className="grid gap-4 md:grid-cols-3"
        >
          {[
            {
              number: "01",
              title: "Robot runtime",
              label: "Not connected",
              description:
                "Motor control and telemetry become available when the robot service is connected.",
            },
            {
              number: "02",
              title: "Cameras & sensors",
              label: "Awaiting runtime",
              description:
                "Camera, battery, and sensor health will appear here as each device becomes ready.",
            },
            {
              number: "03",
              title: "Connections",
              label: "Awaiting integration",
              description:
                "Network settings and pairing will be available in a future update.",
            },
          ].map((card) => (
            <article
              key={card.number}
              className="flex flex-col rounded-2xl border border-line bg-panel p-6 lg:p-7"
            >
              <div className="mb-8 flex items-center justify-between gap-4">
                <h2 className="text-base font-medium">{card.title}</h2>
                <span
                  className="font-mono text-xs text-muted"
                  aria-hidden="true"
                >
                  {card.number}
                </span>
              </div>
              <p className="text-xl font-medium tracking-tight">{card.label}</p>
              <p className="mt-3 text-sm leading-6 text-muted">
                {card.description}
              </p>
            </article>
          ))}
        </section>
        <section
          aria-labelledby="controls-heading"
          className="flex flex-col justify-between gap-5 rounded-2xl border border-line px-6 py-5 sm:flex-row sm:items-center lg:px-7"
        >
          <div>
            <h2 id="controls-heading" className="font-medium">
              Robot controls
            </h2>
            <p
              id="controls-description"
              className="mt-1.5 text-sm leading-6 text-muted"
            >
              Controls are unavailable until runtime integration is added.
            </p>
          </div>
          <button
            type="button"
            disabled
            aria-describedby="controls-description"
            className="min-h-14 shrink-0 rounded-xl border border-line bg-panel px-7 font-medium text-muted opacity-65"
          >
            Connect robot{" "}
            <span aria-hidden="true" className="ml-3">
              ↗
            </span>
          </button>
        </section>
      </main>
      <footer className="flex flex-wrap items-center justify-between gap-x-8 gap-y-3 border-t border-line py-5 text-xs text-muted">
        <p className="font-mono tracking-wide">
          SOURCCEY KIOSK <span className="ml-2">v{packageInfo.version}</span>
        </p>
        <details className="max-w-xl">
          <summary className="flex min-h-12 items-center gap-2 rounded-sm py-2 select-none">
            About this kiosk <span aria-hidden="true">+</span>
          </summary>
          <p className="pb-3 text-sm leading-6">
            The local interface is available. Robot, camera, and network
            integrations are not connected in this initial version.
          </p>
        </details>
        <SoftwareUpdates />
      </footer>
    </div>
  );
}
