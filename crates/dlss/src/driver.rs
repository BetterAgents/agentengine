//! The unsupported build has no way to obtain a session or a scaler.
use crate::{
    Inputs,
    picture::{Arguments, Mode},
};
use agentengine_core::{Fault, Result};
use std::{convert::Infallible, ops::RangeInclusive};
use wgpu::{Adapter, CommandBuffer, CommandEncoder, Device, DeviceDescriptor, Instance, Queue, TextureView};

fn reason() -> Fault {
    if cfg!(feature = "dlss") {
        Fault::new("DLSS Super Resolution is unavailable on this platform")
            .fix("Use FSR, or use a supported NVIDIA Vulkan device on Windows or Linux (x86_64 or aarch64)")
    } else {
        Fault::new("DLSS Super Resolution is disabled in this build").fix(
            "Use FSR, or install the DLSS 310.9.16 and Vulkan SDKs and clang, then build with the dlss feature on Windows or Linux",
        )
    }
}

pub(super) fn available() -> Result {
    Err(reason())
}

pub(super) fn instance(_: Option<&str>) -> Result<(Instance, Sdk)> {
    Err(reason())
}

pub(super) struct Sdk(Infallible);
pub(super) type Feature = Sdk;

impl Sdk {
    pub(super) fn device(self, _: &Adapter, _: &DeviceDescriptor<'_>) -> Result<(Device, Queue, Result<Sdk>)> {
        match self.0 {}
    }

    pub(super) fn prepare(
        &self,
        _: &Adapter,
        _: &Device,
        _: &Queue,
        _: [u32; 2],
        _: Mode,
    ) -> Result<(Feature, RangeInclusive<[u32; 2]>)> {
        match self.0 {}
    }

    pub(super) fn live(&self, _: &TextureView) -> bool {
        match self.0 {}
    }

    pub(super) fn render(
        &mut self,
        _: &mut CommandEncoder,
        _: &Inputs<'_>,
        _: &TextureView,
        _: &TextureView,
        _: Arguments,
    ) -> Result<CommandBuffer> {
        match self.0 {}
    }
}
