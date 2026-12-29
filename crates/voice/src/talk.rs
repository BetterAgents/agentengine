// Keep the device and codec dependencies checked until the worker uses them.
use {cpal as _, opus_pure as _, sonora as _};

/// Converts microphone samples to packets of speech.
pub struct Talker;
