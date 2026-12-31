# Battery diagnostics and qualification

Use the kiosk login on the Pi and run these commands from the kiosk repository.
The human-operated bench tools use the system Python 3 and Raspberry Pi OS
package `python3-smbus`. The native host collects its own telemetry in Rust.
Use the standard GoldenMate 12.8 V 10 Ah
4S LiFePO4 pack only. The gauge ID cannot identify the physical battery.

## Check a running robot

Run `python3 setup/battery.py status` for the latest host sample. This is also
the default command. It does not start a second gauge reader. The JSON contains
raw values, including suspect readings. Check the warning below the sample
before relying on the charge estimate. A MaxError of 90% or more triggers a red
warning and suppresses the charge estimate. A high error alone never triggers a
reflash. The reported capacity is a gauge estimate.

## Check whether the robot can be the load

Park the robot with motion disabled, a charged GoldenMate pack and its normal
charger connected. Stay with it and use an interactive SSH session as the kiosk
user. Leave observations running.

```sh
python3 setup/battery.py learn
```

1. Wait for the unplug prompt. Disconnect only the charger.
2. Leave the robot still for about 70 seconds. The tool ignores the first
   40 seconds of changing current and scores the last seven fresh samples.
3. Reconnect the charger at the prompt. Watch the reported net current.
   A full battery may stay idle. The gauge cannot detect the cable itself.

The check stops if readings go stale, actions start, current stops flowing out
of the pack during the measurement or the voltage leaves the trial window.
If interrupted, check the robot immediately and restore normal charging if
appropriate. A lost SSH connection does not remove the load.

The screen uses 1.6–2.4 A with at most 0.4 A variation around a 2 A target.
These are project screening criteria. A passing result only indicates a
candidate load, since the gauge current itself may be biased. Never move
motors or run stress tests to force a pass. This command never changes gauge
settings or tries to run down the pack.

Use `python3 setup/battery.py progress` for the last phase, reading and age.
Run logs are under `~/.local/state/sourccey/battery/`. A survey cannot produce
a valid learned image.

## Supervise a bench learning cycle

The BQ34Z100-R2 learns internally. A charger alone cannot provide an independent
current reference, an automatic disconnect at the discharge endpoint or no-load
rest while the Pi runs on the same pack. Use a suitable protected test fixture,
a separately powered logger, verified voltage and current references and a
controlled load with independent hardware cutoff. The software cannot disconnect
anything. Keep an operator present. Follow the pack limits and the
[TI learning procedure](https://www.ti.com/lit/ug/sluuco5a/sluuco5a.pdf#page=63).

Stop the host as described below. All direct commands use the hardware lock.
Run the following as the kiosk account, never as root.

- `python3 setup/battery.py backup` saves a dated JSON snapshot of the
  calibration, selected configuration, gauge state and both resistance tables.
  Use this snapshot for diagnostics only. It cannot restore firmware.
- `python3 setup/battery.py calibrate --reference-ma=<signed-mA> --reference-mv=<mV>`
  compares ten samples at a steady bench operating point against independent
  measurements. Use negative current for discharge. The reference must be
  1–3 A in magnitude and 12–14.6 V. The project checks for agreement within 2%
  and 50 mV. Use [TI's calibration procedure](https://e2e.ti.com/cfs-file/__key/communityserver-discussions-components-files/196/sdaa281.pdf#page=6)
  to correct discrepancies with bqStudio and repeat the check. The command
  records evidence only. Entering an assumed load defeats the check.
- Prepare a calibrated, relaxed, low-charge reference gauge using TI's procedure.
  Start monitoring at 0x04 before charging. Existing learned packs at 0x06
  are preserved. The monitor never resets learning or starts a charge.
- `python3 setup/battery.py learn --bench` runs the monitor in the foreground.
  It requires a passing reference check within 24 hours on the same setup.
  For SSH resilience run it in a persistent terminal such as tmux. Keep the
  hardware protection and supervision in place even if the monitor exits.
- Follow the phase messages. The monitor requires charge detection, a full
  flag, quiet current and a valid relaxed reading after at least two hours,
  status 0x05, sustained discharge, load removal near termination and at least
  five hours of quiet rest before accepting 0x06. LiFePO4 can require longer.
  Stop and review if the session is interrupted. Do not continue discharging
  to satisfy the monitor. Restarting a monitor cannot reconstruct missing data.
- `python3 setup/battery.py export` packages the most recent completed bench
  run for review, including before/after blocks, reference data and the log.
  The monitor screens for changed resistance data and plausible throughput,
  Qmax and full charge. These checks cannot certify calibration. Validate the
  reference pack and generate the programming file in bqStudio separately.

Restore the host after bench work, once the robot is back on normal power,
using `sudo systemctl start sourccey-host.service`. Confirm observations and
the battery status. None of these commands enables motor actions.

## Read the gauge directly

End all control sessions and park the robot before stopping the host.
Use SSH and keep the Pi and gauge on stable power throughout maintenance.

```sh
sudo systemctl stop sourccey-host.service
python3 setup/battery.py diagnose
```

The direct check reads device type, firmware, chemistry, Update Status and
battery measurements. The expected device and firmware are 0x0100 and 0x0201.
The standard GoldenMate profile targets chemistry 0x4203 and learned status 0x06.
Update Status describes learning progress. A 100% MaxError alone cannot
identify chemistry. See [TI's Update Status definitions](https://www.ti.com/lit/ug/sluuco5a/sluuco5a.pdf#page=30).

## Investigate a capacity mismatch

The standard pack is rated at 10 Ah (128 Wh). The kiosk flags inconsistent
capacity pairs and estimates above 12 Ah, hides those Ah values and prefixes the
reported percentage with ≈. The 20% margin is only a display sanity check.
Full setup warns about suspect readings and leaves the gauge untouched.
The live status command keeps raw readings available.

With the host stopped, `diagnose` compares design capacity, Qmax, reported and
unfiltered remaining and full charge, current scaling, cycle count and the
smoothing flag. It prints the raw CC Gain and CC Delta bytes for comparison.
See the [TI reference manual, chapters 2 and 3](https://www.ti.com/lit/ug/sluuco5a/sluuco5a.pdf).
A learned status does not validate current calibration.

Confirm the fitted shunt on the specific board revision and compare gauge
current against an independent reference at known loads. Verify calibration
and learning on a bench before distributing a profile.

## Setup checks and recovery

[Full setup](pi-install.md) checks the gauge under the exclusive hardware lock.
The check sends only identity queries and temporary page selectors. It verifies
the device, firmware, chemistry, Update Status and checksums of diagnostic
blocks. A sealed device keeps its protection. Unreadable blocks, inconsistent
capacities, factory profiles and partial learning produce warnings. Use
`--skip-battery` for other packs.

The Debian package, initial setup, kiosk and updater never program the
gauge. The separate tools under `debug/` are for people working from a source
checkout. They have no service or boot entry point.

## Inspect the running robot

Run `python3 debug/hardware.py` as the kiosk user. Use `--json` for raw host
data. A servo can report valid encoder ticks outside calibrated travel. The
host reports that connection with an `outside_travel` diagnostic and omits
the unsafe pose. The UI shows an amber indicator. Check physical alignment
and calibration before enabling motion. Never extend travel limits to clear
a warning.

A fresh gauge can report conflicting capacities. The hardware panel still
shows the connection and the navbar shows voltage in place of an uncertain
percentage. The battery panel labels the reported value as uncertain.
The original filtered values and unsmoothed capacity words remain available
for diagnosis. See TI's [TrueRC and TrueFCC definitions](https://www.ti.com/lit/ug/sluuco5a/sluuco5a.pdf#page=22).

## Manual BQ34Z100 bench tools

`debug/bq/` contains the Python 4S setup routine, FlashStream interpreter,
and two pinned GoldenMate profiles from the Vulcan Robotics Python robot
repository at `5495e79b22a6a70d5ff827bd5b62e8de2286a84b`. The original
command entry points are replaced by a guarded CLI. The data and firmware
digests match the Python kiosk before commit `467e6bc`. Keep LF line endings.

These checks parse the two images offline without opening the I2C bus.

```sh
python3 debug/bq34z100.py flash --profile df --dry-run
python3 debug/bq34z100.py flash --profile bq --dry-run
```

Use `status` while the host is running. For `diagnose`, `backup` or
`configure`, first follow the stopped-host instructions above. The original
setup and programming routines use smbus2. The configuration preview reads
the gauge and prints proposed changes. Flashing and starter configuration
are separate operations. Never run starter configuration over a learned pack.

Programming requires a matching factory gauge, verified pack and board,
independent stable bench power, an operator at a terminal, an explicit
`--apply` and typed confirmation. Only a validated factory fixture should
use these operations. The command checks identity and status again before
programming, and refuses sealed, unknown, partially learned or learned
profiles. The data profile is `df`. The `bq` profile includes firmware.
Do not interrupt writes. Keep the host stopped if verification fails.
A diagnostic backup cannot undo a firmware flash.
