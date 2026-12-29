# agentengine-dlss

Optional DLSS Super Resolution for a smaller player view. **Untested on a card.**
A default build uses no SDK. Asking for DLSS in that build returns a `Fault`
with setup instructions. Automatic selection never starts DLSS.

## Opt in

- Use a supported NVIDIA card and current Vulkan driver on Windows or Linux,
  x86_64 or aarch64, with the matching SDK libraries.
- Build with the `dlss` feature. `dlss_wgpu` 7.0.0 needs DLSS SDK 310.9.16
  and the Vulkan SDK at the absolute paths `DLSS_SDK` and `VULKAN_SDK`.
  It runs bindgen and compiles C even for `cargo check`. Install clang,
  libclang and a C toolchain for the target.
- Set `AGENTENGINE_DLSS_APP_ID` to the application's stable, nonzero project
  UUID and explicitly request `upscale = "dlss"` before opening the device.
  The player reads the variable only on a supported, explicitly requested
  path. This value stays out of preferences and saves. The Vulkan instance
  and device both need extensions discovered for that project. Restart when
  switching from an ordinary device. SDK initialization starts NGX feature
  update checks for Super Resolution and Ray Reconstruction.
- No SDK or runtime is included here. For x86_64 the wrapper lists
  `nvngx_dlss.dll` on Windows or `libnvidia-ngx-dlss.so.310.9.16` on Linux
  beside the executable. See the [wrapper's distribution instructions](https://docs.rs/crate/dlss_wgpu/7.0.0/source/README.md).

## Rendering

Prepare one scaler per camera and size during loading. Creation submits
setup commands. Give the scaler linear HDR colour after transparency,
reversed device depth, current minus previous UV with Y down, a reactive
mask, the applied shift in input pixels and the existing exposure multiplier.
The scaler supplies a unit exposure texture and a separate display image.

Submit its command buffer immediately after the ordinary encoder in the
same submission. Discard the scaler if encoding or submission fails or the
recording is abandoned. Only presentation advances the picture index.
On a recoverable fault use the same picture's inputs with fresh FSR history.

`cargo test -p agentengine-dlss --lib` exercises the default path and argument
checks without a window or GPU. An enabled build on an unsupported target
still reports a fault. It cannot check the native bindings.
