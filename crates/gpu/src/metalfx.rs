//! MetalFX temporal upscaling between the passes of a [`Graph`], on a Mac.
//!
//! The framework is loaded when somebody asks for it. Linking it would keep a program from starting on
//! a system before macOS 13. The selectors and types are those of `MTLFXTemporalScaler.h`.
use crate::{Gpu, Graph, HDR, Submission, texture};
use agentengine_core::{Fault, Result};
use objc2::{
    ffi, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject, ProtocolObject},
    sel,
};
use std::{
    ptr,
    sync::{OnceLock, Weak},
};
use wgpu::{hal::api::Metal, *};

type Object = Retained<AnyObject>;

/// The pixel format of each texture for wgpu and as `MTLPixelFormat`.
const COLOR: (TextureFormat, usize) = (HDR, 115);
const DEPTH: (TextureFormat, usize) = (TextureFormat::R32Float, 55);
const VECTORS: (TextureFormat, usize) = (TextureFormat::Rg16Float, 65);
const REACTIVE: (TextureFormat, usize) = (TextureFormat::R8Unorm, 10);
const EXPOSURE: (TextureFormat, usize) = (TextureFormat::R16Float, 25);
/// `MTLCommandBufferStatusError`.
const FAILED: usize = 5;

/// What one picture gives. All but the numbers are whole textures of the size of the scene.
pub struct Picture<'a> {
    /// Linear light, `Rgba16Float`, with `exposure` already in it.
    pub color: &'a TextureView,
    /// `R32Float`, one next to the eye and zero far away.
    pub depth: &'a TextureView,
    /// `Rg16Float`, from the last place to this one in fractions of the picture, right and down, without the jitter.
    pub vectors: &'a TextureView,
    /// `R8Unorm`, one where earlier pictures say nothing.
    pub reactive: &'a TextureView,
    /// How far the scene was moved for this picture, in its pixels, right and down.
    pub jitter: [f32; 2],
    pub exposure: f32,
    /// Forget all earlier pictures.
    pub reset: bool,
}

/// The history of one view with one size of the scene and one of the display.
pub struct Scaler {
    object: Object,
    /// An older system has no mask.
    masked: bool,
    render: [u32; 2],
    exposure: TextureView,
    output: TextureView,
    last: Option<Recording>,
    retired: bool,
}

// SAFETY: Objective-C objects of Metal may move to another thread. Only `&mut self` uses the scaler.
unsafe impl Send for Scaler {}

struct Recording {
    open: Weak<()>,
    submission: Submission,
    commands: Object,
}

fn fault(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("Choose another way to upscale, or the full size of the display")
}

/// The class that makes scalers, or nothing on a system without it.
fn descriptor() -> Option<&'static AnyClass> {
    static CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
    *CLASS.get_or_init(|| {
        let path = c"/System/Library/Frameworks/MetalFX.framework";
        // SAFETY: both classes of Foundation have these methods, and the framework is never unloaded.
        unsafe {
            let path: Option<Object> = msg_send![AnyClass::get(c"NSString")?, stringWithUTF8String: path.as_ptr()];
            let bundle: Option<Object> = msg_send![AnyClass::get(c"NSBundle")?, bundleWithPath: &*path?];
            let _: bool = msg_send![&*bundle?, load];
        }
        AnyClass::get(c"MTLFXTemporalScalerDescriptor")
    })
}

fn object<P: ?Sized>(of: &ProtocolObject<P>) -> Object {
    // SAFETY: every protocol object is an object, and this adds a reference of its own.
    unsafe { Retained::retain(ptr::from_ref(of).cast::<AnyObject>().cast_mut()) }.expect("a reference is not null")
}

fn responds(object: &AnyObject, selector: objc2::runtime::Sel) -> bool {
    // SAFETY: the descriptor is an NSObject.
    unsafe { msg_send![object, respondsToSelector: selector] }
}

/// The scale of each side has to be one that the card can do. A rounded side can lie outside.
fn check(render: [u32; 2], display: [u32; 2], [least, most]: [f32; 2]) -> Result<()> {
    let fits = |i: usize| (least..=most).contains(&(display[i] as f32 / render[i] as f32));
    if render.contains(&0) || !fits(0) || !fits(1) {
        let ([w, h], [x, y]) = (render, display);
        return Err(Fault::new(format!("MetalFX cannot upscale {w} by {h} to {x} by {y}")).fix(format!(
            "Draw the scene with a height between {} and {}",
            (y as f32 / most).ceil(),
            (y as f32 / least).floor()
        )));
    }
    Ok(())
}

impl Scaler {
    /// This compiles what the card needs, so do it while loading.
    pub fn new(gpu: &Gpu, render: [u32; 2], display: [u32; 2]) -> Result<Self> {
        autoreleasepool(|_| Self::prepare(gpu, descriptor(), render, display))
    }

    fn prepare(gpu: &Gpu, class: Option<&AnyClass>, render: [u32; 2], display: [u32; 2]) -> Result<Self> {
        // The scales came with macOS 14.
        let class = class
            .filter(|class| class.class_method(sel!(supportedInputContentMaxScaleForDevice:)).is_some())
            .ok_or_else(|| fault("MetalFX needs macOS 14 or later"))?;
        // SAFETY: this only takes a reference to the device.
        let metal = unsafe { gpu.device.as_hal::<Metal>() }.map(|device| object(&**device.raw_device()));
        let metal = &*metal.ok_or_else(|| fault("MetalFX needs a card that runs Metal"))?;
        // SAFETY: the class has these methods, and each takes a device.
        let scales = unsafe {
            if !msg_send![class, supportsDevice: metal] {
                let name = gpu.adapter.get_info().name;
                return Err(fault(format!("MetalFX does not run on {name}")));
            }
            [
                msg_send![class, supportedInputContentMinScaleForDevice: metal],
                msg_send![class, supportedInputContentMaxScaleForDevice: metal],
            ]
        };
        check(render, display, scales)?;
        // SAFETY: a new descriptor. The numbers are NSUInteger as in the header, also the pixel formats.
        let (made, masked): (Option<Object>, bool) = unsafe {
            let made: Object = msg_send![class, new];
            let [w, h, x, y] = [render[0], render[1], display[0], display[1]].map(|n| n as usize);
            let _: () = msg_send![&made, setInputWidth: w];
            let _: () = msg_send![&made, setInputHeight: h];
            let _: () = msg_send![&made, setOutputWidth: x];
            let _: () = msg_send![&made, setOutputHeight: y];
            let _: () = msg_send![&made, setColorTextureFormat: COLOR.1];
            let _: () = msg_send![&made, setDepthTextureFormat: DEPTH.1];
            let _: () = msg_send![&made, setMotionTextureFormat: VECTORS.1];
            let _: () = msg_send![&made, setOutputTextureFormat: COLOR.1];
            // Compile now, and not in the background of the first pictures.
            let _: () = msg_send![&made, setRequiresSynchronousInitialization: true];
            // The mask came with macOS 14.4.
            let masked = responds(&made, sel!(setReactiveMaskTextureEnabled:));
            if masked {
                let _: () = msg_send![&made, setReactiveMaskTextureEnabled: true];
                let _: () = msg_send![&made, setReactiveMaskTextureFormat: REACTIVE.1];
            }
            (msg_send![&made, newTemporalScalerWithDevice: metal], masked)
        };
        let object = made.ok_or_else(|| fault("MetalFX made no scaler for this card and size"))?;
        let make = |label, [width, height]: [u32; 2], format, usage| {
            let size = Extent3d { width, height, depth_or_array_layers: 1 };
            let usage = TextureUsages::TEXTURE_BINDING | usage;
            texture(&gpu.device, label, size, format, 1, usage).create_view(&Default::default())
        };
        let written = TextureUsages::STORAGE_BINDING | TextureUsages::RENDER_ATTACHMENT;
        let output = make("MetalFX", display, COLOR.0, written);
        let exposure = make("MetalFX exposure", [1, 1], EXPOSURE.0, TextureUsages::COPY_DST);
        gpu.check()?;
        Ok(Self { object, masked, render, exposure, output, last: None, retired: false })
    }

    /// Upscale one picture and go on with the graph. All its passes have to be over.
    ///
    /// After an error the scaler is retired, and no picture gets anything from it again.
    pub fn record(&mut self, gpu: &Gpu, graph: &mut Graph, picture: &Picture<'_>) -> Result<TextureView> {
        let done = autoreleasepool(|_| self.encode(gpu, graph, picture));
        self.retired |= done.is_err();
        done.map(|()| self.output.clone())
    }

    fn encode(&mut self, gpu: &Gpu, graph: &mut Graph, picture: &Picture<'_>) -> Result<()> {
        // The scaler counts what it encodes. Once such commands never reach the card, the next ones wait for
        // them until the system stops the card, and forgetting the history does not help.
        if let Some(last) = &self.last {
            // SAFETY: the status of a command buffer is an NSUInteger.
            let status: usize = unsafe { msg_send![&last.commands, status] };
            self.retired |= last.open.strong_count() > 0 || !last.submission.submitted() || status == FAILED;
        }
        if self.retired {
            return Err(fault("MetalFX lost a picture that was recorded and not drawn"));
        }
        // Take all textures first. wgpu holds a lock while it gives out its commands.
        let inputs = [
            (picture.color, COLOR, self.render),
            (picture.depth, DEPTH, self.render),
            (picture.vectors, VECTORS, self.render),
            (picture.reactive, REACTIVE, self.render),
            (&self.exposure, EXPOSURE, [1, 1]),
        ];
        let mut textures = Vec::with_capacity(inputs.len() + 1);
        for (view, (format, native), size) in inputs {
            let t = view.texture();
            let whole = t.dimension() == TextureDimension::D2
                && (t.depth_or_array_layers(), t.mip_level_count(), t.sample_count()) == (1, 1, 1);
            if t.format() != format || [t.width(), t.height()] != size || !whole {
                let [w, h] = size;
                return Err(fault(format!("MetalFX needs a whole {format:?} texture of {w} by {h}")));
            }
            textures.push(raw(t, native)?);
        }
        let output = raw(self.output.texture(), COLOR.1)?;
        let mut own = gpu.device.create_command_encoder(&CommandEncoderDescriptor { label: Some("MetalFX") });
        let (scaler, [w, h]) = (&*self.object, self.render);
        // SAFETY: nothing else is recorded in this encoder, and the callback neither ends nor submits it. The
        // textures have the formats, sizes and uses that the scaler was made for.
        let commands = unsafe {
            own.as_hal_mut::<Metal, _, _>(|encoder| {
                let commands = object(encoder?.raw_command_buffer()?);
                // The commands keep the textures by themselves, and the scaler this way.
                static KEY: u8 = 0;
                ffi::objc_setAssociatedObject(
                    Retained::as_ptr(&commands).cast_mut(),
                    ptr::from_ref(&KEY).cast(),
                    Retained::as_ptr(&self.object).cast_mut(),
                    ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
                );
                let _: () = msg_send![scaler, setInputContentWidth: w as usize];
                let _: () = msg_send![scaler, setInputContentHeight: h as usize];
                let _: () = msg_send![scaler, setColorTexture: &*textures[0]];
                let _: () = msg_send![scaler, setDepthTexture: &*textures[1]];
                let _: () = msg_send![scaler, setMotionTexture: &*textures[2]];
                if self.masked {
                    let _: () = msg_send![scaler, setReactiveMaskTexture: &*textures[3]];
                }
                let _: () = msg_send![scaler, setExposureTexture: &*textures[4]];
                let _: () = msg_send![scaler, setOutputTexture: &*output];
                // It divides the colour by the one and multiplies it by the other.
                let _: () = msg_send![scaler, setPreExposure: picture.exposure];
                let _: () = msg_send![scaler, setJitterOffsetX: picture.jitter[0]];
                let _: () = msg_send![scaler, setJitterOffsetY: picture.jitter[1]];
                // It wants pixels, and the way back to the last place.
                let _: () = msg_send![scaler, setMotionVectorScaleX: -(w as f32)];
                let _: () = msg_send![scaler, setMotionVectorScaleY: -(h as f32)];
                let _: () = msg_send![scaler, setDepthReversed: true];
                let _: () = msg_send![scaler, setReset: picture.reset || self.last.is_none()];
                let _: () = msg_send![scaler, encodeToCommandBuffer: &*commands];
                Some(commands)
            })
        };
        let commands = commands.ok_or_else(|| fault("MetalFX got no commands from Metal"))?;
        let exposure = self.exposure.texture();
        let bytes = half(picture.exposure).to_le_bytes();
        gpu.queue.write_texture(exposure.as_image_copy(), &bytes, TexelCopyBufferLayout::default(), exposure.size());
        if self.last.is_none() {
            // wgpu does not see the native write, and would clear a texture that it believes to be new.
            let clear = Operations { load: LoadOp::Clear(Color::TRANSPARENT), store: StoreOp::Store };
            let output =
                RenderPassColorAttachment { view: &self.output, depth_slice: None, resolve_target: None, ops: clear };
            graph.render("MetalFX output", &[Some(output)], None);
        }
        self.last = Some(Recording { open: graph.recording(), submission: graph.submission(), commands });
        graph.insert(gpu, own.finish());
        gpu.check()
    }
}

/// The bits of the nearest number with 16 bits. An exposure is above zero.
fn half(value: f32) -> u16 {
    const SMALLEST: u32 = 113 << 23;
    let bits = value.clamp(f32::from_bits(SMALLEST), 65504.).to_bits();
    ((bits - (112 << 23) + (1 << 12)) >> 13) as u16
}

/// The texture of Metal, if it is of this format.
fn raw(texture: &Texture, format: usize) -> Result<Object> {
    // SAFETY: this only takes a reference. The lock ends with the statement.
    let native = unsafe { texture.as_hal::<Metal>() }.map(|texture| object(texture.raw_handle()));
    let native = native.ok_or_else(|| fault("MetalFX got a texture that is not there any more"))?;
    // SAFETY: the format of a texture is an NSUInteger.
    let own: usize = unsafe { msg_send![&native, pixelFormat] };
    if own != format {
        return Err(fault(format!("MetalFX needs a texture with the Metal format {format}, not {own}")));
    }
    Ok(native)
}

#[cfg(test)]
mod tests;
