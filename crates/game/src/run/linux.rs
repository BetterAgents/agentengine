//! The application ID on Wayland and the window class on X11 match the desktop entry.
use super::{Path, Pixels, WindowAttributes};
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::window::Icon;

pub(super) fn window(attrs: WindowAttributes, folder: &Path) -> WindowAttributes {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|item| item.path());
    let mut launchers = entries.filter(|path| path.extension().is_some_and(|ext| ext == "desktop"));
    let Some(file) = launchers.next() else { return attrs };
    let Some(id) = file.file_stem().and_then(|name| name.to_str()) else { return attrs };
    // A folder used for several exports might have an old entry. Don't guess which one to use.
    if launchers.next().is_some() {
        return attrs;
    }
    // winit uses the same pair of names for both window systems. X11 also takes the icon itself.
    let icon = Pixels::read_png(file.with_extension("png"))
        .ok()
        .and_then(|image| Icon::from_rgba(image.rgba, image.width, image.height).ok());
    attrs.with_name(id, id).with_window_icon(icon)
}
