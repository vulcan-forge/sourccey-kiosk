# First robot trial

Use an already provisioned 64-bit test Pi with a backup image. Follow
[the reversible trial](../robot/README.md#try-the-prebuilt-package) to verify
an observation-only boot and rollback before changing the installed kiosk.
Keep drive power isolated. This archive does not replace the touchscreen.

For calibration and factory QA use the [matching development build](pi-install.md#development-build-on-a-test-pi)
and the [supervised bench procedure](../robot/README.md#full-branch-install-and-factory-qa).
Record the image and host versions, controller wiring, device mappings, measured
ranges, camera identities, wheel directions and any failed checks. Verify
physical stop latency, UI disconnect, startup with missing sensors, thermal
load and power recovery on the target hardware before customer deployment.
