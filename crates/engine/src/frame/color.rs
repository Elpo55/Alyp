pub(super) fn swap_rb(bytes: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("ssse3") {
        return unsafe { x86::swap(bytes) };
    }
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    let bytes = neon(bytes);
    scalar(bytes);
}

fn scalar(bytes: &mut [u8]) {
    for pixel in bytes.as_chunks_mut::<3>().0 {
        pixel.swap(0, 2);
    }
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
fn neon(bytes: &mut [u8]) -> &mut [u8] {
    use std::arch::aarch64::{uint8x16x3_t, vld3q_u8, vst3q_u8};
    let (blocks, tail) = bytes.as_chunks_mut::<48>();
    for pixels in blocks {
        unsafe {
            let uint8x16x3_t(b, g, r) = vld3q_u8(pixels.as_ptr());
            vst3q_u8(pixels.as_mut_ptr(), uint8x16x3_t(r, g, b));
        }
    }
    tail
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::*;
    use wide::bytemuck::cast;

    #[inline]
    #[target_feature(enable = "ssse3")]
    fn select<const OUTPUT: usize, const INPUT: usize>(lane: __m128i) -> __m128i {
        let mask = const {
            let mut offsets = [0xffu8; 16];
            let mut i = 0;
            while i < 16 {
                let out = OUTPUT * 16 + i;
                let input = out / 3 * 3 + 2 - out % 3;
                if input / 16 == INPUT {
                    offsets[i] = (input % 16) as u8;
                }
                i += 1;
            }
            offsets
        };
        _mm_shuffle_epi8(lane, cast(mask))
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn swap(bytes: &mut [u8]) {
        let (blocks, tail) = bytes.as_chunks_mut::<48>();
        for pixels in blocks {
            let [a, b, c]: [__m128i; 3] = cast(*pixels);
            let first = _mm_or_si128(select::<0, 0>(a), select::<0, 1>(b));
            let middle = _mm_or_si128(
                _mm_or_si128(select::<1, 0>(a), select::<1, 1>(b)),
                select::<1, 2>(c),
            );
            let last = _mm_or_si128(select::<2, 1>(b), select::<2, 2>(c));
            *pixels = cast([first, middle, last]);
        }
        super::scalar(tail);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swapping_channels_preserves_every_other_byte_including_unaligned_tails() {
        let data: Vec<u8> = (0..512).map(|i| (i * 127) as u8).collect();
        for start in 0..16 {
            for length in 0..128 {
                let mut expected = data.clone();
                let mut pixels = data.clone();
                let range = start..start + length * 3;
                scalar(&mut expected[range.clone()]);
                swap_rb(&mut pixels[range.clone()]);
                assert_eq!(pixels, expected);
                swap_rb(&mut pixels[range]);
                assert_eq!(pixels, data);
            }
        }
    }
}
