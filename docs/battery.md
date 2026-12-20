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
