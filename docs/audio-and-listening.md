# Audio checks

The Rust host serves the kiosk at `/run/sourccey-host/audio-control`.
Provisioning supplies the trusted ALSA routes in `/etc/sourccey-kiosk/events.json`.
Factory QA checks the microphone and speaker routes without capturing sound.
A missing or ambiguous device fails that check. Verify card assignments with
`arecord -l` and `aplay -l` on the Pi.

Use the local Audio screen to authorize and run the speaker or microphone
test. Listen to verify the path and quality. The native diagnostic does not
save a recording. Mixer adjustment and remote audio streaming are outside
this native implementation.
