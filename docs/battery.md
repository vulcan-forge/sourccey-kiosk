# Battery diagnostics and recovery

These commands use the kiosk login on the Pi and the installed Sourccey runtime.
Run them from the kiosk repository. Use the standard GoldenMate 12.8 V 10 Ah
4S LiFePO4 pack only. The gauge ID cannot identify the physical battery.

## Check a running robot

Run `python3 setup/battery.py status` for the latest host sample. This is also
the default command. It does not start a second gauge reader. The JSON contains
raw values, including suspect readings. Check the warning below the sample
before relying on the charge estimate. A MaxError of 90% or more triggers a red
warning and suppresses the charge estimate. A high error alone never triggers a
reflash. The reported capacity is a gauge estimate, not a measured pack rating.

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
  It is a diagnostic snapshot, not a full firmware recovery file.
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
  Neither the setup image nor its pinned checksum is replaced.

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
The GoldenMate image targets chemistry 0x4203 and learned status 0x06.
Update Status describes learning progress. A 100% MaxError alone cannot
identify chemistry. See [TI's Update Status definitions](https://www.ti.com/lit/ug/sluuco5a/sluuco5a.pdf#page=30).

## Investigate a capacity mismatch

The standard pack is rated at 10 Ah (128 Wh). The kiosk flags inconsistent
capacity pairs and estimates above 12 Ah, hides those Ah values and prefixes the
reported percentage with ≈. The 20% margin is a display sanity check, not a
calibration factor. Full setup warns about suspect readings without retrying
programming. The live status command keeps raw readings available.

With the host stopped, `diagnose` compares design capacity, Qmax, reported and
unfiltered remaining and full charge, current scaling, cycle count and the
smoothing flag. It prints the raw CC Gain and CC Delta bytes for comparison.
See the [TI reference manual, chapters 2 and 3](https://www.ti.com/lit/ug/sluuco5a/sluuco5a.pdf).
A learned status does not validate current calibration.

Before replacing the commissioning image, confirm the fitted shunt on the
specific board revision and compare gauge current against an independent
reference at known loads. The Python correction is configured resistance
divided by actual resistance. Giving both inputs the same value always gives
a multiplier of one. Verify the calibration and learning cycle on a bench
before distributing new learned data.

## Restore the gauge

Manual reflashing overwrites calibration and learned data, even on a working
gauge. Save the diagnostic output first. A dry run verifies the installed
image checksum and parses the commands without programming the gauge.

```sh
python3 setup/battery.py reflash --dry-run
```

For a data-only restore, run `python3 setup/battery.py reflash --confirm-goldenmate`.
This uses the same data image as full setup.

Only for firmware recovery on a responding, compatible gauge, first run
`python3 setup/battery.py reflash --firmware --dry-run`. To replace both firmware
and data, run `python3 setup/battery.py reflash --firmware --confirm-goldenmate`.
Interrupting programming can leave the gauge unusable. Do not disconnect power
or start other battery tools. The script does not attempt blind ROM recovery.

After any write, the tool checks for 0x4203 and 0x06. If verification fails,
keep the host stopped and investigate before retrying. After a successful
check, verify plausible pack voltage and current direction, then run
`sudo systemctl start sourccey-host.service`.

## Automatic commissioning

[Full setup](pi-install.md) loads data only on the supported firmware with
chemistry 0x0107 and Update Status 0x00 or 0x04. It preserves other profiles.
Use `--skip-battery` for other packs. UI updates and runtime repair do not
program the gauge. Both images and the FlashStream runner come from the
installed, pinned robot package.
