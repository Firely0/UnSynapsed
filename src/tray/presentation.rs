//! Opt-in Windows presentation for desktops where the driver treats a
//! borderless OpenGL window as a variable-refresh game.
use eframe::{NativeOptions, Renderer, egui_wgpu::WgpuSetupCreateNew};
use std::sync::Arc;

fn configure(options: &mut NativeOptions) {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    let mut instance = wgpu::InstanceDescriptor::new_without_display_handle();
    instance.backends = wgpu::Backends::DX12;
    // Use Windows' built-in compiler and send the window to DirectComposition.
    // FIFO presents with sync interval 1 and no DXGI_PRESENT_ALLOW_TEARING.
    instance.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
    instance.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
    setup.instance_descriptor = instance;
    setup.native_adapter_selector = Some(Arc::new(|adapters, surface| {
        // Prefer the integrated GPU on hybrid systems. CPU rasterization is
        // prohibitively slow for a high-DPI desktop, so fall back to OpenGL.
        adapters
            .iter()
            .filter(|a| a.get_info().device_type != wgpu::DeviceType::Cpu)
            .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
            .min_by_key(|a| a.get_info().device_type != wgpu::DeviceType::IntegratedGpu)
            .cloned()
            .ok_or_else(|| "No compatible DirectX 12 GPU".into())
    }));
    options.wgpu_options.wgpu_setup = setup.into();
    options.wgpu_options.surface.present_mode = wgpu::PresentMode::Fifo;
}

pub(super) fn run(
    name: &str,
    mut options: NativeOptions,
    create: eframe::AppCreator<'_>,
) -> eframe::Result {
    configure(&mut options);
    let mut pending = Some(create);
    let result = eframe::run_native(
        name,
        super::scene_input(options.clone()),
        Box::new(|cc| pending.take().expect("one app creator")(cc)),
    );
    // Retry only a renderer setup error before the tray, device workers or
    // startup actions have run. Never run the application twice.
    if let Some(create) = pending
        && matches!(result, Err(eframe::Error::Wgpu(_)))
    {
        options.renderer = Renderer::Glow;
        return eframe::run_native(name, super::scene_input(options), create);
    }
    result
}

#[test]
fn desktop_composition_uses_a_synchronized_visual_and_rejects_missing_gpus() {
    let mut options = NativeOptions::default();
    configure(&mut options);
    assert_eq!(
        options.wgpu_options.surface.present_mode,
        wgpu::PresentMode::Fifo
    );
    let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = options.wgpu_options.wgpu_setup else {
        panic!("expected a new DirectComposition surface");
    };
    assert_eq!(setup.instance_descriptor.backends, wgpu::Backends::DX12);
    assert_eq!(
        setup
            .instance_descriptor
            .backend_options
            .dx12
            .presentation_system,
        wgpu::Dx12SwapchainKind::DxgiFromVisual
    );
    assert!(setup.native_adapter_selector.unwrap()(&[], None).is_err());
}
