//! (fox DLSS) A 2560x1440 SDR output with the scene at 2560x1440 for the
//! supported Series X retail image (1.0.2.1), and the title's FidelityFX path
//! at the output's size (DLAA) or a DLSS mode's smaller scene. Ported from foxhound
//! (`apps/victory/src/native_1440p.rs`, there from DexNom's fork,
//! GPL-3.0-or-later), with one change: every byte of every field is checked
//! against the stock image before anything is written, and an image that
//! differs anywhere is left exactly as it was (foxhound writes the first
//! field before it checks the second).
//!
//! Stock Series X: the title presents 3840x2160, draws its scene at
//! 2560x1440 (temporal scene scale 2/3) and scales it up with its own
//! temporal pass (renderer 6; its FidelityFX upscaler is never loaded on
//! Series X). `VICTORY_NATIVE_1440P=1` ([`output_1440p`]): the SDR display
//! mode, the scanout reservation, the temporal scene scale (1.0) and the
//! Settings viewport load are patched, so the title makes a 2560x1440 output
//! from a 2560x1440 scene. `VICTORY_DLSS=<mode>` adds [`fidelityfx`]:
//! renderer 7 (the FidelityFX path, as Series S), its render size at the
//! mode's scale of the output (1.0 for DLAA), so that DLSS can take the
//! upscale dispatch; the output stays 2560x1440.

/// The retail build these fields are known for (BLAKE3 of the executable).
pub(crate) const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
pub(crate) const WIDTH: u32 = 2560;
pub(crate) const HEIGHT: u32 = 1440;

/// The SDR display mode: width, height, refresh 60, 1.
const SDR_MODE: u32 = 0x0615_c100;
const STOCK_SDR_MODE: [u8; 16] = [0, 15, 0, 0, 112, 8, 0, 0, 60, 0, 0, 0, 1, 0, 0, 0];
/// `mov ecx, 0x04000000`: 64 MiB for the scanout buffers.
const SCANOUT_RESERVATION: u32 = 0x0247_ad4a;
const STOCK_SCANOUT_RESERVATION: [u8; 5] = [0xb9, 0, 0, 0, 4];
/// The temporal pass's scene scale, 2/3 of the output.
const TEMPORAL_SCALE: u32 = 0x028f_1e7e;
/// Settings' viewport setter: `vmovsd xmm1, [rip+0x0513f010]` (the legacy
/// 3840x2160 UI size).
const UI_VIEWPORT_LOAD: u32 = 0x0580_48d4;
const STOCK_UI_VIEWPORT_LOAD: [u8; 8] = [0xc5, 0xfb, 0x10, 0x0d, 0x10, 0xf0, 0x13, 0x05];

/// The renderer selection: `mov eax, 6; cmovne eax, ecx` (the title's own
/// temporal pass, or on Series S with the upscaler there the FidelityFX
/// path, 7).
const RENDERER_SELECTION: u32 = 0x007e_9421;
const STOCK_RENDERER_SELECTION: [u8; 8] = [0xb8, 6, 0, 0, 0, 0x0f, 0x45, 0xc1];
/// The FidelityFX path's render size: the console check's result (Series S)
/// is noted as the FidelityFX quality mode and picks the scaled branch
/// (`movzx eax, al; mov [r14+0x90], eax; test al, al; jne +0x0a`).
const UPSCALER_SIZING: u32 = 0x028e_f69a;
const STOCK_UPSCALER_SIZING: [u8; 14] = [0x0f, 0xb6, 0xc0, 0x41, 0x89, 0x86, 0x90, 0, 0, 0, 0x84, 0xc0, 0x75, 0x0a];
/// The native branch's load of 1.0 (`vmovss xmm0, [rip+..]; jmp +8`), and
/// the scaled branch's load of the scale (`vmovss xmm0, [rip+..]`).
const NATIVE_LOAD: u32 = 0x028e_f6a8;
const STOCK_NATIVE_LOAD: [u8; 10] = [0xc5, 0xfa, 0x10, 0x05, 0x28, 0x78, 0x6d, 0x03, 0xeb, 0x08];
const SCALED_LOAD: u32 = 0x028e_f6b2;
const STOCK_SCALED_LOAD: [u8; 8] = [0xc5, 0xfa, 0x10, 0x05, 0xa2, 0xe2, 0x86, 0x03];
/// The scale the scaled branch loads (2/3; shared with other code: checked,
/// never written).
const UPSCALER_SCALE: u32 = 0x0615_d95c;

/// One field: where, what the stock image holds there, what it becomes
/// (the same bytes for a field that is only checked).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Edit {
    pub rva: u32,
    pub stock: Vec<u8>,
    pub patched: Vec<u8>,
    pub what: &'static str,
}

fn edit(rva: u32, stock: &[u8], patched: &[u8], what: &'static str) -> Edit {
    debug_assert_eq!(stock.len(), patched.len());
    Edit { rva, stock: stock.to_vec(), patched: patched.to_vec(), what }
}

/// The scanout reservation for two 64 KiB-aligned, tiled 2560x1440 RGBA8
/// buffers, rounded to 2 MiB (the title's allocation check).
pub(crate) fn scanout_bytes() -> Result<u32, String> {
    use victory_formats::texture::{Dimension, Swizzle, Texture, TextureDesc};
    let texture = Texture::new(&TextureDesc {
        dimension: Dimension::Tex2d,
        width: WIDTH,
        height: HEIGHT,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        swizzle: Swizzle::SW_64KB_D_X,
    })
    .map_err(|error| format!("1440p scanout layout: {error:?}"))?;
    u32::try_from((texture.size.next_multiple_of(64 * 1024) * 2).next_multiple_of(2 << 20)).map_err(|e| e.to_string())
}

/// `VICTORY_NATIVE_1440P=1`: a 2560x1440 output, the scene at `scale` of
/// it in the temporal pass (1.0 alone; a DLSS mode's scale with DLSS).
pub(crate) fn output_1440p(scale: f32) -> Result<Vec<Edit>, String> {
    let mut mode = STOCK_SDR_MODE;
    mode[..4].copy_from_slice(&WIDTH.to_le_bytes());
    mode[4..8].copy_from_slice(&HEIGHT.to_le_bytes());
    let mut reservation = STOCK_SCANOUT_RESERVATION;
    reservation[1..].copy_from_slice(&scanout_bytes()?.to_le_bytes());
    // Settings lays out its preview panels with a viewport setter of its own
    // that loads the legacy UI size even when a 1440p UI surface was made:
    // it reads the selected SDR mode (width, height) instead.
    let mut viewport = STOCK_UI_VIEWPORT_LOAD;
    let displacement = SDR_MODE as i32 - (UI_VIEWPORT_LOAD as i32 + 8);
    viewport[4..].copy_from_slice(&displacement.to_le_bytes());
    Ok(vec![
        edit(SDR_MODE, &STOCK_SDR_MODE, &mode, "SDR display mode 3840x2160 -> 2560x1440"),
        edit(SCANOUT_RESERVATION, &STOCK_SCANOUT_RESERVATION, &reservation, "scanout reservation 64 MiB -> two 1440p buffers"),
        edit(TEMPORAL_SCALE, &(2.0f32 / 3.0).to_le_bytes(), &scale.to_le_bytes(), "temporal scene scale 2/3 -> the scene's scale"),
        edit(UI_VIEWPORT_LOAD, &STOCK_UI_VIEWPORT_LOAD, &viewport, "Settings viewport load: legacy 4K size -> SDR mode"),
    ])
}

/// `VICTORY_DLSS=<mode>` (on top of [`output_1440p`]): renderer 7 (the
/// FidelityFX path) every time it is asked; its render size code notes the
/// FidelityFX quality mode `ffx_mode` and takes its scaled branch, whose
/// load is pointed at a literal `scale` of ours (the native branch's
/// operand, left unreached by the jump): the scene is drawn at `scale` of
/// the output (1.0 for DLAA).
pub(crate) fn fidelityfx(scale: f32, ffx_mode: u8) -> Vec<Edit> {
    let literal = NATIVE_LOAD + 4;
    let mut scaled = STOCK_SCALED_LOAD;
    scaled[4..].copy_from_slice(&(literal as i32 - (SCALED_LOAD as i32 + 8)).to_le_bytes());
    let mut native = STOCK_NATIVE_LOAD;
    native[4..8].copy_from_slice(&scale.to_le_bytes());
    let third: [u8; 4] = (2.0f32 / 3.0).to_le_bytes();
    vec![
        edit(RENDERER_SELECTION, &STOCK_RENDERER_SELECTION, &[0xb8, 7, 0, 0, 0, 0x90, 0x90, 0x90], "renderer 6 -> 7 (FidelityFX path)"),
        // `mov eax, 0; mov [r14+0x90], eax; jmp scaled`.
        edit(
            UPSCALER_SIZING,
            &STOCK_UPSCALER_SIZING,
            &[0xb8, ffx_mode, 0, 0, 0, 0x41, 0x89, 0x86, 0x90, 0, 0, 0, 0xeb, 0x0a],
            "FidelityFX render size: the mode noted, scaled branch",
        ),
        edit(NATIVE_LOAD, &STOCK_NATIVE_LOAD, &native, "native branch operand -> literal scale"),
        edit(SCALED_LOAD, &STOCK_SCALED_LOAD, &scaled, "scaled branch loads the literal scale"),
        edit(UPSCALER_SCALE, &third, &third, "shared upscaler scale 2/3 (checked only)"),
    ]
}

/// Whether every field of `edits` holds its stock bytes; the fields that
/// differ are named if not. Nothing is written.
pub(crate) fn check(bytes: &[u8], offset: &dyn Fn(u32) -> Option<usize>, edits: &[Edit]) -> Result<Vec<usize>, String> {
    let mut at = Vec::with_capacity(edits.len());
    let mut differs = Vec::new();
    for e in edits {
        let Some(o) = offset(e.rva).filter(|&o| o.checked_add(e.stock.len()).is_some_and(|end| end <= bytes.len())) else {
            differs.push(format!("{} at {:#x}: not in the image", e.what, e.rva));
            continue;
        };
        let found = &bytes[o..o + e.stock.len()];
        if found != e.stock.as_slice() {
            differs.push(format!("{} at {:#x}: expected {:02x?}, found {found:02x?}", e.what, e.rva, e.stock));
        }
        at.push(o);
    }
    if !differs.is_empty() {
        return Err(differs.join("; "));
    }
    Ok(at)
}

/// Applies `edits` to `bytes` (file offsets by `offset`), only if every
/// field holds its stock bytes ([`check`]); otherwise nothing is written and
/// the fields that differ are named.
pub(crate) fn apply(bytes: &mut [u8], offset: &dyn Fn(u32) -> Option<usize>, edits: &[Edit]) -> Result<(), String> {
    let at = check(bytes, offset, edits)?;
    for (e, o) in edits.iter().zip(at) {
        bytes[o..o + e.patched.len()].copy_from_slice(&e.patched);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic image: only the patched fields, each in a stretch of its
    /// own with room around it, at file offsets unlike their RVAs; a filler
    /// byte everywhere else.
    struct Synthetic {
        bytes: Vec<u8>,
        segments: Vec<(u32, usize, usize)>,
    }

    impl Synthetic {
        fn stock() -> Self {
            let fields: Vec<(u32, Vec<u8>)> = vec![
                (SDR_MODE, STOCK_SDR_MODE.to_vec()),
                (SCANOUT_RESERVATION, STOCK_SCANOUT_RESERVATION.to_vec()),
                (TEMPORAL_SCALE, (2.0f32 / 3.0).to_le_bytes().to_vec()),
                (UI_VIEWPORT_LOAD, STOCK_UI_VIEWPORT_LOAD.to_vec()),
                (RENDERER_SELECTION, STOCK_RENDERER_SELECTION.to_vec()),
                (UPSCALER_SIZING, STOCK_UPSCALER_SIZING.to_vec()),
                (NATIVE_LOAD, STOCK_NATIVE_LOAD.to_vec()),
                (SCALED_LOAD, STOCK_SCALED_LOAD.to_vec()),
                (UPSCALER_SCALE, (2.0f32 / 3.0).to_le_bytes().to_vec()),
            ];
            let mut s = Synthetic { bytes: Vec::new(), segments: Vec::new() };
            for (rva, stock) in fields {
                // (The sizing code, the native and the scaled load are one
                // stretch of code: one segment holds them.)
                if s.offset(rva).is_none() {
                    let start = rva - 64;
                    s.segments.push((start, s.bytes.len() + 0x1000, 256));
                    s.bytes.resize(s.bytes.len() + 0x1000 + 256, 0xcc);
                }
                let o = s.offset(rva).unwrap();
                s.bytes[o..o + stock.len()].copy_from_slice(&stock);
            }
            s
        }

        fn offset(&self, rva: u32) -> Option<usize> {
            self.segments
                .iter()
                .find(|&&(start, _, len)| rva >= start && ((rva - start) as usize) < len)
                .map(|&(start, file, _)| file + (rva - start) as usize)
        }

        fn apply(&mut self, edits: &[Edit]) -> Result<(), String> {
            let segments = self.segments.clone();
            let offset = move |rva: u32| {
                segments
                    .iter()
                    .find(|&&(start, _, len)| rva >= start && ((rva - start) as usize) < len)
                    .map(|&(start, file, _)| file + (rva - start) as usize)
            };
            apply(&mut self.bytes, &offset, edits)
        }

        fn read<const N: usize>(&self, rva: u32) -> [u8; N] {
            let o = self.offset(rva).unwrap();
            self.bytes[o..o + N].try_into().unwrap()
        }
    }

    fn all() -> Vec<Edit> {
        let mut edits = output_1440p(1.0).unwrap();
        edits.extend(fidelityfx(1.0, 0));
        edits
    }

    #[test]
    fn the_scanout_holds_two_1440p_buffers() {
        // 20 x 12 tiles of 64 KiB (128x128 texels of 4 bytes) each, twice:
        // 30 MiB, already a multiple of 2 MiB (stock: 64 MiB).
        assert_eq!(scanout_bytes().unwrap(), 30 << 20);
    }

    /// The 1440p output: each field as a 1440p output needs it.
    #[test]
    fn output_1440p_patches_the_four_fields() {
        let mut image = Synthetic::stock();
        image.apply(&output_1440p(1.0).unwrap()).unwrap();
        let mode: [u8; 16] = image.read(SDR_MODE);
        assert_eq!(mode[..8], [0, 10, 0, 0, 160, 5, 0, 0]);
        assert_eq!(mode[8..], STOCK_SDR_MODE[8..]);
        assert_eq!(image.read::<5>(SCANOUT_RESERVATION), [0xb9, 0, 0, 0xe0, 1]);
        assert_eq!(f32::from_le_bytes(image.read(TEMPORAL_SCALE)), 1.0);
        let load: [u8; 8] = image.read(UI_VIEWPORT_LOAD);
        assert_eq!(load[..4], STOCK_UI_VIEWPORT_LOAD[..4]);
        let disp = i32::from_le_bytes(load[4..].try_into().unwrap());
        assert_eq!(UI_VIEWPORT_LOAD.wrapping_add(8).wrapping_add_signed(disp), SDR_MODE);
        // The FidelityFX path is not touched by the output patch alone.
        assert_eq!(image.read::<8>(RENDERER_SELECTION), STOCK_RENDERER_SELECTION);
    }

    /// DLAA's FidelityFX path at the output's size: renderer 7, native AA
    /// noted, the jump onto the scaled load, which loads our literal 1.0.
    #[test]
    fn dlaa_puts_the_title_on_its_fidelityfx_path_at_scale_one() {
        let mut image = Synthetic::stock();
        image.apply(&all()).unwrap();
        assert_eq!(image.read::<8>(RENDERER_SELECTION), [0xb8, 7, 0, 0, 0, 0x90, 0x90, 0x90]);
        let sizing: [u8; 14] = image.read(UPSCALER_SIZING);
        assert_eq!(sizing[1], 0);
        assert_eq!(sizing[12..], [0xeb, 0x0a]);
        assert_eq!(UPSCALER_SIZING + 14 + 0x0a, SCALED_LOAD);
        let disp = i32::from_le_bytes(image.read::<8>(SCALED_LOAD)[4..].try_into().unwrap());
        let loaded = (SCALED_LOAD + 8).wrapping_add_signed(disp);
        assert_eq!(f32::from_le_bytes(image.read(loaded)), 1.0);
        assert_eq!(f32::from_le_bytes(image.read(TEMPORAL_SCALE)), 1.0);
        assert_eq!(image.read::<4>(UPSCALER_SCALE), (2.0f32 / 3.0).to_le_bytes());
    }

    /// A smaller scene (DLSS balanced, scale 0.5803 for 1485x835): the mode
    /// noted, the scaled load and the temporal pass at that scale, the
    /// shared 2/3 untouched; the output stays 1440p.
    #[test]
    fn a_dlss_mode_puts_the_scene_at_its_scale() {
        let scale = 1485.5f32 / 2560.0;
        let mut image = Synthetic::stock();
        let mut edits = output_1440p(scale).unwrap();
        edits.extend(fidelityfx(scale, 2));
        image.apply(&edits).unwrap();
        assert_eq!(image.read::<14>(UPSCALER_SIZING)[1], 2);
        let disp = i32::from_le_bytes(image.read::<8>(SCALED_LOAD)[4..].try_into().unwrap());
        let loaded = (SCALED_LOAD + 8).wrapping_add_signed(disp);
        let got = f32::from_le_bytes(image.read(loaded));
        assert_eq!(got, scale);
        assert_eq!(((2560.0 * got) as u32, (1440.0 * got) as u32), (1485, 835));
        assert_eq!(f32::from_le_bytes(image.read(TEMPORAL_SCALE)), scale);
        assert_eq!(image.read::<4>(UPSCALER_SCALE), (2.0f32 / 3.0).to_le_bytes());
        assert_eq!(image.read::<16>(SDR_MODE)[..8], [0, 10, 0, 0, 160, 5, 0, 0]);
    }

    /// One differing byte in any field: nothing is written anywhere.
    #[test]
    fn a_differing_image_is_left_alone() {
        let edits = all();
        for e in &edits {
            for i in 0..e.stock.len() {
                let mut image = Synthetic::stock();
                let o = image.offset(e.rva).unwrap() + i;
                image.bytes[o] ^= 0x5a;
                let before = image.bytes.clone();
                let error = image.apply(&edits).unwrap_err();
                assert!(error.contains(e.what), "{error}");
                assert_eq!(image.bytes, before, "{} byte {i}", e.what);
            }
        }
        // Patched once, no longer the stock image: refused, unchanged.
        let mut image = Synthetic::stock();
        image.apply(&all()).unwrap();
        let once = image.bytes.clone();
        assert!(image.apply(&all()).is_err());
        assert_eq!(image.bytes, once);
        // A field outside the image is refused too.
        let mut image = Synthetic::stock();
        let mut far = all();
        far.push(edit(0x7fff_0000, &[0], &[1], "outside"));
        let before = image.bytes.clone();
        assert!(image.apply(&far).unwrap_err().contains("outside"));
        assert_eq!(image.bytes, before);
    }
}
