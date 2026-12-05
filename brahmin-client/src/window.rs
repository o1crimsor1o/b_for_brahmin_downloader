pub fn options(viewport: eframe::egui::ViewportBuilder) -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport,
        #[cfg(windows)]
        wgpu_options: direct3d_options(),
        ..Default::default()
    }
}

#[cfg(windows)]
fn direct3d_options() -> eframe::WgpuConfiguration {
    use eframe::egui_wgpu::WgpuSetupCreateNew;

    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = wgpu::Backends::DX12;
    // Use the Windows shader compiler that ships with the OS.
    setup
        .instance_descriptor
        .backend_options
        .dx12
        .shader_compiler = wgpu::Dx12Compiler::Fxc;
    // Prefer WARP where Windows exposes it so the GUI works without GPU acceleration.
    setup.native_adapter_selector = Some(std::sync::Arc::new(|adapters, surface| {
        adapters
            .iter()
            .filter(|adapter| surface.is_none_or(|surface| adapter.is_surface_supported(surface)))
            .min_by_key(|adapter| adapter.get_info().device_type != wgpu::DeviceType::Cpu)
            .cloned()
            .ok_or_else(|| "Windows did not provide a Direct3D 12 adapter for this window.".into())
    }));
    eframe::WgpuConfiguration {
        wgpu_setup: setup.into(),
        ..Default::default()
    }
}
