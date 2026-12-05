//! The output mix: every slot's 20 ms block summed with its gain, then clamped. In place,
//! so the output callback never allocates.

use super::SAMPLE_RATE;

/// A gain change slides over this many samples (10 ms) and the block holds the new value after
/// it, so a slider or Deafen never clicks and nothing waits a whole block.
pub(crate) const RAMP: usize = SAMPLE_RATE as usize / 100;

/// The gain at sample `i` of a block: `from` sliding to `to` over [`RAMP`] samples.
fn gain_at(from: f32, to: f32, i: usize) -> f32 {
    if i >= RAMP {
        to
    } else {
        from + (to - from) * ((i + 1) as f32 / RAMP as f32)
    }
}

/// `acc += src * gain`, the gain sliding from `from` to `to` over the block's first [`RAMP`]
/// samples.
pub(crate) fn add_gain(acc: &mut [f32], src: &[f32], from: f32, to: f32) {
    if from == to {
        for (a, s) in acc.iter_mut().zip(src) {
            *a += *s * to;
        }
        return;
    }
    for (i, (a, s)) in acc.iter_mut().zip(src).enumerate() {
        *a += *s * gain_at(from, to, i);
    }
}

/// `acc += src * gain` for interleaved stereo `[L, R, ...]`, ramped by frame index.
pub(crate) fn add_gain_stereo(acc: &mut [f32], src: &[f32], from: f32, to: f32) {
    if from == to {
        for (a, s) in acc.iter_mut().zip(src) {
            *a += *s * to;
        }
        return;
    }
    let (acc_pairs, _) = acc.as_chunks_mut::<2>();
    let (src_pairs, _) = src.as_chunks::<2>();
    for (frame, (a, s)) in acc_pairs.iter_mut().zip(src_pairs).enumerate() {
        let g = gain_at(from, to, frame);
        a[0] += s[0] * g;
        a[1] += s[1] * g;
    }
}

/// `buf *= gain` for interleaved stereo `[L, R, ...]`, ramped by frame index.
pub(crate) fn scale_stereo(buf: &mut [f32], from: f32, to: f32) {
    if from == 1.0 && to == 1.0 {
        return;
    }
    let (pairs, _) = buf.as_chunks_mut::<2>();
    for (frame, lr) in pairs.iter_mut().enumerate() {
        let g = gain_at(from, to, frame);
        lr[0] *= g;
        lr[1] *= g;
    }
}

/// Keeps the mix inside full scale; NaN (a broken decoder) becomes silence.
pub(crate) fn clamp(buf: &mut [f32]) {
    for s in buf {
        *s = if s.is_nan() { 0.0 } else { s.clamp(-1.0, 1.0) };
    }
}
