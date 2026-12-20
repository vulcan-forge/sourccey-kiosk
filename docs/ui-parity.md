# Kiosk UI and desktop parity

The visual reference is the desktop kiosk at
`vulcan-forge/sourccey-desktop` revision
`1062dc873801d91774bf517fb896007c6516a504`, before the workstation application
removed its kiosk routes. The dedicated app reuses its existing logo/icon assets,
slate 800/850 colors, red–orange–yellow wordmark and navigation gradient,
Home/Robot/Settings structure, status cards and modal style. It keeps system fonts
and a static Next export; there is no web server or desktop provider tree at boot.

| Desktop kiosk flow                       | Dedicated kiosk                                                                          |
| ---------------------------------------- | ---------------------------------------------------------------------------------------- |
| Header battery/network shortcuts         | Real battery detail and Wi-Fi/Ethernet dialogs                                           |
| Welcome, battery, temperature, hardware  | Home cards and expandable detected/live device details                                   |
| Cloud registration                       | Code from the matching Vulcan app; private per-environment device credentials            |
| Robot start / waiting for commands       | Explicit action enable, independently of observation viewing                             |
| Manual control                           | Eight directions, rotation, lift, three speeds, keyboard and optional tap latch          |
| Auto/full calibration and torque release | One tap for standard calibration. Full reset and torque release require confirmation.     |
| Robot credentials                        | Actual IP/username, authenticated password replacement, reveal and randomize             |
| Robot Wi-Fi Router                       | Private saved SSID/password, explicit reveal, broadcast toggle and return to saved Wi-Fi |
| Saved/nearby Wi-Fi and Ethernet          | Connect, disconnect, forget, refresh and Wi-Fi radio control                             |
| Developer environment                    | Production, staging, custom portal/API origins, separate credentials                     |
| Logs                                     | Refresh, credential redaction and clearing the local log view/runtime file               |
| App/runtime setup                        | Verified prebuilt app update/reinstall and separate bundled runtime repair               |

Observation viewing creates no motor controller. Actions require local kiosk
enable; earlier input is discarded. Release, expiry, focus loss, navigation and
UI restart do not resume movement. Hold-to-drive is the default. Tap latch is an
explicit choice and still requires short-lived renewals; losing focus stops it.
Home contains only the overview. Pairing and updates are available in Settings.
The Robot page has one green Start Robot / red Stop Robot button
with a Logs dropdown below, closed by default. Opening it loads live logs.
Manual controls appear in a separate section below the logs
when actions are enabled. Robot maintenance lives in Developer Settings.
Stopping actions keeps observations running; observation-host and calibration
controls are under Advanced robot settings. While actions are enabled, arrow
keys/WASD and touchscreen arrows drive the base; Page Up/Page Down or Q/E and
Lift up/down move the linear actuator. Unavailable axes stay disabled.

Touchscreen and LAN/cloud input share one hardware host. The first valid input
source owns the action session. Touchscreen release or its 300 ms input expiry
stops movement but retains ownership, preventing queued workstation commands
from taking over. Stop and start actions explicitly to switch owners. Reopening
the UI requires that same explicit step to obtain a new touchscreen drive token.
The supervisor rotates drive tokens on every action enable and rejects input
while enabling, disarming, stopped, stale, or owned by a workstation.

The robot runtime preserves the desktop mapper and X/Y slew for diagonals too.
No missing battery/network/camera reading is replaced with fabricated live data.

Password changes retain the current-password check and 12-character minimum.
Saved network secrets are revealed only on explicit request and never saved in
browser storage. Custom HTTP origins require an explicit Local / Custom pairing
and a private numeric LAN address or loopback. Hosted origins use HTTPS/WSS;
redirects cannot forward device credentials.

App reinstall verifies the saved signed current bundle and preserves the previous
release. Runtime repair installs only the revisions bundled with the installed
kiosk release. Both installation paths require administrator maintenance
permission and stopped hardware sessions. Runtime installation failure leaves the
host stopped. A successful host restart begins with actions disabled.

The settings UI never imports camera/motor drivers or starts competing hosts.
Only the systemd runtime owns hardware. Switching cloud environments applies to
the next observation-host start. Old desktop source, configuration and calibration
are not removed by a UI redesign. Hardware commissioning and any machine-specific
legacy settings migration still need the Pi scout.

Run `bun run check`, `bun run test:browser`, native fmt/clippy and the shared
runtime regressions. Startup asset budgets remain 200 KiB gzip JavaScript,
12 KiB gzip CSS and 32 KiB raw initial HTML. Browser timings do not establish
physical Pi boot timings.

After the selected inactivity delay (three minutes by default), a top-layer
**Touch to wake** cover dims writable Linux display backlights to approximately
3% of their hardware range. A physically held control counts as activity; an
unattended tap-latched drive is released before the cover appears. The complete
wake gesture is consumed, including held keyboard repeats. Waking never sends a
robot action. Remote robot services keep running independently of the screen.

Native display control preserves the previous brightness in a private runtime
file before dimming. It restores that value on wake, page reload, normal exit or
the user service's stop/crash recovery hook. Brightness requests are serialized
to prevent a delayed dim operation from running after wake. The signed package
installs a backlight-only udev rule, and full setup adds the kiosk account to
`video`. Displays without writable backlight controls show the wake prompt and battery level on black. Selecting Never disables the cover and leaves the idle cutoff for touchscreen driving in place.
Dimming failures are logged to the console. A dark cover on its own
does not establish backlight power savings.
