//! The same encoder runs on each cooker. Keep the choice of instruction set and the stopping rule fixed.
use ktx::astcenc::*;
use std::sync::Mutex;

pub(super) struct Encoder(Box<AstcencContext>);

impl Encoder {
    pub(super) fn new(side: u32, thorough: bool) -> Result<Self, AstcencError> {
        let effort = if thorough { ASTCENC_PRE_THOROUGH } else { ASTCENC_PRE_MEDIUM };
        // Material shaders apply their own colour conversion. The card samples the stored bytes as UNORM.
        let mut config =
            astcenc_config_init(AstcencProfile::Ldr, side, side, 1, effort, ASTCENC_FLG_USE_DECODE_UNORM8)?;
        // The preset computes this early exit with the platform logarithm.
        config.tune_db_limit = 60.;
        astcenc_context_alloc_isa(&config, 1, AstcencIsa::Baseline).map(Self)
    }

    pub(super) fn write(&mut self, w: u32, h: u32, rgba: &[u8], blocks: &mut [u8]) -> Result<(), AstcencError> {
        let image = AstcencImage { dim_x: w, dim_y: h, dim_z: 1, data: AstcencImageData::U8(vec![rgba.to_vec()]) };
        astcenc_compress_image(&self.0, &image, &AstcencSwizzle::RGBA, &Mutex::new(blocks), 0)?;
        astcenc_compress_reset(&mut self.0)
    }
}
