use super::*;
use crate::execute::flags_transfer::{FlagContext, merge_iret_flag_image, merge_pop_flag_image};
use crate::{CpuExecutionMode as Mode, CpuModel, read_register, write_register};

fn profile() -> CpuModel {
    match kani::any::<u8>() {
        0 => CpuModel::I486,
        1 => CpuModel::PentiumCompat,
        _ => CpuModel::PentiumProCompat,
    }
}

fn words(regs: &Registers) -> [u32; 8] {
    [
        regs.eax, regs.ecx, regs.edx, regs.ebx, regs.esp, regs.ebp, regs.esi, regs.edi,
    ]
}

/// Include overlapping AL/AH, AX and EAX views and *all* other register
/// contents, even if the source and destination encodings are different.
#[kani::proof]
#[kani::unwind(10)]
fn subregister_frames() {
    let mut actual = registers();
    let mut expected = actual.clone();
    let index = kani::any::<u8>() & 7;
    let w = match kani::any::<u8>() {
        0 => 1,
        1 => 2,
        _ => 4,
    };
    let slot = usize::from(if w == 1 { index % 4 } else { index });
    let shift = if w == 1 && index >= 4 { 8 } else { 0 };
    let x: u32 = kani::any();
    let mut raw = words(&actual);
    assert!(read_register(&actual, index, w) == ((raw[slot] >> shift) & mask(w)));
    raw[slot] = (raw[slot] & !(mask(w) << shift)) | ((x & mask(w)) << shift);
    [
        expected.eax,
        expected.ecx,
        expected.edx,
        expected.ebx,
        expected.esp,
        expected.ebp,
        expected.esi,
        expected.edi,
    ] = raw;
    write_register(&mut actual, index, w, x);
    assert!(actual == expected);
    assert!(read_register(&actual, index, w) == (x & mask(w)));
}

#[kani::proof]
fn cpu_model_and_cpuid() {
    let profile = profile();
    let mut actual = registers();
    let mut expected = actual.clone();
    let id_enabled = !matches!(profile, CpuModel::I486);
    assert!(
        profile.normalize_eflags(actual.eflags)
            == if id_enabled {
                actual.eflags
            } else {
                actual.eflags & !0x20_0000
            }
    );
    let leaf = actual.eax;
    [expected.eax, expected.ebx, expected.ecx, expected.edx] = match (profile, leaf) {
        (CpuModel::I486, _) => [0; 4],
        // Compat16 advertises "Generic IA32" in EBX, EDX, ECX order.
        (_, 0) => [1, 0x656e6547, 0x32334149, 0x20636972],
        (CpuModel::PentiumCompat, 1) => [0x500, 0, 0, 0x101],
        (CpuModel::PentiumProCompat, 1) => [0x600, 0, 0, 0x8101],
        _ => [0; 4],
    };
    crate::execute::cpuid::execute(&mut actual, profile);
    assert!(actual == expected);
}

/// Check the image merge after the caller has validated mode, CPL and the
/// stack. Test every bit as a separate selection rule. A 32-bit protected
/// IRET uses a different execution plan, so it is not claimed here.
#[kani::proof]
fn popf_and_iret_masks() {
    let old = kani::any::<u32>();
    let image = kani::any::<u32>();
    let model = profile();
    let wide: bool = kani::any();
    let bytes = if wide { 4 } else { 2 };
    let mode = match kani::any::<u8>() {
        0 => Mode::RealAddress,
        1 => Mode::Virtual8086,
        _ => Mode::Protected,
    };
    let cpl = match mode {
        Mode::RealAddress => 0,
        Mode::Virtual8086 => 3,
        Mode::Protected => kani::any::<u8>() & 3,
    };
    let legacy: bool = kani::any();
    let context = if legacy {
        FlagContext::LegacyProjection
    } else {
        FlagContext::Architectural { mode, cpl }
    };
    let pop = merge_pop_flag_image(old, image, bytes, context, model);
    let iret = merge_iret_flag_image(old, image, bytes, context, model);
    let i = kani::any::<u32>() & 31;
    let writable = match i {
        0 | 2 | 4 | 6 | 7 | 8 | 10 | 11 => true,
        9 => legacy || u32::from(cpl) <= ((old >> 12) & 3),
        12 | 13 => !legacy && cpl == 0,
        14 => !legacy,
        18 => wide,
        21 => wide && !matches!(model, CpuModel::I486),
        _ => false,
    };
    let merged = i == 1 || bit(if writable { image } else { old }, i);
    assert!(bit(pop, i) == (i != 16 && merged));
    if legacy || !wide || mode != Mode::Protected {
        let expected = if wide && i == 16 {
            bit(image, 16)
        } else if wide
            && !legacy
            && (matches!(i, 3 | 5 | 15 | 19 | 20 | 22..=31)
                || (i == 21 && matches!(model, CpuModel::I486)))
        {
            false
        } else {
            merged
        };
        assert!(bit(iret, i) == expected);
    }
}
