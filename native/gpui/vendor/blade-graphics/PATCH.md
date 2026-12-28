# blade-graphics 0.7.1 vendor patch

Vendored from crates.io `blade-graphics` 0.7.1 (excluding the 2.5 MB `etc/` docs directory) with these changes:

- `src/vulkan/init.rs`: **skip Vulkan ray-tracing extension queries and activation by default** (`VK_KHR_acceleration_structure`, `VK_KHR_ray_query`, `VK_KHR_deferred_host_operations`, `VK_KHR_buffer_device_address`). Neither GPUI nor `viewers/solid_gpu.rs` uses ray tracing; enabling those extensions on NVIDIA causes the Vulkan driver to `dlopen` `libcuda.so` and `libnvidia-rtcore.so`, open `/dev/nvidia-uvm`, and allocate extra driver heaps (~85 MB RSS).
- Escape hatch: set `BACKPLANE_BLADE_RAY_TRACING=1` to restore upstream ray-tracing probing.
- `src/vulkan/{mod.rs,surface.rs,command.rs}`: `Surface::take_out_of_date` and `CommandEncoder::take_present_out_of_date` say that a picture was not presented because the swapchain is out of date (no image to draw into, or `vkQueuePresentKHR` refused it). Upstream only logs it. gpui's X11 windows use them to make the swapchain anew and present again.
