//! `victory selftest`: fast hardware verification for NVIctory on Windows / NVIDIA RTX.

use std::sync::OnceLock;

use anyhow::Result;
use victory_shader::emit;
use victory_shader::emit::host::{Dispatch, Host, Root, View};
use victory_shader::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};
use victory_shader::{io, ir, resource, structure};

pub fn run() -> Result<()> {
    println!("NVIctory Hardware Self-Test");
    println!("===========================");

    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let avx2 = std::arch::is_x86_feature_detected!("avx2");
    println!("[PASS] CPU          : {cores} logical threads, AVX2={avx2}");
    if cores <= 8 {
        println!("[INFO] CPU hint     : 6-8 core CPU detected; auto-tuner caps worker pools to keep game threads unstarved");
    }

    #[cfg(windows)]
    run_gpu_checks()?;

    #[cfg(not(windows))]
    println!("[WARN] GPU          : D3D12 hardware checks only run on Windows");

    Ok(())
}

#[cfg(windows)]
fn run_gpu_checks() -> Result<()> {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::*;

    let host = match Host::new(false) {
        Ok(h) => h,
        Err(e) => {
            println!("[FAIL] D3D12 device : {e}");
            anyhow::bail!("selftest failed: no hardware SM 6.6 D3D12 device");
        }
    };

    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(host.device.GetAdapterLuid())?;
        let desc = adapter.GetDesc1()?;
        let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end]);
        let vram_mb = desc.DedicatedVideoMemory >> 20;
        let vendor = match desc.VendorId {
            0x10DE => "NVIDIA",
            0x1002 => "AMD",
            0x8086 => "Intel",
            _ => "Other",
        };
        println!("[PASS] GPU Adapter  : {name} ({vendor}, {vram_mb} MiB VRAM)");

        let mut opts1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        if host
            .device
            .CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS1, (&raw mut opts1).cast(), size_of_val(&opts1) as u32)
            .is_ok()
        {
            println!(
                "[PASS] Wavefront    : min={} max={} lanes (Wave{} mode)",
                opts1.WaveLaneCountMin, opts1.WaveLaneCountMax, opts1.WaveLaneCountMax
            );
        }

        let mut opts = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
        if host
            .device
            .CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, (&raw mut opts).cast(), size_of_val(&opts) as u32)
            .is_ok()
        {
            let tier = opts.ResourceBindingTier.0;
            let tag = if tier >= 3 { "PASS" } else { "WARN" };
            println!("[{tag}] Binding Tier : Tier {tier} (NVIDIA 1M view heap supported={})", tier >= 3);
        }
    }

    // Run live 2D 32x2 compute group shader oracle (`VICTORY_THREAD_TICKET=1` vs `0`).
    let words: [u32; 12] = [
        0xBE85_0380, // s_mov_b32 s5, 0
        0x3D << 26 | 0x02 << 18 | 8 << 6 | 2,
        125 << 25,   // s_load_dwordx4 s[8:11], s[4:5], 0
        0xD765_0003, // v_mbcnt_lo_u32_b32 v3, exec_lo, 0
        0x0001_007E,
        0x3408_0285, // v_lshlrev_b32 v4, 5, v1
        0x4A08_0104, // v_add_nc_u32 v4, v4, v0
        0x3408_0882, // v_lshlrev_b32 v4, 2, v4
        0x7E0A_0281, // v_mov_b32 v5, 1
        0x38 << 26 | 0x1C << 18 | 1 << 12,
        0x80 << 24 | 2 << 16 | 5 << 8 | 4, // buffer_store_dword v5, v4, s[8:11], 0 offen
        0xBF81_0000, // s_endpgm
    ];
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 64,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 0,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 1,
            },
        ],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 1,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 5 << 1 | 1 << 11,
            threads: [32, 2, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };

    emit::set_host_max_wave(32);
    let p = ir::build(&native.code, native.wave64, native.vgprs)?;
    let st = structure::structure(&p)?;
    let io_info = io::raise(&p, &native)?;
    let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
    let fake_container = make_empty_container()?;

    unsafe { std::env::set_var("VICTORY_THREAD_TICKET", "1") };
    let fixed_shader = emit::emit(&fake_container, &native, &p, &st, &io_info, &res)?;
    unsafe { std::env::set_var("VICTORY_THREAD_TICKET", "0") };
    let legacy_shader = emit::emit(&fake_container, &native, &p, &st, &io_info, &res)?;
    unsafe { std::env::remove_var("VICTORY_THREAD_TICKET") };

    let run_shader = |sh: &emit::HostShader| -> Result<Vec<u32>, String> {
        let (root, pso) = host.compute_pipeline(sh)?;
        let ud = vec![0u32; sh.user_data_dwords().max(1) as usize];
        let out = host.dispatch(
            &root,
            &pso,
            &Dispatch {
                roots: vec![(0, Root::Constants(ud))],
                views: &[View::RawUav(64)],
                samplers: &[],
                groups: [1, 1, 1],
            },
        )?;
        Ok(out[0][..64].to_vec())
    };

    let got_fixed = run_shader(&fixed_shader).map_err(|e| anyhow::anyhow!("shader dispatch failed: {e}"))?;
    let fixed_ok = got_fixed.iter().filter(|&&v| v == 1).count();
    let legacy_ok = run_shader(&legacy_shader)
        .map(|v| v.iter().filter(|&&x| x == 1).count())
        .unwrap_or(0);

    if fixed_ok == 64 {
        println!(
            "[PASS] 2D Warp Oracle (32x2): {fixed_ok}/64 threads executed once (legacy rounding: {legacy_ok}/64)"
        );
    } else {
        println!("[FAIL] 2D Warp Oracle (32x2): only {fixed_ok}/64 threads executed");
        anyhow::bail!("2D warp oracle failed ({fixed_ok}/64)");
    }

    Ok(())
}

fn make_empty_container() -> Result<victory_shader::dxbc::Container<'static>> {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    let buf = BYTES.get_or_init(|| {
        let mut c = Vec::from(*b"DXBC");
        c.extend_from_slice(&[0u8; 24]);
        c.extend_from_slice(&0u32.to_le_bytes());
        c.extend_from_slice(&0u32.to_le_bytes());
        let len = c.len() as u32;
        c[24..28].copy_from_slice(&len.to_le_bytes());
        c
    });
    Ok(victory_shader::dxbc::Container::parse(buf)?)
}
