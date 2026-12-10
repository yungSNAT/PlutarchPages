// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A fresh folder of this test run's own under the temporary folder.
fn scratch() -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("pdfcraft-fork-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn direct3d_12_alone_is_tried_first_only_on_windows_when_nothing_was_chosen() {
    use super::super::{RendererChoice, dx12_first};
    assert!(dx12_first(RendererChoice::Auto, true, false));
    assert!(!dx12_first(RendererChoice::Auto, false, false), "only Windows");
    assert!(!dx12_first(RendererChoice::Auto, true, true), "WGPU_BACKEND or WGPU_POWER_PREF decides instead");
    assert!(!dx12_first(RendererChoice::Wgpu, true, false), "PDFCRAFT_RENDERER=wgpu keeps every backend, in one run");
    assert!(!dx12_first(RendererChoice::Gl, true, false));
}

#[test]
fn the_direct3d_12_run_is_narrowed_only_where_displays_pick_the_adapter() {
    use eframe::wgpu;
    // Without a displays-based selector (no display information), nothing is narrowed.
    let mut native = super::super::native_options(false, eframe::Renderer::Wgpu);
    let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut native.wgpu_options.wgpu_setup else {
        panic!("default setup creates its own instance")
    };
    setup.native_adapter_selector = None;
    let before = setup.instance_descriptor.backends;
    assert!(!super::super::hardware_dx12_only(&mut native, vec![panel(NVIDIA)]));
    let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &native.wgpu_options.wgpu_setup else { panic!("default setup creates its own instance") };
    assert_eq!(setup.instance_descriptor.backends, before);
    // With one, the run lists Direct3D 12 alone.
    let mut native = super::super::native_options(false, eframe::Renderer::Wgpu);
    let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut native.wgpu_options.wgpu_setup else {
        panic!("default setup creates its own instance")
    };
    setup.native_adapter_selector = Some(std::sync::Arc::new(|adapters: &[wgpu::Adapter], _: Option<&wgpu::Surface<'_>>| {
        adapters.first().cloned().ok_or_else(|| "none".to_string())
    }));
    assert!(super::super::hardware_dx12_only(&mut native, vec![panel(NVIDIA)]));
    let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &native.wgpu_options.wgpu_setup else { panic!("default setup creates its own instance") };
    assert_eq!(setup.instance_descriptor.backends, wgpu::Backends::DX12);
}

#[test]
fn the_direct3d_12_run_needs_somewhere_to_remember_a_failure() {
    let dir = scratch();
    let file = dir.join("settings").join(super::super::DX12_ALONE_FAILED);
    assert!(super::super::can_remember(&file), "creates the folder and an empty file");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    std::fs::write(&file, "10de:2684").unwrap();
    assert!(super::super::can_remember(&file));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "10de:2684", "an existing record is left as it is");
    // A folder that can't be made (here a file stands in its place) can't hold the record.
    let blocked = dir.join("settings").join(super::super::DX12_ALONE_FAILED).join(super::super::DX12_ALONE_FAILED);
    assert!(!super::super::can_remember(&blocked));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_failed_direct3d_12_run_is_skipped_until_the_display_gpus_change() {
    use super::super::{displays_key, dx12_alone_failed_here as failed_here};
    let displays = [panel(INTEL_IGPU), monitor(NVIDIA)];
    let saved = displays_key(&displays);
    assert_eq!(saved, "10de:2684,8086:a780", "sorted, so the display order doesn't matter");
    assert_eq!(displays_key(&[monitor(NVIDIA), panel(INTEL_IGPU)]), saved);
    assert!(failed_here(Some(&format!("{saved}\n")), &displays));
    assert!(!failed_here(None, &displays), "nothing failed yet");
    assert!(!failed_here(Some(&saved), &[panel(INTEL_IGPU)]), "another GPU set tries again");
    assert!(!failed_here(Some(""), &displays));
}

#[test]
fn the_direct3d_12_run_picks_what_the_combined_run_would() {
    use super::super::{dx12_alone_may_use, pick_adapter};
    use eframe::wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other};
    const WARP: (u32, u32, eframe::wgpu::DeviceType) = (0x1414, 0x8c, Cpu);
    // wgpu lists Direct3D 12 adapters before OpenGL ones, which carry no PCI device id.
    let gl = [(NVIDIA.0, 0, Other), (INTEL_IGPU.0, 0, IntegratedGpu)];
    let both_dx12 = vec![(NVIDIA.0, NVIDIA.1, DiscreteGpu), (INTEL_IGPU.0, INTEL_IGPU.1, IntegratedGpu), WARP];
    // A hybrid laptop whose Intel GPU has only an OpenGL driver.
    let nvidia_dx12 = vec![(NVIDIA.0, NVIDIA.1, DiscreteGpu), WARP];
    let layouts = [
        vec![monitor(NVIDIA)],
        vec![panel(INTEL_IGPU)],
        vec![panel(INTEL_IGPU), monitor(NVIDIA)],
        vec![monitor(INTEL_IGPU), panel(NVIDIA)],
        vec![monitor(INTEL_IGPU), monitor(NVIDIA)],
    ];
    for dx12 in [&both_dx12, &nvidia_dx12] {
        let combined: Vec<_> = dx12.iter().chain(&gl).copied().collect();
        for displays in &layouts {
            let alone: Vec<_> = dx12.iter().copied().filter(|&(v, d, kind)| dx12_alone_may_use((v, d), kind, displays)).collect();
            // Where the Direct3D 12 run picks an adapter, the combined run picks the same one;
            // where it picks none, it fails and the combined run decides.
            if let Some(i) = pick_adapter(&alone, displays, None) {
                assert_eq!(pick_adapter(&combined, displays, None).map(|j| combined[j]), Some(alone[i]), "{dx12:?} {displays:?}");
            }
        }
    }
    let alone: Vec<_> = nvidia_dx12.iter().copied().filter(|&(v, d, kind)| dx12_alone_may_use((v, d), kind, &[panel(INTEL_IGPU)])).collect();
    assert!(alone.is_empty(), "issue #8: the laptop keeps drawing on its panel's GPU through OpenGL");
}

#[test]
fn the_direct3d_12_run_draws_only_on_a_gpu_driving_a_display() {
    use super::super::dx12_alone_may_use as may_use;
    use eframe::wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu};
    // The GPU behind the monitor, integrated or discrete.
    assert!(may_use(NVIDIA, DiscreteGpu, &[monitor(NVIDIA)]));
    assert!(may_use(INTEL_IGPU, IntegratedGpu, &[panel(INTEL_IGPU), monitor(NVIDIA)]));
    // Issue #8: a hybrid laptop whose panel GPU has only an OpenGL driver. Its discrete GPU has
    // Direct3D 12 but drives nothing, so the run lists nothing and the next run picks the panel's
    // GPU through OpenGL, as it did before.
    assert!(!may_use(NVIDIA, DiscreteGpu, &[panel(INTEL_IGPU)]));
    // Software (WARP), even with ids that match a display, and any GPU when no display is known.
    assert!(!may_use(NVIDIA, Cpu, &[monitor(NVIDIA)]));
    assert!(!may_use((0x1414, 0x8c), Cpu, &[]));
    assert!(!may_use(NVIDIA, DiscreteGpu, &[]));
}

/// Inside the Flatpak the window names the exported desktop entry; everywhere else, and in
/// another app's sandbox, it keeps the id the other packages install.
#[test]
fn the_window_names_the_flatpak_desktop_entry_only_in_its_own_sandbox() {
    assert_eq!(super::super::window_app_id(Some(super::super::FLATPAK_APP_ID)), super::super::FLATPAK_APP_ID);
    assert_eq!(super::super::window_app_id(None), super::super::APP_ID);
    assert_eq!(super::super::window_app_id(Some("org.example.Other")), super::super::APP_ID);
}

/// Both manifests rewrite `StartupWMClass` to the id the window carries in the sandbox.
#[test]
fn the_flatpak_desktop_entries_name_the_window_class() {
    for manifest in [
        include_str!("../../../../packaging/linux/flatpak/io.github.yungSNAT.PlutarchPages.yml"),
        include_str!("../../../../packaging/linux/flatpak/io.github.yungSNAT.PlutarchPages.bundle.yml"),
    ] {
        assert!(manifest.contains(&format!("s/^StartupWMClass=.*/StartupWMClass={}/", super::super::FLATPAK_APP_ID)));
    }
}

#[test]
fn app_creator_installs_runtime_and_handles_launch_modes() {
    use egui_kittest::kittest::Queryable;

    let frame =
        craft::window::policy::decide_for(craft::window::Prefix::new("PDFCRAFT"), craft::window::policy::Backend::from_env(), Default::default());
    let make_launch = |create_images: bool, combine: bool, files: Vec<String>, control: Option<(u16, String)>| super::super::Launch {
        launched: std::time::Instant::now(),
        files,
        options: Vec::new(),
        control,
        create_images,
        combine,
        frame: frame.clone(),
        lang: pdfcraft_ui_egui::i18n::Lang::EN,
        two_paged: false,
    };
    let token = "0123456789abcdef".repeat(4);
    for launch in [
        make_launch(false, false, Vec::new(), Some((0, token))),
        make_launch(true, false, vec!["/nonexistent-image-for-test.png".into()], None),
        make_launch(false, true, Vec::new(), None),
    ] {
        let started = std::rc::Rc::new(std::cell::Cell::new(false));
        let started_ref = std::rc::Rc::clone(&started);
        let instance = launch.combine.then(super::super::single_instance::Server::new);
        let warning = launch.combine.then_some("Portable settings could not be saved");
        #[cfg(target_os = "macos")]
        let apple_events = super::super::apple_events::AppleEvents::install();
        let mut h = egui_kittest::Harness::builder().build_eframe(move |cc| {
            let frame = launch.frame.clone();
            let creator = super::super::app_creator(
                launch,
                std::rc::Rc::clone(&started_ref),
                instance.as_ref(),
                warning,
                #[cfg(target_os = "macos")]
                &apple_events,
            );
            let app = creator(cc).expect("app_creator builds PdfCraftApp");
            let error = super::super::install_runtime(cc, frame, pdfcraft_ui_egui::i18n::Lang::EN).unwrap_err();
            assert!(error.contains("the runtime could not be installed"), "{error}");
            app
        });
        h.run_steps(2);
        assert!(started.get());
        if let Some(message) = warning {
            assert!(h.query_by_label_contains(message).is_some());
        }
    }
}

#[test]
fn title_bar_pref_and_renderer_fallbacks_work() {
    use craft::window::policy::TitleBarPref;
    assert_eq!(super::super::title_bar_pref(Some(true)), TitleBarPref::System);
    assert_eq!(super::super::title_bar_pref(Some(false)), TitleBarPref::Integrated);
    assert_eq!(super::super::title_bar_pref(None), TitleBarPref::default());

    let frame = craft::window::policy::decide_for(
        craft::window::Prefix::new("PDFCRAFT"),
        craft::window::policy::Backend::from_env(),
        TitleBarPref::default(),
    );
    let launch = super::super::Launch {
        launched: std::time::Instant::now(),
        files: Vec::new(),
        options: Vec::new(),
        control: None,
        create_images: false,
        combine: false,
        frame,
        lang: pdfcraft_ui_egui::i18n::Lang::EN,
        two_paged: false,
    };
    let dir = scratch();
    let dx12_file = dir.join(super::super::DX12_ALONE_FAILED);
    let displays = [panel(NVIDIA)];
    let mut seen_renderers = Vec::new();
    let res = super::super::run_with_fallbacks(
        super::super::FallbackRun {
            launch,
            started: std::rc::Rc::new(std::cell::Cell::new(false)),
            options: super::super::native_options(false, eframe::Renderer::Wgpu),
            choice: super::super::RendererChoice::Auto,
            dx12_alone: true,
            dx12_failed: Some(&dx12_file),
            displays: &displays,
        },
        |opts, _, _| {
            seen_renderers.push(opts.renderer);
            if seen_renderers.len() <= 2 { Err(eframe::Error::Wgpu(eframe::egui_wgpu::WgpuError::NoSurfaceFormatsAvailable)) } else { Ok(()) }
        },
    );
    assert!(res.is_ok());
    assert_eq!(seen_renderers, vec![eframe::Renderer::Wgpu, eframe::Renderer::Wgpu, eframe::Renderer::Glow]);
    assert!(dx12_file.is_file());
    let _ = std::fs::remove_dir_all(&dir);
}
