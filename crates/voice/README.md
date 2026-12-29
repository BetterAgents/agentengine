# agentengine-voice

`Mic` supplies mono samples at 48 kHz, `Line` carries packets of 20 ms, and `Ear` receives decoded samples
for each speaker. An optional [audio](../audio) tap supplies a copy of the loudspeakers.
The game provides the connection and chooses who hears whom.

The interfaces are present. Starting voice currently returns a fault and opens no device.
Run `cargo test -p agentengine-voice` without a microphone or a network.
