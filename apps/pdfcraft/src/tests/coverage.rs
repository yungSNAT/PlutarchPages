//! The adapter ranking, the Direct3D 12 narrowing and the control file's staging failures, with
//! no window: each runs the function behind the launch step directly.

use std::path::PathBuf;

/// A fresh, empty folder under the system's temporary folder, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pdfcraft-coverage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_virtual_gpu_ranks_after_real_ones_and_before_software() {
    use eframe::wgpu::DeviceType;
    let adapters = [(1, 1, DeviceType::Cpu), (2, 2, DeviceType::VirtualGpu)];
    assert_eq!(super::super::pick_adapter(&adapters, &[], None), Some(1));
    let adapters = [(2, 2, DeviceType::VirtualGpu), (3, 3, DeviceType::Other)];
    assert_eq!(super::super::pick_adapter(&adapters, &[], None), Some(1));
}

#[test]
fn the_direct3d_12_run_refuses_when_no_adapter_drives_a_display() {
    use eframe::wgpu;
    let mut native = eframe::NativeOptions::default();
    {
        let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut native.wgpu_options.wgpu_setup else {
            panic!("default setup creates its own instance")
        };
        setup.native_adapter_selector = Some(std::sync::Arc::new(|adapters, _| adapters.first().cloned().ok_or_else(|| "none".to_string())));
    }
    assert!(super::super::hardware_dx12_only(&mut native, vec![super::super::DisplayGpu { pci: (0x10de, 0x2204), primary: true }]));
    let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &native.wgpu_options.wgpu_setup else { panic!("still its own instance") };
    assert_eq!(setup.instance_descriptor.backends, wgpu::Backends::DX12);
    let select = setup.native_adapter_selector.clone().unwrap();
    let e = select(&[], None).unwrap_err();
    assert!(e.contains("no Direct3D 12 graphics processor drives a display"), "{e}");

    // A real adapter that drives none of the displays (CI has a software one) is filtered out too.
    let _gpu = super::gpu();
    let probe = super::super::native_options(false, false, eframe::Renderer::Wgpu);
    let instance = pollster::block_on(probe.wgpu_options.wgpu_setup.new_instance());
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        eprintln!("skipping the adapter check: no GPU adapter on this machine");
        return;
    };
    let info = adapter.get_info();
    if info.device_type != wgpu::DeviceType::Cpu && (info.vendor, info.device) == (0x10de, 0x2204) {
        return;
    }
    assert!(select(&[adapter], None).is_err());
}

#[test]
fn staging_the_control_file_reports_a_taken_name_a_missing_folder_and_a_failed_restriction() {
    let scratch = Scratch::new("control");
    let path = scratch.0.join("control.json");
    let ok = |_: &std::path::Path| -> std::io::Result<()> { Ok(()) };

    let taken = scratch.0.join(".control.json.taken.tmp");
    std::fs::write(&taken, b"someone else's").unwrap();
    assert!(super::super::stage_control_file(&taken, &path, "{}", &ok).is_none(), "a taken name is left for another try");
    assert_eq!(std::fs::read(&taken).unwrap(), b"someone else's");

    let missing = scratch.0.join("missing").join(".control.json.tmp");
    let e = super::super::stage_control_file(&missing, &path, "{}", &ok).unwrap().unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);

    let staged = scratch.0.join(".control.json.refused.tmp");
    let refuse = |_: &std::path::Path| -> std::io::Result<()> { Err(std::io::Error::other("no private access list")) };
    let e = super::super::stage_control_file(&staged, &path, "{\"token\":\"secret\"}", &refuse).unwrap().unwrap_err();
    assert_eq!(e.to_string(), "no private access list");
    assert!(!staged.exists(), "the unrestricted copy is removed");
    assert!(!path.exists(), "nothing is published");
}
