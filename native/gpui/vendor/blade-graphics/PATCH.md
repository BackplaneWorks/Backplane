# blade-graphics 0.7.1 vendor patch

Vendored from crates.io `blade-graphics` 0.7.1 (excluding the 2.5 MB `etc/` docs directory) with one change in `src/vulkan/init.rs`:

- **Skip Vulkan ray-tracing extension queries and activation by default** (`VK_KHR_acceleration_structure`, `VK_KHR_ray_query`, `VK_KHR_deferred_host_operations`, `VK_KHR_buffer_device_address`). Neither GPUI nor `viewers/solid_gpu.rs` uses ray tracing; enabling those extensions on NVIDIA causes the Vulkan driver to `dlopen` `libcuda.so` and `libnvidia-rtcore.so`, open `/dev/nvidia-uvm`, and allocate extra driver heaps (~85 MB RSS).
- Escape hatch: set `BACKPLANE_BLADE_RAY_TRACING=1` to restore upstream ray-tracing probing.
