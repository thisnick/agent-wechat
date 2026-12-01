//! Re-encode the CABAC layer of Vcodec1 P slices so that standard H.264 decoders show
//! skipped macroblocks where the sender meant them.
//!
//! H.264 gives a skipped macroblock (`P_Skip`) a motion vector predicted from its neighbours.
//! Vcodec1 always gives it the vector (0, 0). Everything else in the slice data is standard
//! H.264 syntax, and the vectors of coded blocks are predicted the standard way (with a
//! skipped neighbour counting as (0, 0)). So this module walks the macroblocks of a slice and
//! replaces each skipped macroblock whose predicted vector is not (0, 0) with an ordinary
//! 16x16 macroblock that names the vector (0, 0) and has no residual. All other syntax
//! elements keep their values; they are only coded again, because their CABAC contexts follow
//! from the neighbouring macroblocks.
//!
//! Only what Vcodec1 uses is handled: frame macroblocks, 4:2:0, 4x4 transform, one reference
//! picture per slice.

use anyhow::{bail, ensure, Context, Result};

/// Context variables used by P slices without the 8x8 transform: `ctxIdx` 0..=275.
const CONTEXTS: usize = 276;

/// Context of `mb_skip_flag` in P slices.
const CTX_MB_SKIP: usize = 11;
/// Context of the `mb_type` prefix in P slices.
const CTX_MB_TYPE_P: usize = 14;
/// Context of the `mb_type` suffix (an intra type) in P slices.
const CTX_MB_TYPE_INTRA: usize = 17;
/// Context of `sub_mb_type` in P slices.
const CTX_SUB_MB_TYPE: usize = 21;
/// Contexts of `mvd_l0`, horizontal and vertical.
const CTX_MVD: [usize; 2] = [40, 47];
/// Context of `mb_qp_delta`.
const CTX_QP_DELTA: usize = 60;
/// Context of `intra_chroma_pred_mode`.
const CTX_CHROMA_MODE: usize = 64;
/// Context of `prev_intra4x4_pred_mode_flag`; `rem_intra4x4_pred_mode` uses the next one.
const CTX_INTRA4_PRED: usize = 68;
/// Contexts of `coded_block_pattern`, luma and chroma.
const CTX_CBP_LUMA: usize = 73;
const CTX_CBP_CHROMA: usize = 77;

/// Residual block categories (`ctxBlockCat`).
const CAT_LUMA_DC: usize = 0;
const CAT_LUMA_AC: usize = 1;
const CAT_LUMA_4X4: usize = 2;
const CAT_CHROMA_DC: usize = 3;
const CAT_CHROMA_AC: usize = 4;
/// Per category: context offsets of `coded_block_flag`, `significant_coeff_flag`,
/// `last_significant_coeff_flag` and `coeff_abs_level_minus1`, and the coefficient count.
const CTX_CODED_BLOCK: [usize; 5] = [85, 89, 93, 97, 101];
const CTX_SIGNIFICANT: [usize; 5] = [105, 120, 134, 149, 152];
const CTX_LAST: [usize; 5] = [166, 181, 195, 210, 213];
const CTX_ABS_LEVEL: [usize; 5] = [227, 237, 247, 257, 266];
const COEFFICIENTS: [usize; 5] = [16, 15, 16, 4, 15];

/// Longest Exp-Golomb escape accepted in motion vector differences and coefficient levels.
const MAX_ESCAPE: u32 = 16;
/// Largest motion vector component H.264 allows, in quarter samples.
const MAX_VECTOR: i32 = 1 << 13;

/// What the rewrite needs to know about a slice.
#[derive(Clone, Copy, Debug)]
pub(super) struct SliceInfo {
    pub(super) width_mbs: usize,
    pub(super) height_mbs: usize,
    pub(super) first_mb: usize,
    /// `26 + pic_init_qp_minus26 + slice_qp_delta`.
    pub(super) qp: i32,
    pub(super) cabac_init_idc: usize,
}

/// The result of [`rewrite_skips`].
#[derive(Debug)]
pub(super) struct Rewritten {
    /// New slice data, or `None` when no skipped macroblock needs a different coding and the
    /// received data can be used as it is.
    pub(super) data: Option<Vec<u8>>,
    /// The macroblock after the slice's last one.
    pub(super) end_mb: usize,
}

/// Re-encode the CABAC slice data of a Vcodec1 P slice for a standard H.264 decoder.
///
/// Time and memory grow with the macroblocks in the slice, not with the picture size.
pub(super) fn rewrite_skips(info: &SliceInfo, data: &[u8]) -> Result<Rewritten> {
    let mut rewriter = Rewriter::new(info, data)?;
    rewriter.run()?;
    Ok(Rewritten {
        end_mb: info.first_mb + rewriter.mbs.len(),
        data: rewriter.changed.then_some(rewriter.encoder.bytes),
    })
}

/// One adaptive binary context.
#[derive(Clone, Copy, Debug)]
struct ContextState {
    state: u8,
    mps: bool,
}

type Contexts = [ContextState; CONTEXTS];

fn init_contexts(cabac_init_idc: usize, qp: i32) -> Result<Contexts> {
    let table = P_CONTEXT_INIT
        .get(cabac_init_idc)
        .context("Invalid Vcodec1 CABAC init index")?;
    ensure!((0..=51).contains(&qp), "Invalid Vcodec1 quantizer");
    Ok(std::array::from_fn(|index| {
        let (m, n) = table[index];
        let state = ((i32::from(m) * qp) >> 4) + i32::from(n);
        let state = state.clamp(1, 126);
        if state <= 63 {
            ContextState {
                state: (63 - state) as u8,
                mps: false,
            }
        } else {
            ContextState {
                state: (state - 64) as u8,
                mps: true,
            }
        }
    }))
}

impl ContextState {
    fn lps_range(self, range: u32) -> u32 {
        u32::from(RANGE_LPS[usize::from(self.state)][((range >> 6) & 3) as usize])
    }

    fn update(&mut self, bin: bool) {
        if bin == self.mps {
            self.state = (self.state + 1).min(62);
        } else {
            if self.state == 0 {
                self.mps = !self.mps;
            }
            self.state = NEXT_STATE_LPS[usize::from(self.state)];
        }
    }
}

/// CABAC arithmetic decoder (ITU-T H.264 9.3.3.2).
struct Decoder<'a> {
    data: &'a [u8],
    position: usize,
    range: u32,
    offset: u32,
    contexts: Contexts,
}

impl<'a> Decoder<'a> {
    fn new(data: &'a [u8], contexts: Contexts) -> Self {
        let mut decoder = Self {
            data,
            position: 0,
            range: 510,
            offset: 0,
            contexts,
        };
        for _ in 0..9 {
            decoder.offset = (decoder.offset << 1) | decoder.bit();
        }
        decoder
    }

    /// Next bit; zeros after the end, which [`Decoder::check`] reports.
    fn bit(&mut self) -> u32 {
        let byte = self.data.get(self.position / 8).copied().unwrap_or(0);
        let bit = (byte >> (7 - self.position % 8)) & 1;
        self.position += 1;
        u32::from(bit)
    }

    fn check(&self) -> Result<()> {
        ensure!(
            self.position <= self.data.len() * 8,
            "Vcodec1 slice data truncated"
        );
        Ok(())
    }

    fn renormalize(&mut self) {
        while self.range < 256 {
            self.range <<= 1;
            self.offset = (self.offset << 1) | self.bit();
        }
    }

    fn decision(&mut self, ctx: usize) -> bool {
        let context = &mut self.contexts[ctx];
        let lps = context.lps_range(self.range);
        self.range -= lps;
        let bin = if self.offset >= self.range {
            self.offset -= self.range;
            self.range = lps;
            !context.mps
        } else {
            context.mps
        };
        context.update(bin);
        self.renormalize();
        bin
    }

    fn bypass(&mut self) -> bool {
        self.offset = (self.offset << 1) | self.bit();
        let bin = self.offset >= self.range;
        if bin {
            self.offset -= self.range;
        }
        bin
    }

    fn terminate(&mut self) -> bool {
        self.range -= 2;
        if self.offset >= self.range {
            return true;
        }
        self.renormalize();
        false
    }
}

/// CABAC arithmetic encoder (ITU-T H.264 9.3.4.2).
struct Encoder {
    bytes: Vec<u8>,
    bit_count: usize,
    low: u32,
    range: u32,
    outstanding: usize,
    first: bool,
    contexts: Contexts,
}

impl Encoder {
    fn new(capacity: usize, contexts: Contexts) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
            bit_count: 0,
            low: 0,
            range: 510,
            outstanding: 0,
            first: true,
            contexts,
        }
    }

    fn write_bit(&mut self, bit: bool) {
        if self.bit_count.is_multiple_of(8) {
            self.bytes.push(0);
        }
        if bit {
            if let Some(last) = self.bytes.last_mut() {
                *last |= 0x80 >> (self.bit_count % 8);
            }
        }
        self.bit_count += 1;
    }

    fn put_bit(&mut self, bit: bool) {
        if self.first {
            self.first = false;
        } else {
            self.write_bit(bit);
        }
        while self.outstanding > 0 {
            self.write_bit(!bit);
            self.outstanding -= 1;
        }
    }

    fn renormalize(&mut self) {
        while self.range < 256 {
            if self.low < 256 {
                self.put_bit(false);
            } else if self.low >= 512 {
                self.low -= 512;
                self.put_bit(true);
            } else {
                self.low -= 256;
                self.outstanding += 1;
            }
            self.range <<= 1;
            self.low <<= 1;
        }
    }

    fn decision(&mut self, ctx: usize, bin: bool) {
        let context = &mut self.contexts[ctx];
        let lps = context.lps_range(self.range);
        self.range -= lps;
        if bin != context.mps {
            self.low += self.range;
            self.range = lps;
        }
        context.update(bin);
        self.renormalize();
    }

    fn bypass(&mut self, bin: bool) {
        self.low <<= 1;
        if bin {
            self.low += self.range;
        }
        if self.low >= 1024 {
            self.put_bit(true);
            self.low -= 1024;
        } else if self.low < 512 {
            self.put_bit(false);
        } else {
            self.low -= 512;
            self.outstanding += 1;
        }
    }

    fn terminate(&mut self, bin: bool) {
        self.range -= 2;
        if !bin {
            self.renormalize();
            return;
        }
        // Flush. The last bit written is the RBSP stop bit.
        self.low += self.range;
        self.range = 2;
        self.renormalize();
        self.put_bit((self.low >> 9) & 1 == 1);
        self.write_bit((self.low >> 8) & 1 == 1);
        self.write_bit(true);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MbKind {
    Inter,
    Intra4,
    Intra16,
}

impl MbKind {
    fn is_intra(self) -> bool {
        self != Self::Inter
    }
}

/// What later macroblocks need to know about a finished one.
#[derive(Clone, Copy, Debug)]
struct Macroblock {
    kind: MbKind,
    /// `mb_skip_flag` as received and as written.
    skipped_in: bool,
    skipped_out: bool,
    /// `coded_block_pattern`: luma in bits 0..=3, chroma in bits 4..=5.
    cbp: u8,
    chroma_mode: u8,
    /// `coded_block_flag` of the luma DC, Cb DC and Cr DC blocks.
    dc_coded: [bool; 3],
    /// `coded_block_flag` of the luma 4x4 blocks in raster order.
    luma_coded: [bool; 16],
    /// `coded_block_flag` of the Cb and Cr AC blocks in raster order.
    chroma_coded: [[bool; 4]; 2],
}

impl Macroblock {
    fn new(kind: MbKind) -> Self {
        Self {
            kind,
            skipped_in: false,
            skipped_out: false,
            cbp: 0,
            chroma_mode: 0,
            dc_coded: [false; 3],
            luma_coded: [false; 16],
            chroma_coded: [[false; 4]; 2],
        }
    }
}

type Vector = [i32; 2];

/// Motion of one finished 4x4 block.
#[derive(Clone, Copy, Debug)]
struct BlockMotion {
    inter: bool,
    vector: Vector,
    /// Absolute motion vector difference as received and as written.
    difference_in: Vector,
    difference_out: Vector,
}

impl BlockMotion {
    const INTRA: Self = Self {
        inter: false,
        vector: [0, 0],
        difference_in: [0, 0],
        difference_out: [0, 0],
    };
}

/// Luma 4x4 block order within a macroblock, as raster positions.
const LUMA_SCAN: [usize; 16] = [0, 1, 4, 5, 2, 3, 6, 7, 8, 9, 12, 13, 10, 11, 14, 15];

struct Rewriter<'a> {
    width: usize,
    height: usize,
    first_mb: usize,
    decoder: Decoder<'a>,
    encoder: Encoder,
    /// The slice's finished macroblocks, from `first_mb` on.
    mbs: Vec<Macroblock>,
    /// Motion of the finished 4x4 blocks, 16 per macroblock from `first_mb` on. The macroblock
    /// being read has entries too, `None` until a block's partition is read.
    motion: Vec<Option<BlockMotion>>,
    last_qp_delta: bool,
    changed: bool,
}

impl<'a> Rewriter<'a> {
    fn new(info: &SliceInfo, data: &'a [u8]) -> Result<Self> {
        let count = info.width_mbs * info.height_mbs;
        ensure!(
            info.first_mb < count,
            "Vcodec1 slice starts after the picture"
        );
        let contexts = init_contexts(info.cabac_init_idc, info.qp)?;
        Ok(Self {
            width: info.width_mbs,
            height: info.height_mbs,
            first_mb: info.first_mb,
            decoder: Decoder::new(data, contexts),
            encoder: Encoder::new(data.len() + 64, contexts),
            mbs: Vec::new(),
            motion: Vec::new(),
            last_qp_delta: false,
            changed: false,
        })
    }

    fn run(&mut self) -> Result<()> {
        for index in self.first_mb..self.width * self.height {
            self.motion.resize(self.motion.len() + 16, None);
            self.macroblock(index)?;
            self.decoder.check()?;
            let end = self.decoder.terminate();
            self.encoder.terminate(end);
            if end {
                return self.decoder.check();
            }
        }
        bail!("Vcodec1 slice data runs past the picture")
    }

    /// Copy one context-coded bin.
    fn decision(&mut self, ctx: usize) -> bool {
        let bin = self.decoder.decision(ctx);
        self.encoder.decision(ctx, bin);
        bin
    }

    /// Copy one equiprobable bin.
    fn bypass(&mut self) -> bool {
        let bin = self.decoder.bypass();
        self.encoder.bypass(bin);
        bin
    }

    fn left(&self, index: usize) -> Option<&Macroblock> {
        if index.is_multiple_of(self.width) {
            return None;
        }
        self.finished(index - 1)
    }

    fn above(&self, index: usize) -> Option<&Macroblock> {
        self.finished(index.checked_sub(self.width)?)
    }

    /// Macroblock `index`, if it belongs to this slice and is finished.
    fn finished(&self, index: usize) -> Option<&Macroblock> {
        self.mbs.get(index.checked_sub(self.first_mb)?)
    }

    /// Entries of `motion` of macroblock `index` of this slice.
    fn motion_start(&self, index: usize) -> usize {
        (index - self.first_mb) * 16
    }

    fn macroblock(&mut self, index: usize) -> Result<()> {
        let (mut ctx_in, mut ctx_out) = (CTX_MB_SKIP, CTX_MB_SKIP);
        for neighbour in [self.left(index), self.above(index)].into_iter().flatten() {
            ctx_in += usize::from(!neighbour.skipped_in);
            ctx_out += usize::from(!neighbour.skipped_out);
        }
        if self.decoder.decision(ctx_in) {
            self.skipped(index, ctx_out);
            return Ok(());
        }
        self.encoder.decision(ctx_out, false);

        if self.decision(CTX_MB_TYPE_P) {
            return self.intra(index);
        }
        let partitions: &[[usize; 4]] = if self.decision(CTX_MB_TYPE_P + 1) {
            if self.decision(CTX_MB_TYPE_P + 3) {
                &[[0, 0, 4, 2], [0, 2, 4, 2]]
            } else {
                &[[0, 0, 2, 4], [2, 0, 2, 4]]
            }
        } else if self.decision(CTX_MB_TYPE_P + 2) {
            &[]
        } else {
            &[[0, 0, 4, 4]]
        };
        if partitions.is_empty() {
            let mut kinds = [0usize; 4];
            for kind in &mut kinds {
                *kind = if self.decision(CTX_SUB_MB_TYPE) {
                    0
                } else if !self.decision(CTX_SUB_MB_TYPE + 1) {
                    1
                } else if self.decision(CTX_SUB_MB_TYPE + 2) {
                    2
                } else {
                    3
                };
            }
            for (part, kind) in kinds.into_iter().enumerate() {
                let (x, y) = ((part % 2) * 2, (part / 2) * 2);
                let (width, height) = [(2, 2), (2, 1), (1, 2), (1, 1)][kind];
                for dy in (0..2).step_by(height) {
                    for dx in (0..2).step_by(width) {
                        self.partition(index, [x + dx, y + dy, width, height], None)?;
                    }
                }
            }
        } else {
            // 16x8 and 8x16 partitions prefer one neighbour.
            for (part, &rect) in partitions.iter().enumerate() {
                let preferred = match rect {
                    [_, _, 4, 2] => Some(if part == 0 { 1 } else { 0 }),
                    [_, _, 2, 4] => Some(if part == 0 { 0 } else { 2 }),
                    _ => None,
                };
                self.partition(index, rect, preferred)?;
            }
        }
        let mut mb = Macroblock::new(MbKind::Inter);
        mb.cbp = self.coded_block_pattern(index);
        self.residual(index, mb)
    }

    /// A skipped macroblock: (0, 0) in Vcodec1, predicted in H.264.
    fn skipped(&mut self, index: usize, ctx_out: usize) {
        let mut mb = Macroblock::new(MbKind::Inter);
        mb.skipped_in = true;
        mb.skipped_out = self.predicted_skip(index) == [0, 0];
        self.encoder.decision(ctx_out, mb.skipped_out);
        let mut motion = BlockMotion {
            inter: true,
            ..BlockMotion::INTRA
        };
        if !mb.skipped_out {
            self.changed = true;
            // P_L0_16x16 naming the vector (0, 0), with nothing else coded.
            for ctx in 0..3 {
                self.encoder.decision(CTX_MB_TYPE_P + ctx, false);
            }
            let predicted = self.predicted(index, [0, 0, 4, 4], None);
            for (component, base) in CTX_MVD.into_iter().enumerate() {
                let difference = -predicted[component];
                let ctx = base + self.difference_context(index, 0, 0, component, false);
                encode_difference(&mut self.encoder, ctx, component, difference);
                motion.difference_out[component] = difference.abs();
            }
            for block in 0..4 {
                let ctx = self.cbp_luma_context(index, block, 0);
                self.encoder.decision(ctx, false);
            }
            let ctx = self.cbp_chroma_context(index, false);
            self.encoder.decision(ctx, false);
        }
        let start = self.motion_start(index);
        self.motion[start..start + 16].fill(Some(motion));
        self.mbs.push(mb);
        self.last_qp_delta = false;
    }

    fn intra(&mut self, index: usize) -> Result<()> {
        let start = self.motion_start(index);
        self.motion[start..start + 16].fill(Some(BlockMotion::INTRA));
        let ctx = CTX_MB_TYPE_INTRA;
        if !self.decision(ctx) {
            for _ in 0..16 {
                if !self.decision(CTX_INTRA4_PRED) {
                    for _ in 0..3 {
                        self.decision(CTX_INTRA4_PRED + 1);
                    }
                }
            }
            let mut mb = Macroblock::new(MbKind::Intra4);
            mb.chroma_mode = self.chroma_mode(index);
            mb.cbp = self.coded_block_pattern(index);
            return self.residual(index, mb);
        }
        ensure!(
            !self.decoder.terminate(),
            "Unsupported Vcodec1 PCM macroblock"
        );
        self.encoder.terminate(false);
        let mut mb = Macroblock::new(MbKind::Intra16);
        if self.decision(ctx + 1) {
            mb.cbp |= 0x0f;
        }
        if self.decision(ctx + 2) {
            mb.cbp |= if self.decision(ctx + 2) { 0x20 } else { 0x10 };
        }
        self.decision(ctx + 3);
        self.decision(ctx + 3);
        mb.chroma_mode = self.chroma_mode(index);
        self.residual(index, mb)
    }

    fn chroma_mode(&mut self, index: usize) -> u8 {
        let ctx = CTX_CHROMA_MODE
            + [self.left(index), self.above(index)]
                .into_iter()
                .flatten()
                .filter(|mb| mb.chroma_mode != 0)
                .count();
        if !self.decision(ctx) {
            0
        } else if !self.decision(CTX_CHROMA_MODE + 3) {
            1
        } else if !self.decision(CTX_CHROMA_MODE + 3) {
            2
        } else {
            3
        }
    }

    /// Context of the luma coded-block bin for 8x8 block `block`, after the bins in `luma`.
    fn cbp_luma_context(&self, index: usize, block: usize, luma: u8) -> usize {
        let outside = |mb: Option<&Macroblock>, bit: u8| mb.is_some_and(|mb| mb.cbp & bit == 0);
        let left = if block % 2 == 1 {
            luma & (1 << (block - 1)) == 0
        } else {
            outside(self.left(index), 1 << (block + 1))
        };
        let above = if block >= 2 {
            luma & (1 << (block - 2)) == 0
        } else {
            outside(self.above(index), 1 << (block + 2))
        };
        CTX_CBP_LUMA + usize::from(left) + 2 * usize::from(above)
    }

    /// Context of the first (any chroma) or second (chroma AC) chroma coded-block bin.
    fn cbp_chroma_context(&self, index: usize, second: bool) -> usize {
        let set = |mb: Option<&Macroblock>| {
            mb.is_some_and(|mb| {
                if second {
                    mb.cbp >> 4 == 2
                } else {
                    mb.cbp >> 4 != 0
                }
            })
        };
        CTX_CBP_CHROMA
            + usize::from(set(self.left(index)))
            + 2 * usize::from(set(self.above(index)))
            + 4 * usize::from(second)
    }

    fn coded_block_pattern(&mut self, index: usize) -> u8 {
        let mut cbp = 0;
        for block in 0..4 {
            let ctx = self.cbp_luma_context(index, block, cbp);
            cbp |= u8::from(self.decision(ctx)) << block;
        }
        let ctx = self.cbp_chroma_context(index, false);
        if self.decision(ctx) {
            let ctx = self.cbp_chroma_context(index, true);
            cbp |= if self.decision(ctx) { 0x20 } else { 0x10 };
        }
        cbp
    }

    /// Motion of the 4x4 block at `(x, y)` (in blocks), or `None` outside the part of this
    /// slice that is already decoded.
    fn block_motion(&self, x: isize, y: isize) -> Option<&BlockMotion> {
        let x = usize::try_from(x).ok().filter(|&x| x < self.width * 4)?;
        let y = usize::try_from(y).ok().filter(|&y| y < self.height * 4)?;
        let index = (y / 4) * self.width + x / 4;
        let start = index.checked_sub(self.first_mb)? * 16;
        self.motion.get(start + (y % 4) * 4 + x % 4)?.as_ref()
    }

    fn block_origin(&self, index: usize, x: usize, y: usize) -> (isize, isize) {
        (
            ((index % self.width) * 4 + x) as isize,
            ((index / self.width) * 4 + y) as isize,
        )
    }

    /// Predicted motion vector of the partition `[x, y, width, height]` (in 4x4 blocks) of
    /// macroblock `index`. `preferred` is the neighbour (0 left, 1 above, 2 above-right) whose
    /// vector a 16x8 or 8x16 partition takes when that neighbour is inter coded.
    fn predicted(&self, index: usize, rect: [usize; 4], preferred: Option<usize>) -> Vector {
        let (x, y) = self.block_origin(index, rect[0], rect[1]);
        let left = self.block_motion(x - 1, y);
        let above = self.block_motion(x, y - 1);
        let diagonal = self
            .block_motion(x + rect[2] as isize, y - 1)
            .or_else(|| self.block_motion(x - 1, y - 1));
        let neighbours = [left, above, diagonal];
        if let Some(motion) = preferred.and_then(|which| neighbours[which]) {
            if motion.inter {
                return motion.vector;
            }
        }
        if above.is_none() && diagonal.is_none() {
            return left.map_or([0, 0], |motion| motion.vector);
        }
        let mut inter = neighbours
            .into_iter()
            .flatten()
            .filter(|motion| motion.inter);
        if let (Some(only), None) = (inter.next(), inter.next()) {
            return only.vector;
        }
        let vector = |which: usize| neighbours[which].map_or([0, 0], |motion| motion.vector);
        let (a, b, c) = (vector(0), vector(1), vector(2));
        std::array::from_fn(|component| median(a[component], b[component], c[component]))
    }

    /// The vector H.264 gives a skipped macroblock.
    fn predicted_skip(&self, index: usize) -> Vector {
        let (x, y) = self.block_origin(index, 0, 0);
        for neighbour in [self.block_motion(x - 1, y), self.block_motion(x, y - 1)] {
            match neighbour {
                None => return [0, 0],
                Some(motion) if motion.inter && motion.vector == [0, 0] => return [0, 0],
                Some(_) => {}
            }
        }
        self.predicted(index, [0, 0, 4, 4], None)
    }

    /// Context increment of a motion vector difference of the partition at block `(x, y)`.
    fn difference_context(
        &self,
        index: usize,
        x: usize,
        y: usize,
        component: usize,
        received: bool,
    ) -> usize {
        let (x, y) = self.block_origin(index, x, y);
        let sum: i32 = [self.block_motion(x - 1, y), self.block_motion(x, y - 1)]
            .into_iter()
            .flatten()
            .map(|motion| {
                if received {
                    motion.difference_in[component]
                } else {
                    motion.difference_out[component]
                }
            })
            .sum();
        usize::from(sum > 2) + usize::from(sum > 32)
    }

    fn partition(
        &mut self,
        index: usize,
        rect: [usize; 4],
        preferred: Option<usize>,
    ) -> Result<()> {
        let [x, y, width, height] = rect;
        let mut motion = BlockMotion {
            inter: true,
            vector: self.predicted(index, rect, preferred),
            ..BlockMotion::INTRA
        };
        for (component, base) in CTX_MVD.into_iter().enumerate() {
            let ctx = base + self.difference_context(index, x, y, component, true);
            let difference = decode_difference(&mut self.decoder, ctx, component)?;
            let ctx = base + self.difference_context(index, x, y, component, false);
            encode_difference(&mut self.encoder, ctx, component, difference);
            motion.vector[component] += difference;
            ensure!(
                motion.vector[component].abs() <= MAX_VECTOR,
                "Vcodec1 motion vector out of range"
            );
            motion.difference_in[component] = difference.abs();
            motion.difference_out[component] = difference.abs();
        }
        for row in y..y + height {
            let start = self.motion_start(index) + row * 4 + x;
            self.motion[start..start + width].fill(Some(motion));
        }
        Ok(())
    }

    /// `mb_qp_delta` and the residual blocks of a macroblock, then record it.
    fn residual(&mut self, index: usize, mut mb: Macroblock) -> Result<()> {
        if mb.cbp == 0 && mb.kind != MbKind::Intra16 {
            self.last_qp_delta = false;
            self.mbs.push(mb);
            return Ok(());
        }
        let mut ctx = usize::from(self.last_qp_delta);
        let mut value = 0u32;
        while self.decision(CTX_QP_DELTA + ctx) {
            ctx = 2 + (ctx >> 1);
            value += 1;
            ensure!(value <= 104, "Invalid Vcodec1 quantizer step");
        }
        self.last_qp_delta = value != 0;

        if mb.kind == MbKind::Intra16 {
            mb.dc_coded[0] = self.dc_block(index, &mb, CAT_LUMA_DC, 0)?;
        }
        for (block, &position) in LUMA_SCAN.iter().enumerate() {
            if mb.cbp & (1 << (block / 4)) == 0 {
                continue;
            }
            let category = if mb.kind == MbKind::Intra16 {
                CAT_LUMA_AC
            } else {
                CAT_LUMA_4X4
            };
            let left = match position % 4 {
                0 => self.left(index).map(|left| left.luma_coded[position + 3]),
                _ => Some(mb.luma_coded[position - 1]),
            };
            let above = match position / 4 {
                0 => self
                    .above(index)
                    .map(|above| above.luma_coded[position + 12]),
                _ => Some(mb.luma_coded[position - 4]),
            };
            mb.luma_coded[position] = self.block(category, &mb, left, above)?;
        }
        if mb.cbp >> 4 != 0 {
            for plane in 0..2 {
                mb.dc_coded[1 + plane] = self.dc_block(index, &mb, CAT_CHROMA_DC, 1 + plane)?;
            }
        }
        if mb.cbp >> 4 == 2 {
            for plane in 0..2 {
                for position in 0..4 {
                    let left = match position % 2 {
                        0 => self
                            .left(index)
                            .map(|left| left.chroma_coded[plane][position + 1]),
                        _ => Some(mb.chroma_coded[plane][position - 1]),
                    };
                    let above = match position / 2 {
                        0 => self
                            .above(index)
                            .map(|above| above.chroma_coded[plane][position + 2]),
                        _ => Some(mb.chroma_coded[plane][position - 2]),
                    };
                    mb.chroma_coded[plane][position] =
                        self.block(CAT_CHROMA_AC, &mb, left, above)?;
                }
            }
        }
        self.mbs.push(mb);
        Ok(())
    }

    fn dc_block(
        &mut self,
        index: usize,
        mb: &Macroblock,
        category: usize,
        which: usize,
    ) -> Result<bool> {
        let left = self.left(index).map(|left| left.dc_coded[which]);
        let above = self.above(index).map(|above| above.dc_coded[which]);
        self.block(category, mb, left, above)
    }

    /// One residual block. Returns its `coded_block_flag`. A neighbouring block outside the
    /// slice counts as coded for intra macroblocks and as not coded for inter ones.
    fn block(
        &mut self,
        category: usize,
        mb: &Macroblock,
        left: Option<bool>,
        above: Option<bool>,
    ) -> Result<bool> {
        let left = left.unwrap_or(mb.kind.is_intra());
        let above = above.unwrap_or(mb.kind.is_intra());
        let ctx = CTX_CODED_BLOCK[category] + usize::from(left) + 2 * usize::from(above);
        if !self.decision(ctx) {
            return Ok(false);
        }
        let count = COEFFICIENTS[category];
        let mut coefficients = 0;
        let mut last = false;
        for position in 0..count - 1 {
            let offset = if category == CAT_CHROMA_DC {
                position.min(2)
            } else {
                position
            };
            if self.decision(CTX_SIGNIFICANT[category] + offset) {
                coefficients += 1;
                if self.decision(CTX_LAST[category] + offset) {
                    last = true;
                    break;
                }
            }
        }
        if !last {
            // The last coefficient is significant when none before it was the last one.
            coefficients += 1;
        }
        let (mut ones, mut larger) = (0usize, 0usize);
        for _ in 0..coefficients {
            let base = CTX_ABS_LEVEL[category];
            let first = if larger != 0 { 0 } else { (1 + ones).min(4) };
            if self.decision(base + first) {
                let limit = if category == CAT_CHROMA_DC { 3 } else { 4 };
                let next = base + 5 + larger.min(limit);
                let mut prefix = 1;
                while prefix < 14 && self.decision(next) {
                    prefix += 1;
                }
                if prefix == 14 {
                    let mut k = 0;
                    while self.bypass() {
                        k += 1;
                        ensure!(k <= MAX_ESCAPE, "Invalid Vcodec1 coefficient level");
                    }
                    for _ in 0..k {
                        self.bypass();
                    }
                }
                larger += 1;
            } else {
                ones += 1;
            }
            self.bypass(); // sign
        }
        Ok(true)
    }
}

fn median(a: i32, b: i32, c: i32) -> i32 {
    a.max(b).min(a.min(b).max(c))
}

/// Context of bin `bin` (1..=8) of a motion vector difference prefix.
fn difference_bin(component: usize, bin: i32) -> usize {
    CTX_MVD[component] + 2 + (bin as usize).min(4)
}

/// Read one motion vector difference component; `ctx` is the context of its first bin.
fn decode_difference(decoder: &mut Decoder<'_>, ctx: usize, component: usize) -> Result<i32> {
    if !decoder.decision(ctx) {
        return Ok(0);
    }
    let mut value = 1;
    while value < 9 && decoder.decision(difference_bin(component, value)) {
        value += 1;
    }
    if value == 9 {
        let mut k = 3;
        while decoder.bypass() {
            value += 1 << k;
            k += 1;
            ensure!(k <= MAX_ESCAPE, "Invalid Vcodec1 motion vector difference");
        }
        for shift in (0..k).rev() {
            value += i32::from(decoder.bypass()) << shift;
        }
    }
    Ok(if decoder.bypass() { -value } else { value })
}

/// Write one motion vector difference component; `ctx` is the context of its first bin.
fn encode_difference(encoder: &mut Encoder, ctx: usize, component: usize, difference: i32) {
    let magnitude = difference.abs();
    encoder.decision(ctx, magnitude != 0);
    if magnitude == 0 {
        return;
    }
    for bin in 1..magnitude.min(9) {
        encoder.decision(difference_bin(component, bin), true);
    }
    if magnitude < 9 {
        encoder.decision(difference_bin(component, magnitude), false);
    } else {
        let mut rest = magnitude - 9;
        let mut k = 3;
        while rest >= 1 << k {
            encoder.bypass(true);
            rest -= 1 << k;
            k += 1;
        }
        encoder.bypass(false);
        for shift in (0..k).rev() {
            encoder.bypass((rest >> shift) & 1 == 1);
        }
    }
    encoder.bypass(difference < 0);
}

/// `rangeTabLPS` (ITU-T H.264 Table 9-44).
#[rustfmt::skip]
const RANGE_LPS: [[u8; 4]; 64] = [
    [128, 176, 208, 240], [128, 167, 197, 227], [128, 158, 187, 216], [123, 150, 178, 205],
    [116, 142, 169, 195], [111, 135, 160, 185], [105, 128, 152, 175], [100, 122, 144, 166],
    [95, 116, 137, 158], [90, 110, 130, 150], [85, 104, 123, 142], [81, 99, 117, 135],
    [77, 94, 111, 128], [73, 89, 105, 122], [69, 85, 100, 116], [66, 80, 95, 110],
    [62, 76, 90, 104], [59, 72, 86, 99], [56, 69, 81, 94], [53, 65, 77, 89],
    [51, 62, 73, 85], [48, 59, 69, 80], [46, 56, 66, 76], [43, 53, 63, 72],
    [41, 50, 59, 69], [39, 48, 56, 65], [37, 45, 54, 62], [35, 43, 51, 59],
    [33, 41, 48, 56], [32, 39, 46, 53], [30, 37, 43, 50], [29, 35, 41, 48],
    [27, 33, 39, 45], [26, 31, 37, 43], [24, 30, 35, 41], [23, 28, 33, 39],
    [22, 27, 32, 37], [21, 26, 30, 35], [20, 24, 29, 33], [19, 23, 27, 31],
    [18, 22, 26, 30], [17, 21, 25, 28], [16, 20, 23, 27], [15, 19, 22, 25],
    [14, 18, 21, 24], [14, 17, 20, 23], [13, 16, 19, 22], [12, 15, 18, 21],
    [12, 14, 17, 20], [11, 14, 16, 19], [11, 13, 15, 18], [10, 12, 15, 17],
    [10, 12, 14, 16], [9, 11, 13, 15], [9, 11, 12, 14], [8, 10, 12, 14],
    [8, 9, 11, 13], [7, 9, 11, 12], [7, 9, 10, 12], [7, 8, 10, 11],
    [6, 8, 9, 11], [6, 7, 9, 10], [6, 7, 8, 9], [2, 2, 2, 2],
];

/// `transIdxLPS` (ITU-T H.264 Table 9-45).
#[rustfmt::skip]
const NEXT_STATE_LPS: [u8; 64] = [
    0, 0, 1, 2, 2, 4, 4, 5, 6, 7, 8, 9, 9, 11, 11, 12,
    13, 13, 15, 15, 16, 16, 18, 18, 19, 19, 21, 21, 22, 22, 23, 24,
    24, 25, 26, 26, 27, 27, 28, 29, 29, 30, 30, 30, 31, 32, 32, 33,
    33, 33, 34, 34, 35, 35, 35, 36, 36, 36, 37, 37, 37, 38, 38, 63,
];

/// `(m, n)` for `ctxIdx` 0..=275 in P slices, per `cabac_init_idc` (ITU-T H.264 Tables 9-12 to
/// 9-23).
#[rustfmt::skip]
const P_CONTEXT_INIT: [[(i8, i8); CONTEXTS]; 3] = [
    [
        (20, -15), (2, 54), (3, 74), (20, -15), (2, 54), (3, 74), (-28, 127), (-23, 104),
        (-6, 53), (-1, 54), (7, 51), (23, 33), (23, 2), (21, 0), (1, 9), (0, 49),
        (-37, 118), (5, 57), (-13, 78), (-11, 65), (1, 62), (12, 49), (-4, 73), (17, 50),
        (18, 64), (9, 43), (29, 0), (26, 67), (16, 90), (9, 104), (-46, 127), (-20, 104),
        (1, 67), (-13, 78), (-11, 65), (1, 62), (-6, 86), (-17, 95), (-6, 61), (9, 45),
        (-3, 69), (-6, 81), (-11, 96), (6, 55), (7, 67), (-5, 86), (2, 88), (0, 58),
        (-3, 76), (-10, 94), (5, 54), (4, 69), (-3, 81), (0, 88), (-7, 67), (-5, 74),
        (-4, 74), (-5, 80), (-7, 72), (1, 58), (0, 41), (0, 63), (0, 63), (0, 63),
        (-9, 83), (4, 86), (0, 97), (-7, 72), (13, 41), (3, 62), (0, 45), (-4, 78),
        (-3, 96), (-27, 126), (-28, 98), (-25, 101), (-23, 67), (-28, 82), (-20, 94), (-16, 83),
        (-22, 110), (-21, 91), (-18, 102), (-13, 93), (-29, 127), (-7, 92), (-5, 89), (-7, 96),
        (-13, 108), (-3, 46), (-1, 65), (-1, 57), (-9, 93), (-3, 74), (-9, 92), (-8, 87),
        (-23, 126), (5, 54), (6, 60), (6, 59), (6, 69), (-1, 48), (0, 68), (-4, 69),
        (-8, 88), (-2, 85), (-6, 78), (-1, 75), (-7, 77), (2, 54), (5, 50), (-3, 68),
        (1, 50), (6, 42), (-4, 81), (1, 63), (-4, 70), (0, 67), (2, 57), (-2, 76),
        (11, 35), (4, 64), (1, 61), (11, 35), (18, 25), (12, 24), (13, 29), (13, 36),
        (-10, 93), (-7, 73), (-2, 73), (13, 46), (9, 49), (-7, 100), (9, 53), (2, 53),
        (5, 53), (-2, 61), (0, 56), (0, 56), (-13, 63), (-5, 60), (-1, 62), (4, 57),
        (-6, 69), (4, 57), (14, 39), (4, 51), (13, 68), (3, 64), (1, 61), (9, 63),
        (7, 50), (16, 39), (5, 44), (4, 52), (11, 48), (-5, 60), (-1, 59), (0, 59),
        (22, 33), (5, 44), (14, 43), (-1, 78), (0, 60), (9, 69), (11, 28), (2, 40),
        (3, 44), (0, 49), (0, 46), (2, 44), (2, 51), (0, 47), (4, 39), (2, 62),
        (6, 46), (0, 54), (3, 54), (2, 58), (4, 63), (6, 51), (6, 57), (7, 53),
        (6, 52), (6, 55), (11, 45), (14, 36), (8, 53), (-1, 82), (7, 55), (-3, 78),
        (15, 46), (22, 31), (-1, 84), (25, 7), (30, -7), (28, 3), (28, 4), (32, 0),
        (34, -1), (30, 6), (30, 6), (32, 9), (31, 19), (26, 27), (26, 30), (37, 20),
        (28, 34), (17, 70), (1, 67), (5, 59), (9, 67), (16, 30), (18, 32), (18, 35),
        (22, 29), (24, 31), (23, 38), (18, 43), (20, 41), (11, 63), (9, 59), (9, 64),
        (-1, 94), (-2, 89), (-9, 108), (-6, 76), (-2, 44), (0, 45), (0, 52), (-3, 64),
        (-2, 59), (-4, 70), (-4, 75), (-8, 82), (-17, 102), (-9, 77), (3, 24), (0, 42),
        (0, 48), (0, 55), (-6, 59), (-7, 71), (-12, 83), (-11, 87), (-30, 119), (1, 58),
        (-3, 29), (-1, 36), (1, 38), (2, 43), (-6, 55), (0, 58), (0, 64), (-3, 74),
        (-10, 90), (0, 70), (-4, 29), (5, 31), (7, 42), (1, 59), (-2, 58), (-3, 72),
        (-3, 81), (-11, 97), (0, 58), (8, 5), (10, 14), (14, 18), (13, 27), (2, 40),
        (0, 58), (-3, 70), (-6, 79), (-8, 85),
    ],
    [
        (20, -15), (2, 54), (3, 74), (20, -15), (2, 54), (3, 74), (-28, 127), (-23, 104),
        (-6, 53), (-1, 54), (7, 51), (22, 25), (34, 0), (16, 0), (-2, 9), (4, 41),
        (-29, 118), (2, 65), (-6, 71), (-13, 79), (5, 52), (9, 50), (-3, 70), (10, 54),
        (26, 34), (19, 22), (40, 0), (57, 2), (41, 36), (26, 69), (-45, 127), (-15, 101),
        (-4, 76), (-6, 71), (-13, 79), (5, 52), (6, 69), (-13, 90), (0, 52), (8, 43),
        (-2, 69), (-5, 82), (-10, 96), (2, 59), (2, 75), (-3, 87), (-3, 100), (1, 56),
        (-3, 74), (-6, 85), (0, 59), (-3, 81), (-7, 86), (-5, 95), (-1, 66), (-1, 77),
        (1, 70), (-2, 86), (-5, 72), (0, 61), (0, 41), (0, 63), (0, 63), (0, 63),
        (-9, 83), (4, 86), (0, 97), (-7, 72), (13, 41), (3, 62), (13, 15), (7, 51),
        (2, 80), (-39, 127), (-18, 91), (-17, 96), (-26, 81), (-35, 98), (-24, 102), (-23, 97),
        (-27, 119), (-24, 99), (-21, 110), (-18, 102), (-36, 127), (0, 80), (-5, 89), (-7, 94),
        (-4, 92), (0, 39), (0, 65), (-15, 84), (-35, 127), (-2, 73), (-12, 104), (-9, 91),
        (-31, 127), (3, 55), (7, 56), (7, 55), (8, 61), (-3, 53), (0, 68), (-7, 74),
        (-9, 88), (-13, 103), (-13, 91), (-9, 89), (-14, 92), (-8, 76), (-12, 87), (-23, 110),
        (-24, 105), (-10, 78), (-20, 112), (-17, 99), (-78, 127), (-70, 127), (-50, 127), (-46, 127),
        (-4, 66), (-5, 78), (-4, 71), (-8, 72), (2, 59), (-1, 55), (-7, 70), (-6, 75),
        (-8, 89), (-34, 119), (-3, 75), (32, 20), (30, 22), (-44, 127), (0, 54), (-5, 61),
        (0, 58), (-1, 60), (-3, 61), (-8, 67), (-25, 84), (-14, 74), (-5, 65), (5, 52),
        (2, 57), (0, 61), (-9, 69), (-11, 70), (18, 55), (-4, 71), (0, 58), (7, 61),
        (9, 41), (18, 25), (9, 32), (5, 43), (9, 47), (0, 44), (0, 51), (2, 46),
        (19, 38), (-4, 66), (15, 38), (12, 42), (9, 34), (0, 89), (4, 45), (10, 28),
        (10, 31), (33, -11), (52, -43), (18, 15), (28, 0), (35, -22), (38, -25), (34, 0),
        (39, -18), (32, -12), (102, -94), (0, 0), (56, -15), (33, -4), (29, 10), (37, -5),
        (51, -29), (39, -9), (52, -34), (69, -58), (67, -63), (44, -5), (32, 7), (55, -29),
        (32, 1), (0, 0), (27, 36), (33, -25), (34, -30), (36, -28), (38, -28), (38, -27),
        (34, -18), (35, -16), (34, -14), (32, -8), (37, -6), (35, 0), (30, 10), (28, 18),
        (26, 25), (29, 41), (0, 75), (2, 72), (8, 77), (14, 35), (18, 31), (17, 35),
        (21, 30), (17, 45), (20, 42), (18, 45), (27, 26), (16, 54), (7, 66), (16, 56),
        (11, 73), (10, 67), (-10, 116), (-23, 112), (-15, 71), (-7, 61), (0, 53), (-5, 66),
        (-11, 77), (-9, 80), (-9, 84), (-10, 87), (-34, 127), (-21, 101), (-3, 39), (-5, 53),
        (-7, 61), (-11, 75), (-15, 77), (-17, 91), (-25, 107), (-25, 111), (-28, 122), (-11, 76),
        (-10, 44), (-10, 52), (-10, 57), (-9, 58), (-16, 72), (-7, 69), (-4, 69), (-5, 74),
        (-9, 86), (2, 66), (-9, 34), (1, 32), (11, 31), (5, 52), (-2, 55), (-2, 67),
        (0, 73), (-8, 89), (3, 52), (7, 4), (10, 8), (17, 8), (16, 19), (3, 37),
        (-1, 61), (-5, 73), (-1, 70), (-4, 78),
    ],
    [
        (20, -15), (2, 54), (3, 74), (20, -15), (2, 54), (3, 74), (-28, 127), (-23, 104),
        (-6, 53), (-1, 54), (7, 51), (29, 16), (25, 0), (14, 0), (-10, 51), (-3, 62),
        (-27, 99), (26, 16), (-4, 85), (-24, 102), (5, 57), (6, 57), (-17, 73), (14, 57),
        (20, 40), (20, 10), (29, 0), (54, 0), (37, 42), (12, 97), (-32, 127), (-22, 117),
        (-2, 74), (-4, 85), (-24, 102), (5, 57), (-6, 93), (-14, 88), (-6, 44), (4, 55),
        (-11, 89), (-15, 103), (-21, 116), (19, 57), (20, 58), (4, 84), (6, 96), (1, 63),
        (-5, 85), (-13, 106), (5, 63), (6, 75), (-3, 90), (-1, 101), (3, 55), (-4, 79),
        (-2, 75), (-12, 97), (-7, 50), (1, 60), (0, 41), (0, 63), (0, 63), (0, 63),
        (-9, 83), (4, 86), (0, 97), (-7, 72), (13, 41), (3, 62), (7, 34), (-9, 88),
        (-20, 127), (-36, 127), (-17, 91), (-14, 95), (-25, 84), (-25, 86), (-12, 89), (-17, 91),
        (-31, 127), (-14, 76), (-18, 103), (-13, 90), (-37, 127), (11, 80), (5, 76), (2, 84),
        (5, 78), (-6, 55), (4, 61), (-14, 83), (-37, 127), (-5, 79), (-11, 104), (-11, 91),
        (-30, 127), (0, 65), (-2, 79), (0, 72), (-4, 92), (-6, 56), (3, 68), (-8, 71),
        (-13, 98), (-4, 86), (-12, 88), (-5, 82), (-3, 72), (-4, 67), (-8, 72), (-16, 89),
        (-9, 69), (-1, 59), (5, 66), (4, 57), (-4, 71), (-2, 71), (2, 58), (-1, 74),
        (-4, 44), (-1, 69), (0, 62), (-7, 51), (-4, 47), (-6, 42), (-3, 41), (-6, 53),
        (8, 76), (-9, 78), (-11, 83), (9, 52), (0, 67), (-5, 90), (1, 67), (-15, 72),
        (-5, 75), (-8, 80), (-21, 83), (-21, 64), (-13, 31), (-25, 64), (-29, 94), (9, 75),
        (17, 63), (-8, 74), (-5, 35), (-2, 27), (13, 91), (3, 65), (-7, 69), (8, 77),
        (-10, 66), (3, 62), (-3, 68), (-20, 81), (0, 30), (1, 7), (-3, 23), (-21, 74),
        (16, 66), (-23, 124), (17, 37), (44, -18), (50, -34), (-22, 127), (4, 39), (0, 42),
        (7, 34), (11, 29), (8, 31), (6, 37), (7, 42), (3, 40), (8, 33), (13, 43),
        (13, 36), (4, 47), (3, 55), (2, 58), (6, 60), (8, 44), (11, 44), (14, 42),
        (7, 48), (4, 56), (4, 52), (13, 37), (9, 49), (19, 58), (10, 48), (12, 45),
        (0, 69), (20, 33), (8, 63), (35, -18), (33, -25), (28, -3), (24, 10), (27, 0),
        (34, -14), (52, -44), (39, -24), (19, 17), (31, 25), (36, 29), (24, 33), (34, 15),
        (30, 20), (22, 73), (20, 34), (19, 31), (27, 44), (19, 16), (15, 36), (15, 36),
        (21, 28), (25, 21), (30, 20), (31, 12), (27, 16), (24, 42), (0, 93), (14, 56),
        (15, 57), (26, 38), (-24, 127), (-24, 115), (-22, 82), (-9, 62), (0, 53), (0, 59),
        (-14, 85), (-13, 89), (-13, 94), (-11, 92), (-29, 127), (-21, 100), (-14, 57), (-12, 67),
        (-11, 71), (-10, 77), (-21, 85), (-16, 88), (-23, 104), (-15, 98), (-37, 127), (-10, 82),
        (-8, 48), (-8, 61), (-8, 66), (-7, 70), (-14, 75), (-10, 79), (-9, 83), (-12, 92),
        (-18, 108), (-4, 79), (-22, 69), (-16, 75), (-2, 58), (1, 58), (-13, 78), (-9, 83),
        (-4, 81), (-13, 99), (-13, 81), (-6, 38), (-13, 62), (-6, 58), (-2, 59), (-16, 73),
        (-10, 76), (-13, 86), (-9, 83), (-10, 87),
    ],
];

#[cfg(test)]
mod tests {
    use super::*;

    struct Sample {
        info: SliceInfo,
        received: Vec<u8>,
        rewritten: Option<Vec<u8>>,
    }

    /// P slices of the kinds and sizes x264 produces; see the fixture's description.
    fn samples() -> Vec<Sample> {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../fixtures/vcodec1-p-slices.json")).unwrap();
        let number = |value: &serde_json::Value| value.as_u64().unwrap() as usize;
        let samples: Vec<_> = fixture["slices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|slice| Sample {
                info: SliceInfo {
                    width_mbs: number(&fixture["widthMbs"]),
                    height_mbs: number(&fixture["heightMbs"]),
                    first_mb: number(&slice["firstMb"]),
                    qp: number(&slice["qp"]) as i32,
                    cabac_init_idc: number(&slice["cabacInitIdc"]),
                },
                received: hex::decode(slice["received"].as_str().unwrap()).unwrap(),
                rewritten: slice["rewritten"]
                    .as_str()
                    .map(|data| hex::decode(data).unwrap()),
            })
            .collect();
        assert!(samples.iter().any(|sample| sample.rewritten.is_none()));
        assert!((0..3).all(|idc| samples
            .iter()
            .any(|sample| sample.info.cabac_init_idc == idc && sample.rewritten.is_some())));
        samples
    }

    fn run<'a>(info: &SliceInfo, data: &'a [u8]) -> Rewriter<'a> {
        let mut rewriter = Rewriter::new(info, data).unwrap();
        rewriter.run().unwrap();
        rewriter
    }

    #[test]
    fn skipped_macroblocks_name_their_vector() {
        for sample in samples() {
            let rewritten = rewrite_skips(&sample.info, &sample.received).unwrap();
            assert_eq!(rewritten.data, sample.rewritten);
            let end = if sample.info.first_mb == 0 { 12 } else { 24 };
            assert_eq!(rewritten.end_mb, end);
        }
    }

    #[test]
    fn slices_without_such_macroblocks_are_coded_the_same() {
        for sample in samples() {
            if sample.rewritten.is_none() {
                let rewriter = run(&sample.info, &sample.received);
                // Encoders may choose the bits that follow the last bin differently.
                let length = sample.received.len();
                assert_eq!(rewriter.encoder.bytes.len(), length);
                assert_eq!(
                    rewriter.encoder.bytes[..length - 1],
                    sample.received[..length - 1]
                );
            }
        }
    }

    #[test]
    fn rewritten_slices_keep_every_vector_and_need_no_further_change() {
        let vectors = |info: &SliceInfo, data: &[u8]| -> Vec<_> {
            run(info, data)
                .motion
                .iter()
                .map(|block| block.map(|block| (block.inter, block.vector)))
                .collect()
        };
        for Sample {
            info,
            received,
            rewritten,
        } in samples()
        {
            let Some(rewritten) = rewritten else { continue };
            assert_eq!(rewrite_skips(&info, &rewritten).unwrap().data, None);
            assert_eq!(vectors(&info, &received), vectors(&info, &rewritten));
        }
    }

    #[test]
    fn still_pictures_stay_as_they_are() {
        // Every macroblock skipped: the predicted vectors are all (0, 0).
        let info = SliceInfo {
            width_mbs: 6,
            height_mbs: 4,
            first_mb: 0,
            qp: 30,
            cabac_init_idc: 0,
        };
        let mut encoder = Encoder::new(16, init_contexts(0, info.qp).unwrap());
        for index in 0..24 {
            encoder.decision(CTX_MB_SKIP, true);
            encoder.terminate(index == 23);
        }
        assert_eq!(rewrite_skips(&info, &encoder.bytes).unwrap().data, None);
    }

    #[test]
    fn motion_vector_differences_round_trip() {
        let contexts = init_contexts(1, 30).unwrap();
        let values: Vec<i32> = (-40..=40)
            .chain([-500, 70, 1000, -16_384, 16_384])
            .collect();
        let mut encoder = Encoder::new(0, contexts);
        for &value in &values {
            encode_difference(&mut encoder, CTX_MVD[1], 1, value);
        }
        encoder.terminate(true);
        let mut decoder = Decoder::new(&encoder.bytes, contexts);
        for &value in &values {
            assert_eq!(
                decode_difference(&mut decoder, CTX_MVD[1], 1).unwrap(),
                value
            );
        }
        assert!(decoder.terminate());
        decoder.check().unwrap();
    }

    #[test]
    fn damaged_slices_fail_without_panicking() {
        for sample in samples() {
            // x264 ends a slice with the byte that holds the stop bit, so every shorter slice
            // is incomplete.
            for length in 0..sample.received.len() {
                assert!(rewrite_skips(&sample.info, &sample.received[..length]).is_err());
            }
            for bit in 0..sample.received.len() * 8 {
                let mut damaged = sample.received.clone();
                damaged[bit / 8] ^= 0x80 >> (bit % 8);
                let _ = rewrite_skips(&sample.info, &damaged);
            }
        }
    }

    #[test]
    fn invalid_slice_headers_fail() {
        let sample = &samples()[0];
        let info = sample.info;
        for info in [
            SliceInfo {
                first_mb: 24,
                ..info
            },
            SliceInfo {
                cabac_init_idc: 3,
                ..info
            },
            SliceInfo { qp: 52, ..info },
            SliceInfo { qp: -1, ..info },
        ] {
            assert!(rewrite_skips(&info, &sample.received).is_err());
        }
    }
}
