//! Keep the command line small. The Vulkan tools can also see a driver on a machine without a display.
use super::{Check, ask, check, program_of};

pub(super) fn tools() -> Vec<Check> {
    let mut checks = Vec::new();
    if ["cc", "c++"].iter().any(|name| ask(name, &["--version"]).is_none()) {
        checks.push(check("compiler", "missing C or C++ compiler", "install build-essential on Debian or Ubuntu"));
    }
    if ask("pkg-config", &["--exists", "alsa", "libudev"]).is_none() {
        let fix = "install pkg-config, libasound2-dev and libudev-dev on Debian or Ubuntu";
        checks.push(check("libraries", "pkg-config cannot find ALSA and libudev", fix));
    }
    checks
}

pub(super) fn graphics() -> Vec<Check> {
    if !program_of("vulkaninfo").is_file() {
        let fix = "install vulkan-tools on Debian or Ubuntu so doctor can check the driver";
        return vec![check("graphics", "no vulkaninfo", fix)];
    }
    let summary = ask("vulkaninfo", &["--summary"]).unwrap_or_default();
    let software = std::env::var("AGENTENGINE_GPU").as_deref() == Ok("software");
    vec![drivers(&summary, software)]
}

fn drivers(summary: &str, software: bool) -> Check {
    let mut names = Vec::new();
    let mut hardware = false;
    for device in summary.split("\nGPU") {
        let field = |name| {
            device
                .lines()
                .filter_map(|line| line.split_once('='))
                .find(|(key, _)| key.trim() == name)
                .map_or("", |(_, value)| value.trim())
        };
        let name = field("deviceName");
        let mesa = |s: &str| s.starts_with("llvmpipe") || s.starts_with("lavapipe");
        let cpu = field("deviceType").ends_with("_CPU");
        let lavapipe = cpu && (mesa(name) || mesa(field("driverName")));
        if !name.is_empty() && (!software || lavapipe) {
            names.push(name);
            hardware |= !cpu;
        }
    }
    if !names.is_empty() {
        let driver = if hardware { "Vulkan" } else { "software Vulkan (critic times only the ticks)" };
        return check("graphics", format!("{} with {driver}", names.join(", ")), "");
    }
    if software {
        let fix = "install libvulkan1 and mesa-vulkan-drivers on Debian or Ubuntu, or unset AGENTENGINE_GPU";
        return check("graphics", "no lavapipe for AGENTENGINE_GPU=software", fix);
    }
    let fix = "install a Vulkan driver for your card, or libvulkan1 and mesa-vulkan-drivers on Debian or Ubuntu";
    check("graphics", "no Vulkan driver reported by vulkaninfo --summary", fix)
}

#[test]
fn software_needs_mesas_cpu_driver_even_when_a_card_is_present() {
    let card = "GPU0:\n  deviceType = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU\n  deviceName = Card";
    let both = format!("{card}\nGPU1:\n  deviceType = PHYSICAL_DEVICE_TYPE_CPU\n  deviceName = llvmpipe (LLVM)");
    assert_eq!(drivers(&both, false).found, "Card, llvmpipe (LLVM) with Vulkan");
    assert_eq!(drivers(&both, true).found, "llvmpipe (LLVM) with software Vulkan (critic times only the ticks)");
    let cpu = both.strip_prefix(card).unwrap();
    assert_eq!(drivers(cpu, false).found, drivers(&both, true).found);
    assert!(drivers(card, true).fix.contains("unset AGENTENGINE_GPU"));
    assert!(drivers("", false).fix.contains("mesa-vulkan-drivers"));
}
