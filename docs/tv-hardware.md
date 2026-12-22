# Hardware and system of the TV

This file lists the hardware and the system capabilities of the Samsung S90C (Tizen 7, SoC `sdp-pontusm`). All facts come from read commands on 2026-12-07. Nothing on the TV was changed. The `dd` test in "Storage" wrote one temporary file and deleted it.

Each command runs as root through `tizenforge exec --root '<command>'`. Commands for the display and the audio need `XDG_RUNTIME_DIR=/run`, and the display commands also need `WAYLAND_DISPLAY=wayland-0`. The TV has no `timeout`, `strings`, `readelf`, `python3` or `ethtool`. It has `grep`, `awk`, `od`, `iw`, `mii-tool`, `pactl` and `vconftool`.

During the reads the TV was on and showed its screensaver (`com.samsung.tv.spotlight-ss`). The load average was about 10. Thus the numbers for "idle" are for a TV with the screensaver. Neither `GamesHost01` nor `RetroGames` ran at any time.

## Summary for the game player

- The CPU is 4 × Cortex-A72 with NEON and VFPv4, up to 1.7 GHz. The governor is `interactive`, and `performance` is the only other governor.
- About 940 MB of RAM is available. A zram swap of 912 MB exists. Memory cgroups do not exist, so no limit applies to an app, but the `resourced` daemon manages memory.
- The GPU is a Mali-G51 with 2 cores. The driver is Mali r23p0 with OpenGL ES 3.2 and EGL 1.4. No Vulkan driver and no OpenCL library exist.
- The panel runs at 120 Hz. The compositor surface is 1920 × 1080.
- The `/opt` partition has 1.9 GB free. It is eMMC, with 22 MB/s write and 72 to 191 MB/s read in the test.
- On 2026-12-07, no gamepad was paired. `/dev/uinput` is open to all users. `/dev/uhid` is root only.
- The Wi-Fi link used 5 GHz at 390 Mbit/s on 2026-12-20. On 2026-12-07 it used 2.4 GHz at 104 Mbit/s. The Ethernet port is not connected.
- An NPU with two cores exists (`triv2`, `npumgr_server`, nnstreamer). Whether an app can use it is not known.
- The picture goes through a hardware compositor with a video plane under the UI planes, a 2D accelerator, a frame rate converter and a local dimming block.
- The TV has SDL2 2.0.14, OpenAL, PulseAudio and ALSA libraries as signed system files.
- The thermal driver cuts the CPU to 700 MHz when the sensor passes 113 degrees. The sensor read 63 at idle and 70 after 180 s.

## CPU

| Item | Value | Command |
|------|-------|---------|
| Core | Cortex-A72 (implementer `0x41`, part `0xd08`), `CPU architecture: 7`, 4 cores, all online | `cat /proc/cpuinfo` and `cat /sys/devices/system/cpu/online` |
| Model line | `ARMv7 Processor rev 0 (v7l)`, hardware `Samsung Pontus Series` | `cat /proc/cpuinfo` |
| Device tree | `samsung,dtv samsung,sdp-pontusm` | `cat /proc/device-tree/compatible` |
| Features | `half thumb fastmult vfp edsp neon vfpv3 tls vfpv4 idiva idivt vfpd32 lpae evtstrm aes pmull sha1 sha2 crc32` | `grep Features /proc/cpuinfo` |
| Frequencies | 200 MHz to 1700 MHz in steps of 100 MHz (16 steps) | `cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_available_frequencies` |
| Frequency in the test | 1000 MHz for all cores | `cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_cur_freq` |
| Governor | `interactive`. Available: `interactive`, `performance`. The driver is `sdp_cpufreq`. | `cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor` and `scaling_available_governors` and `scaling_driver` |
| Limits | `scaling_min_freq` 200000 and `scaling_max_freq` 1700000 on all cores | `cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_max_freq` |
| Kernel mode | 32-bit with `lpae`. glibc 2.30 with the loader `/lib/ld-linux.so.3`. | `getconf GNU_LIBC_VERSION` and `ls /lib/ld-linux*` |

The ARM cryptography extensions (`aes`, `pmull`, `sha1`, `sha2`, `crc32`) are present. The 32-bit kernel runs on a 64-bit capable core. `idiva` and `idivt` mean hardware integer division in ARM and Thumb mode. A core build for `armv7ve` with `-mfpu=neon-vfpv4` is possible. The userland is soft-float (see [testing.md](testing.md)), so the calling convention stays soft-float. The compiler can still use NEON instructions inside a function.

Not found: the cache sizes. The directory `/sys/devices/system/cpu/cpu0/cache` does not exist, and the kernel has no `cpuidle` directory. The Cortex-A72 normally has 32 KB L1 data cache per core and a shared L2 cache, but the TV does not report it.

The governor and the clock are managed by Samsung. A run at the lowest clock can take up to 6 ms per frame instead of 1.7 ms. Writing `performance` to the governor is a change of a live setting, so this report does not test it.

## Memory

| Item | Value | Command |
|------|-------|---------|
| Total RAM | 1825140 kB (1.74 GiB) | `grep MemTotal /proc/meminfo` |
| Zones | `HighTotal` 1220608 kB and `LowTotal` 604532 kB | `grep -E 'HighTotal\|LowTotal' /proc/meminfo` |
| Free with the screensaver | `MemFree` 176044 kB, `MemAvailable` 936904 kB, `Cached` 848568 kB | `grep -E 'MemFree\|MemAvailable\|^Cached' /proc/meminfo` |
| Swap | `/dev/zram0`, 912368 kB, priority -2, 264288 kB used | `cat /proc/swaps` |
| zram | `disksize` 934268928, algorithm `zstd` (`lz4` available), 4 streams | `cat /sys/block/zram0/disksize` and `comp_algorithm` and `max_comp_streams` |
| zram data | `mm_stat`: 270835712 bytes original, 73591033 compressed, 76673024 used. The ratio is 3.7 to 1. | `cat /sys/block/zram0/mm_stat` |
| Swappiness | 100 | `cat /proc/sys/vm/swappiness` |
| CMA | `CmaTotal` 356352 kB (348 MiB), `CmaFree` 153300 kB. `CmaUsed-DMA` is 38188 kB and `CmaUsed-USER` is 164864 kB. | `grep -i cma /proc/meminfo` |
| Overcommit | 1 (always allow) | `cat /proc/sys/vm/overcommit_memory` |

The 32-bit kernel has a `HighMem` zone. Most of the RAM (1.16 GiB) is high memory, which a process can use but the kernel cannot map in full. The CMA area is part of the 1.74 GiB. The decoders and the GPU use it. A player that holds large buffers competes with them.

Not found: the CMA size from the kernel command line. `/proc/cmdline` has no `cma=` entry, and `/sys/kernel/debug/cma` does not exist (no debugfs mount). The 348 MiB comes from `/proc/meminfo`. The DDR type, the DDR speed and the memory bandwidth are also not known. The kernel log has no DDR line, and no read-only bandwidth test exists.

## GPU

| Item | Value | Command |
|------|-------|---------|
| GPU | Mali-G51, 2 cores, `r1p1`, id `0x7090` | `cat /sys/devices/platform/soc/sdp_gpu/gpuinfo` |
| Core mask | `0x3` (both cores available) | `cat /sys/devices/platform/soc/sdp_gpu/core_mask` |
| GPU DVFS | `dvfs_on` 1, `dvfs_period` 20, power policy `coarse_demand` | `cat /sys/devices/platform/soc/sdp_gpu/dvfs_on` and `power_policy` |
| Device node | `/dev/mali0`, mode 0666 | `ls -l /dev/mali0` |
| Driver | `/usr/lib/driver/libmali.so` (15 MB). `libEGL.so.1`, `libGLESv1_CM.so.1` and `libGLESv2.so.2` link to it. Release string `r23p0-01rel0`. | `ls -l /usr/lib/driver` and `grep -a -o -E 'r[0-9]+p[0-9]+-[0-9a-z]+' /usr/lib/driver/libmali.so` |
| EGL version | 1.4 (library `libEGL.so.1.4`) | `ls -l /usr/lib/libEGL*` |
| GLES version | OpenGL ES 3.2 (string in the driver). The Tizen feature list only names GLES 1.1 and 2.0. | `grep -a -o 'OpenGL ES [0-9.]*' /usr/lib/driver/libmali.so` and `grep opengles /etc/config/model-config.xml` |
| Wayland EGL | `libwayland-egl.so.1` and `libwayland-egl-tizen.so.1` | `ls /usr/lib \| grep wayland-egl` |
| gbm | `libgbm.so.1` is present | `ls /usr/lib \| grep gbm` |
| Texture formats | ETC and 3DC are listed as supported. ATC, PTC, PVRTC and UTC are listed as not supported. ASTC strings are in the driver. | `grep opengles.texture_format /etc/config/model-config.xml` |

Extensions. The lists below come from the extension names that are text strings inside `libmali.so`. The lists that a running context returns are in [s90c-gpu.txt](../tests/ui-bench/media/s90c-gpu.txt). They do not have all names of the driver strings. The command for both lists is `grep -a -o -E '(EGL\|GL)_(KHR\|EXT\|OES\|ARM\|IMG\|TIZEN\|WL)_[A-Za-z0-9_]+' /usr/lib/driver/libmali.so`.

EGL extensions in the driver:

- Surface and platform: `EGL_KHR_surfaceless_context`, `EGL_KHR_no_config_context`, `EGL_EXT_platform_base`, `EGL_EXT_client_extensions`, `EGL_WL_bind_wayland_display`, `EGL_TIZEN_image_native_surface`, `EGL_TIZEN_surface_get_buffer`.
- Buffers and images: `EGL_KHR_image`, `EGL_KHR_image_base`, `EGL_EXT_image_dma_buf_import`, `EGL_KHR_gl_texture_2D_image`, `EGL_KHR_gl_renderbuffer_image`.
- Sync and swap: `EGL_KHR_fence_sync`, `EGL_KHR_wait_sync`, `EGL_ARM_implicit_external_sync`, `EGL_EXT_swap_buffers_with_damage`, `EGL_KHR_partial_update`.
- Other: `EGL_KHR_create_context`, `EGL_EXT_create_context_robustness`, `EGL_IMG_context_priority`, `EGL_EXT_pixel_format_float`, `EGL_EXT_yuv_surface`.

GLES extensions in the driver, the ones that matter for a libretro player:

- Shaders and framebuffer: `GL_ARM_shader_framebuffer_fetch`, `GL_ARM_shader_framebuffer_fetch_depth_stencil`, `GL_EXT_shader_pixel_local_storage`, `GL_EXT_gpu_shader5`, `GL_EXT_geometry_shader`, `GL_EXT_tessellation_shader`, `GL_KHR_blend_equation_advanced`.
- Textures: `GL_EXT_texture_buffer`, `GL_EXT_texture_border_clamp`, `GL_EXT_texture_filter_anisotropic`, `GL_EXT_texture_format_BGRA8888`, `GL_EXT_texture_storage`, `GL_EXT_copy_image`, `GL_EXT_buffer_storage`, `GL_EXT_color_buffer_float`, `GL_EXT_color_buffer_half_float`, `GL_EXT_sRGB`, `GL_OES_texture_float_linear`, `GL_OES_texture_npot`, `GL_OES_texture_3D`.
- Compression: `GL_KHR_texture_compression_astc_ldr`, `GL_KHR_texture_compression_astc_hdr`, `GL_OES_compressed_ETC1_RGB8_texture`.
- Image import: `GL_OES_EGL_image`, `GL_OES_EGL_image_external`, `GL_OES_EGL_image_external_essl3`, `GL_EXT_YUV_target`, `GL_EXT_image_dma_buf_import`, `GL_EXT_external_buffer`.
- Programs and debug: `GL_OES_get_program_binary`, `GL_ARM_mali_program_binary`, `GL_ARM_mali_shader_binary`, `GL_KHR_debug`, `GL_EXT_disjoint_timer_query`, `GL_KHR_robustness`.
- Tile rendering: `GL_EXT_multisampled_render_to_texture`, `GL_EXT_multisampled_render_to_texture2`, `GL_EXT_discard_framebuffer`.

The driver also lists the fixed-function extensions of GLES 1.1 (`GL_OES_matrix_palette` and similar). They do not matter for the player.

Vulkan:

- The loader `/usr/lib/libvulkan.so.1.3.208` is present. The only layer is `VK_LAYER_window_system_integration` (`/usr/local/etc/vulkan/implicit_layer.d`), which adds `VK_KHR_wayland_surface` and `VK_KHR_swapchain`.
- No ICD file exists. The directories `/etc/vulkan/icd.d` and `/usr/share/vulkan/icd.d` are empty. `libmali.so` has no `vkCreateInstance` and no `vkGetInstanceProcAddr` symbol.
- Result: no Vulkan device is available. The loader exists, but it has no driver to load. Only the loader is present.
- Commands: `ls -l /usr/lib/libvulkan*`, `ls /etc/vulkan/icd.d /usr/share/vulkan/icd.d`, `grep -a -c vkGetInstanceProcAddr /usr/lib/driver/libmali.so`, `find / -xdev -iname '*_icd*.json'`.

OpenCL: no `libOpenCL` library, no `/etc/OpenCL/vendors` directory and no `clGetPlatformIDs` symbol in `libmali.so`. Command: `find / -xdev -iname '*opencl*'` and `ls /etc/OpenCL`. The GPU cannot run compute kernels through OpenCL. Compute shaders need GLES 3.1 or later, and the driver string says 3.2. The extension `GL_ANDROID_extension_pack_es31a` is in the driver.

A running GLES context reports `GL_MAX_TEXTURE_SIZE` 8192. The TV has no `eglinfo` or `es2_info` tool.

Not found:

- The current GPU clock. The `sdp_gpu` directory has `dvfs_usage` (28 in the test) but no frequency file. The kernel log gives the range: `mali sdp_gpu: gpu Max Freq = 750 KHz` and `Min Freq = 150 KHz` (command: `dmesg | grep 'sdp_gpu'`). The unit in the message is almost certainly MHz, because the first throttle limit of 185000 fits a value in kHz of 185 MHz.

## Display

| Item | Value | Command |
|------|-------|---------|
| Compositor output | `LVDS-0`, connected, `DPMS_ON`, 1920 × 1080 at (0,0) | `enlightenment_info -screen_info` |
| DRM connector | `card0-LVDS-1`, connected, enabled | `cat /sys/class/drm/card0-LVDS-1/status` and `enabled` |
| DRM modes | 1920x1080, 1024x768, 800x600 (twice), 848x480, 640x480. No refresh rate is listed. | `cat /sys/class/drm/card0-LVDS-1/modes` |
| Panel frequency | `db/frc_tcon/panel_vfreq` is 120 | `vconftool get db/frc_tcon/panel_vfreq` |
| FRC device | `tztv_frc` and `tztv_tcon` classes exist, so a frame rate converter sits between the SoC and the panel | `ls /sys/class \| grep tztv` |
| Screen features | 32 bits per pixel, 316 dpi, size class 1080 × 1920 | `grep 'feature/screen' /etc/config/model-config.xml` |
| Game mode | `hdmi1_game_mode_manual` and `hdmi2_game_mode_manual` are `True`. `hdmi_latency_level/hdmi1` is 0. | `vconftool get db/menu/system/external_device_manager/hdmi1_game_mode_manual` and `db/menu/support/hdmi_latency_level/hdmi1` |

The panel is a 4K panel at 120 Hz (S90C), but the app sees only a surface of 1920 × 1080. The video planes and the scaler of the SoC scale the surface. The compositor mode list has no 50, 60 or 120 Hz entry. Thus an app cannot select a refresh rate through DRM. The compositor decides what the panel shows, and an app draws at the rate that `eglSwapBuffers` allows. The .NET test host drew with GLES at 59 fps on 2026-12-07. Later wp_presentation feedback gave a display cycle of 20.02 ms, see [presentation.md](presentation.md#composition-and-presentation-feedback). The cycle can change after a restart of the TV.

The HDMI switch (`extcon1`, name `tztv_hdmi_sw`) lists `HDMI1` to `HDMI8`, `DP1`, `OPS` and `HDBT`, with `ARC=1` and `EARC=1`. No HDMI input was active. Command: `cat /sys/class/extcon/extcon1/state`. This shows that the HDMI inputs and eARC are in the hardware.

Not found:

- VRR and ALLM. No setting name for VRR, ALLM or FreeSync exists in the Buxton databases (`/etc/buxton2/system.db`, `/opt/var/lib/buxton2/system.db`, `/var/lib/buxton2/system.db`). The only game keys are the `game_mode_manual` entries above. Both apply to HDMI inputs and not to the apps on the TV. The only match for `allm` in `webapis.js` is the text `allM`, which is not a feature name.
- HDR. No `hdr` key name exists in the databases and `model-config.xml` has no HDR feature. The decoder list below includes 10-bit HEVC, VP9 and AV1, so the video path takes 10-bit content. No window EGL configuration has more than 8 bits per channel, see [presentation.md](presentation.md#s90c-color-precision).
- The EDID of the panel.

## Video decode

The list comes from `/etc/config/resource_information.xml` (chipset `PONTUSM`, comment "4K60P + 4K60P dual decoding"). It lists the decoder resources of the Samsung OpenMAX layer. The file shows what the platform can allocate. It does not prove that an app can open each decoder. Command: `grep -a '<category' /etc/config/resource_information.xml`.

| Codec | Largest entry in the list |
|-------|---------------------------|
| H.264 | UHD 8-bit 60p, FHD 8-bit 120p |
| HEVC | UHD 10-bit 120p, also 10-bit 4:2:0, SHVC and VR360 |
| VP9 | UHD 10-bit 60p |
| AV1 | UHD 10-bit 120p |
| AVS2 | UHD 10-bit 60p |
| MPEG-1, MPEG-2, MPEG-4, H.263, WMV9, VP8, AVS, AVS+, RV | FHD 8-bit 60p |
| JPEG, MJPEG | JPEG up to 8k 8-bit, MJPEG UHD |
| HEIC | UHD |

Decoder devices: `/dev/video10` and `/dev/video11` (`OMX.SDP.video_decoder.mfc0` and `mfc1`), and `/dev/video60` and `/dev/video61` (`OMX.SDP.video_decoder.dvde0` and `dvde1`). Command: `grep -a 'sec_vid_dec' /etc/config/resource_information.xml | sort -u`. Other video nodes exist: `/dev/video12` to `14`, `20` to `22`, `24`, `28`, `30` to `33`, `40`, `50`, `51`, `62` and `63`. Their use is not documented. Command: `ls /dev/video*`.

Audio decoders in the same file: AAC, HE-AAC, AC3, EAC3, AC4, MPEG, MPEG-H, TrueHD, Opus, Vorbis, WMA, ADPCM, PCM and G2COOK. Two scalers (`scaler` and `scaler-sub`) exist, with variants for interlaced, progressive and VR360. A video encoder entry exists (`video-encoder`).

An app uses the video decoders through the native player. A libretro core does not use them. The `/etc/config/model-config.xml` file also lists `multimedia.media_codec` as `false`, so the Tizen `MediaCodec` API is not open to apps.

## Audio

| Item | Value | Command |
|------|-------|---------|
| ALSA cards | 0 `sdpaudio`, 1 `AMP` (TZTV Audio AMP), 2 `sdpsif`, 3 `sdpcard3` | `cat /proc/asound/cards` |
| Playback devices | Card 0: devices 0 to 4 and 8 (`NPP Speaker`, `Remote effect`, `PP Speaker`, `Remote1 Spk`, `Main effect2`). Card 2: device 0. Card 3: device 0 (`Sub effect`). | `cat /proc/asound/pcm` |
| Capture devices | Card 0: three `pcm dump` devices. Card 2: `mic1 cap` and two more. Card 3: `DNSe Capture`. | `cat /proc/asound/pcm` |
| PulseAudio | Version 15.0, socket `/run/pulse/native`, user `pulse`, protocol 35 | `XDG_RUNTIME_DIR=/run pactl info` |
| Default sink | `tizenaudio-sink`, module `module-tizenaudio-sink`, `s16le 2ch 48000Hz` | `pactl list short sinks` |
| Other sink | `sink_null`, `s16le 2ch 44100Hz` | `pactl list short sinks` |
| Sources | `tizenaudio-sink.monitor`, `tizentv-builtin-source` (16000 Hz), `alsa_input.hw_3_2` (48000 Hz), null sources | `pactl list short sources` |
| Default sample format | `s16le 2ch 44100Hz` | `pactl info` |
| Latency | 0 µs reported, `configured` 0 µs. The sink was in state `SUSPENDED`. | `pactl list sinks \| grep -E 'Latency\|State'` |
| Sink flags | `DECIBEL_VOLUME LATENCY`, volume 100 % | `pactl list sinks` |
| Audio controller | `avocd` runs and controls the output | `ps -eo pid,args \| grep avocd` |

The only real output is `tizenaudio-sink` at 48000 Hz and 16 bit stereo. The player uses `audio_out` at 48000 Hz, which matches the native rate and needs no resampling in PulseAudio. The Tizen PCM devices on card 0 are Samsung sound-processing stages (DNSe and effects) and not plain outputs. The sound path of the TV adds its own processing delay.

The `/sys/class/sound` and `/proc/asound/card*/pcm*/sub0/hw_params` files show data only for an open stream, and the test must play no sound. Thus the supported sample rates and the real output latency are not measured.

Not found:

- The sample rates that the ALSA devices accept. The `hw_params` files need an open stream.
- The real latency. PulseAudio reports 0 µs for a suspended sink. A measurement needs playback, for example `audio_out` with the `"silent"` setting of the player, and a comparison of the buffer fill with the time.
- The Bluetooth audio route. The `db/btapp/audio_multi_output_on_off` key exists. Its value was not read, because the Bluetooth settings must stay unchanged.

## Storage

| Item | Value | Command |
|------|-------|---------|
| Device | `mmcblk0`, eMMC, name `8GTF4R`, 15269888 sectors (7.28 GiB), manufacturer id `0x15`, date 11/2023 | `cat /sys/block/mmcblk0/size` and `device/name` and `device/manfid` and `device/date` |
| Scheduler | `mq-deadline` and `bfq` available, read-ahead 128 kB, not rotational | `cat /sys/block/mmcblk0/queue/scheduler` and `read_ahead_kb` |
| Boot partitions | `mmcblk0boot0`, `mmcblk0boot1` | `ls /sys/block` |
| Root | `/dev/mmcblk0p19`, `vdfs`, read-only, 1.6 GB, 100 % used | `mount \| grep ' / '` and `df -h /` |
| `/opt` | `/dev/mmcblk0p21`, `vdfs` (`rw,relatime,dncs`), 3.9 GB, 2.1 GB used, 1.9 GB free | `df -h /opt` and `mount \| grep /opt` |
| `/home/owner` | A link to `/opt/usr/home/owner`. It is on the same partition as `/opt`, so it has the same 1.9 GB free. | `readlink -f /home/owner` and `df -h /home/owner/` |
| `/opt/usr/home/owner/content` | The same partition as `/opt` | `mount \| grep content` |
| `/tmp` | `tmpfs`, 892 MB, 836 MB free. The size counts against RAM. | `df -h /tmp` |
| Other partitions | `/mnt/systemrw` (20 MB), `/mnt/drm` (12 MB), `/factory_peq` (9.3 MB, read-only), `/opt/media` (`tmpfs`) | `df -h` |
| File systems in the kernel | `vdfs`, `squashfs`, `vfat`, `msdos`, `fuse`, `fuseblk`, `ecryptfs`, `tmpfs`, `ramfs`, `cgroup`, `cgroup2` | `cat /proc/filesystems` |

The file system `ext4`, `f2fs`, `exfat`, `ntfs`, `cifs` and `nfs` are not in `/proc/filesystems`. A USB stick with `vfat` mounts. `fuse` is present, so a user-space file system works if the signed runtime can open `/dev/fuse`. This report did not test that.

Read-speed test on `/opt` (the file was deleted afterward, and `ls` confirmed it):

- Write of 100 MB of zeros with `dd if=/dev/zero of=/opt/hwtest.bin bs=1M count=100 conv=fsync`: 4.69 s, 22.3 MB/s.
- First read with `dd if=/opt/hwtest.bin of=/dev/null bs=1M iflag=direct`: 0.55 s, 191 MB/s.
- Second read with the same command: 1.46 s, 71.7 MB/s.

The two reads differ by a factor of 2.7. The file held only zeros, and the `vdfs` file system can compress data. Thus these figures are an upper bound for compressible data. The lower figure (72 MB/s) is a better guess for ROM files. The test ran while the screensaver used the CPU and the eMMC. A test with random data was not made.

## Input

Command: `cat /proc/bus/input/devices` and `ls /dev/input`. There are 22 event nodes (`event0` to `event18`, `event21`, `event23`, `event25`) and `mouse0`. No gamepad was connected during the test.

| Device name | Node | Capability |
|-------------|------|------------|
| `sdp-mcirb`, `wt61p807 rc device`, `wt61p807 panel key device`, `Smart Control` | `event0` to `event3` | Keys and relative axes (`EV=100017`), the IR remote and the panel keys |
| `Smart Control 2016` | `event4` | Keys only (`EV=3`) |
| `AUTO_MODE_DEVICE` (two devices), `detent_key_device`, `Context-manager Device`, `virtual key device`, `bt_headset` | `event5` to `event8`, `event11`, `event12` | Keys, relative axes and synchronization events from Samsung services |
| `Remote-Input(Mouse)` | `event9`, `mouse0` | Relative pointer (`REL=103`) |
| `Remote-Input(Keyboard)` | `event10` | Keys |
| `dummy-uinput` (nine devices) | `event13` to `event18`, `event21`, `event23`, `event25` | Keys only. They are uinput devices that a Samsung service created. |

Other facts:

- `/dev/uinput` has mode 0666, so any app can create a virtual device. `/dev/uhid` has mode 0600 and the owner is root. The directory `/dev/hidraw*` does not exist.
- The event nodes are `root:input 0660`. The [README of tizenforge-gamepad](../crates/tizenforge-gamepad/README.md) describes how a root helper gives the descriptors to the app.
- The Bluetooth class directory `/sys/class/bluetooth` does not exist. The `MTK_BT_chrdev` class exists, so the Bluetooth controller is probably a MediaTek chip behind a character device and not the Linux `hci` stack. A Bluetooth controller was not paired or changed.
- The controller drivers in the kernel are `playstation`, `xpadneo`, `microsoft`, `sony`, `nintendo` and `xpad` (read on 2026-12-07, not read again).
- USB: `usb1` to `usb8` host controllers (`sdp-xhci-hcd`). Two run at 5000 Mbit/s (`usb4`, `usb6`), four at 480 Mbit/s and two at 12 Mbit/s. Attached devices: a MediaTek `Wireless_Device` at 480 Mbit/s, a hub (`USB2.0 Hub`) with a Samsung `STL1 CDC and Bulk` device and a Silicon Labs `SmartThings Dongle` (12 Mbit/s). Command: `for d in /sys/bus/usb/devices/*; do echo $d $(cat $d/product) $(cat $d/speed); done`.

Which of the `usb4` and `usb6` ports is on the outside of the TV is not known. A USB 3 port can serve a wired controller or an external drive at a higher speed than the Wi-Fi.

## Network

| Item | Value | Command |
|------|-------|---------|
| `eth0` | Driver `sdp-gmac` (`/soc/emac`). Down, `NO-CARRIER`. The PHY advertises 10, 100 and 1000 Mbit/s (full and half duplex). | `ip -br link` and `mii-tool -v eth0` |
| `wlan0` | Up, with an IPv4 address | `ip -br addr` |
| `p2p0` | Wi-Fi Direct, `dormant`, `NO-CARRIER` | `ip -br link` |
| `lo` | Loopback | `ip -br addr` |
| Wi-Fi link | On 2026-12-20: 5 GHz, 5220 MHz (channel 44), tx bitrate 390.0 Mbit/s, signal -63 dBm, mode managed. On 2026-12-07: 2.4 GHz, channel 3, 104.0 Mbit/s, -69 dBm. | `iw dev wlan0 link` and `iw dev wlan0 info` |
| Wi-Fi capability | Band 1 (2.4 GHz) HT20/HT40, MCS 0 to 7. Band 2 (5 GHz) with VHT. | `iw phy` |
| Wi-Fi adapter | A MediaTek USB device (`3-1`) at 480 Mbit/s is the likely adapter | `cat /sys/bus/usb/devices/3-1/product` |
| MTU | 1500 on `eth0`, `wlan0` and `p2p0` | `cat /sys/class/net/*/mtu` |

The link speed of `wlan0` is not in `/sys/class/net/wlan0/speed` (the file returns `Invalid argument`). The value comes from `iw`. The tx bitrate is the transmit rate of one moment. The receive rate and the throughput are lower. A download of 100 MB takes about 2 s at best at 390 Mbit/s and about 8 s at 104 Mbit/s.

The access point and the router choose the band, so the band can change between readings. The USB bus for the adapter is USB 2.0, which limits the rate to well under 480 Mbit/s. A wired link would give 1000 Mbit/s if a cable were attached. The `eth0` port has no link, so no speed was measured.

The addresses, the MAC addresses and the access point name are not written here.

## Thermal

The kernel has no `/sys/class/thermal` zones and no `hwmon` devices. The Samsung driver `sdp-thermal` at `/sys/devices/platform/soc/f60000.thermal` replaces them.

| Item | Value | Command |
|------|-------|---------|
| Sensor now | `temperature` 63 | `cat /sys/devices/platform/soc/f60000.thermal/temperature` |
| History | `boot_temp` 61, `exec_temp` 65, `after_60sec_temp` 69, `after_120sec_temp` 69, `after_180sec_temp` 70 | `cat /sys/devices/platform/soc/f60000.thermal/*_temp` |
| State | `throttle_on` 1, `tmu_state` 2, GPU `thermal_throttle_on` 1 | `cat /sys/devices/platform/soc/f60000.thermal/tmu_state` and `/sys/devices/platform/soc/sdp_gpu/thermal_throttle_on` |
| First throttle | Start at 113, stop at 102. The limit is 700000 for the CPU and 185000 for the GPU. | `od -An -tx1 /sys/firmware/devicetree/base/soc/thermal/start_1st_throttle` and the files `stop_1st_throttle`, `cpu_limit_1st_throttle`, `gpu_limit_1st_throttle` |
| Second throttle | Start at 125, stop at 118. The limits are the same as for the first throttle. | the files `start_2nd_throttle`, `stop_2nd_throttle`, `cpu_limit_2nd_throttle`, `gpu_limit_2nd_throttle` |
| Third throttle | Start 990, stop 900, hotplug at 999. The limits are the same. | the files `start_3rd_throttle`, `stop_3rd_throttle`, `start_3rd_hotplug`, `cpu_limit_3rd_throttle` |
| Cold throttle | Start 40, stop 45 | the files `start_cold_throttle` and `stop_cold_throttle` |

The device tree files hold 32-bit big-endian numbers. The values in the table are decimal.

The units are not written in the files. The sensor reads 63 to 70 on a running TV, so the unit is almost certainly degrees Celsius. The CPU limit 700000 matches a value in kHz (700 MHz, which is a valid step in the CPU frequency list). The GPU limit 185000 is probably in kHz too, that is 185 MHz. The values 990, 900 and 999 for the third stage are far above a possible temperature. They are probably a disabled stage. These readings are assumptions and not documented facts.

If the assumptions hold, a long game session that heats the SoC to 113 degrees cuts the CPU to 700 MHz. That is 41 % of the maximum clock, and a core that needs 1.7 GHz drops frames at once. The temperature after 180 s of the screensaver was 70, so a CPU-heavy core can reach the limit. A test that runs a core for 30 minutes and logs `temperature` and `scaling_cur_freq` once per second would show it.

## Kernel and cgroups

| Item | Value | Command |
|------|-------|---------|
| Kernel | Linux 5.4.77, `SMP PREEMPT`, built 2024-02-12 with Tizen GCC 9.2.0 | `cat /proc/version` |
| Kernel config | Not available. `/proc/config.gz` does not exist, and `/sys/kernel/config` does not exist. | `ls -l /proc/config.gz` |
| cgroup v1 controllers | `cpuset`, `cpu`, `cpuacct`, `blkio`, `devices`, `freezer`, `net_cls`. A `memory` controller does not exist. | `cat /proc/cgroups` |
| cgroup v2 | Mounted at `/sys/fs/cgroup/unified` (only for systemd) | `mount \| grep cgroup2` |
| Resource daemon | `resourced` with the group `/sys/fs/cgroup/resourced/Apps` | `ls /sys/fs/cgroup/resourced` |
| Root CPU group | `cpu.shares` 1024, `cpu.cfs_quota_us` -1 (no quota), period 100000 | `cat /sys/fs/cgroup/cpu/cpu.shares /sys/fs/cgroup/cpu/cpu.cfs_quota_us` |
| cpuset | `0-3` | `cat /sys/fs/cgroup/cpuset/cpuset.cpus` |

An app process (`ScreenSaverContent.dll`, pid 21713, user 5001) shows these limits. Command: `cat /proc/<pid>/cgroup /proc/<pid>/limits /proc/<pid>/status` and `cat /proc/<pid>/oom_score_adj`.

- Its cgroups are `cpu:/running` and `resourced_cgroup:/Apps`. No `memory` cgroup exists, so there is no memory limit through cgroups.
- `Cpus_allowed_list` is `0-3`. The app can use all four cores.
- `RLIMIT_AS`, `RLIMIT_DATA` and `RLIMIT_RSS` are unlimited. Open files: 4096. Processes: 11471. Core file size: 0. Real-time priority: 0, so the app cannot ask for real-time scheduling.
- `oom_score_adj` is 200, so the kernel OOM killer takes an app before the system services (the services in `/etc/resourced/memory.conf` are in the `VIP_PROCESS` list).
- The root `cpu` group has no quota. The `running` group (the group of the app) was not read for its own `cpu.shares`.

The `resourced` daemon enforces memory policy in user space. It reads `/etc/resourced/memory.conf` and `proc.conf`. [Low memory behavior](oom.md) describes which apps it ends first. The risk for a game is that `resourced` or the OOM killer ends the game when the RAM is low. A kill during a game was not observed, and a large core with a large ROM was not tested.

## NPU

The SoC has a neural processing unit with two cores. Samsung names the driver `triv2` (device `/dev/triv2-0` and `/dev/triv2-1`) and the scheduler `trinity_sched` and `npusched`.

| Item | Value | Command |
|------|-------|---------|
| Kernel modules | `sdp_npu` and `sdp_npu_sched` | `grep npu /proc/modules` |
| Cores | Two blocks at `0x02010000` and `0x02210000`. Each has a control processor (`cp-mmreg`), a DSP (`dsp-mmreg`) and three `cbox` register blocks. | `grep sdp_npu /proc/iomem` |
| Interrupts | IRQ 79 and IRQ 80, named `triv2`. The count since boot was 133380 and 11402, so the NPU is in use by the TV software. | `grep triv2 /proc/interrupts` |
| Device nodes | `/dev/triv2-0`, `/dev/triv2-1` and `/dev/trinity_sched` are `root:root 0600`. `/dev/npusched` is `root:video 0660`. | `ls -l /dev/triv2-* /dev/trinity_sched /dev/npusched` |
| Class | `/sys/class/npu_class/npusched` | `ls -l /sys/class/npu_class` |
| IOMMU | `soc:srnpu_iommu` | `ls /sys/devices/platform/soc \| grep -iE 'npu\|ai'` |
| Manager | `/usr/bin/npumgr_server` runs as user `owner` (pid 1313 in the test). The client library is `libnpumgr_client.so`. | `ps -eo user,pid,args \| grep npumgr` |
| Engine | `libnpu-engine.so`, `libbackend-npu-impl-sec.so`, `libnpu-control-impl-sec.so`, `libppi-backend-npu.so`, `libppi-npu-control.so`. The engine reads `/etc/npu-engine.ini` (`num_threads=8`, log directory `/tmp/`). | `ls /usr/lib \| grep -iE 'npu'` and `grep -v '^#' /etc/npu-engine.ini` |
| ML libraries | `libcapi-nnstreamer`, `libcapi-ml-inference-single`, `libnnstreamer`, ArmNN with the TFLite parser, `libncnn`, `libopencv_dnn`, `libinference-engine-tflite` | `ls /usr/lib \| grep -iE 'nnstreamer\|armnn\|ncnn\|tflite\|opencv_dnn\|capi-ml'` |
| nnstreamer filters | `cpp`, `tensorflow1-lite`, `tensorflow2-lite`, `tensorflow2-lite-custom` and `vd_aifw` (the Samsung filter) | `ls /usr/lib/nnstreamer/filters` |
| Samsung AI sample | `libncnn_aifw_service_vision_style_transfer.so` | `ls /usr/lib \| grep aifw` |

Whether an app can use the NPU is not known. The manager and the `video` group give a likely route: an app process runs as user `owner`, which is in the groups `video` (44) and `display` (201). It can probably open `/dev/npusched`. The `triv2` nodes are root only, so the app would go through `npumgr_server`. This report did not open any NPU device and did not run a model. The TOPS rating and the clock of the NPU are not in any file that was read.

Upscaling: the picture quality functions of the TV (the AI upscale of Samsung) run in the picture pipeline, which is described in the next section. Nothing in the files shows that an app can feed its own frames into that upscaler. The GPU is the route that is known to work for an own upscale or filter.

## Picture pipeline and video planes

| Item | Value | Command |
|------|-------|---------|
| Hardware compositor | `enlightenment_info -hwc_wins` lists six windows. The UI windows (zpos 1 to 3) are 1920 × 1080 in `AR24` (ARGB8888). The video window (zpos 0, state `VD`) is below them in `XR24` and has the restriction `viewport`. | `XDG_RUNTIME_DIR=/run WAYLAND_DISPLAY=wayland-0 enlightenment_info -hwc_wins` |
| 2D accelerator | A `ga` block at `0x00580000` | `grep ' ga' /proc/iomem` |
| Local dimming | `sdp_ld` (`ba0000.sdp_ld`) | `grep sdp_ld /proc/iomem` |
| Frame rate converter | `sdp_frc` (`ba0000.sdp_frc`), the devices `/dev/sdpfrc` (root only) and `/dev/tztv_frc` | `grep frc /proc/iomem` and `ls -l /dev/sdpfrc /dev/tztv_frc` |
| Timing controller | `sdp_tcon` with a V-by-One block (`vx1-reg`). The kernel log shows repeated `tcon-monitor-sr ... read fail` lines. | `grep tcon /proc/iomem` and `dmesg \| grep TCON` |
| Picture quality devices | `/dev/sdp_pqe_dp` and `/dev/sdp_pqe_fdet`, mode 0666 | `ls -l /dev/sdp_pqe_*` |
| Unzip block | `300000.unzip` | `grep unzip /proc/iomem` |
| HDMI | `590000.hdmi` with the `esm` and `dsc` register blocks (DSC is the compression for high HDMI rates) | `grep hdmi /proc/iomem` |

The video plane lies under the UI planes. An app that plays video through the Samsung player puts the picture on that plane, and the hardware scales it. A libretro frontend that draws through GLES uses a UI plane instead. The UI planes are 1920 × 1080, so a GLES surface is scaled up by the plane hardware to the panel.

An ordinary app can use the 2D accelerator `ga` through `sdp_drm.ko`, see [hardware-jpeg.md](hardware-jpeg.md#graphics-accelerator).

## Other devices

| Item | Value | Command |
|------|-------|---------|
| Bluetooth | The devices `/dev/stpbt` (root only), `/dev/btusb0` (0666), `/dev/btpcm0`, `/dev/btpcm1` and `/dev/stpbt_sco` exist. `stpbt` is the MediaTek STP transport. This report did not query the Bluetooth service. | `ls -l /dev/stpbt* /dev/btusb0 /dev/btpcm*` |
| DVB tuner | `/dev/dvb/adapter0` with two frontends, four demuxes and four `dvr` nodes. All are mode 0666. | `ls -l /dev/dvb/adapter0` |
| IR | `/dev/lirc0` to `/dev/lirc3` and `/sys/class/rc/rc0` to `rc3` | `ls /dev/lirc* /sys/class/rc` |
| GPIO and I2C | 56 `gpiochip` nodes and 11 `i2c` buses | `ls /dev \| grep -cE 'gpiochip'` and `ls /dev \| grep -c 'i2c-'` |
| Micom (standby controller) | `/dev/micom-ar`, `micom-cec`, `micom-isp` and `micom-msg`. The RTC `rtc-wt61p807` sits on it. | `ls /dev/micom*` and `cat /sys/class/rtc/rtc0/name` |
| Serial | `ttyS0`, `ttyS2`, `ttyS3` (console at 115200), `ttyUSB0`, `ttyIOT` | `ls /dev/tty[SU]*` |
| TrustZone | `/dev/tzdev` (root only), `/dev/tzmem` and `/dev/tzdev_invoke`, `/dev/tzrsrc`, `/dev/tzlog` | `ls -l /dev/tz*` |
| Memory devices | `/dev/sdp_mem` (0666), `/dev/sdp_hwmem` and `/dev/sdp_ddrbus` (root only) | `ls -l /dev/sdp_mem /dev/sdp_hwmem /dev/sdp_ddrbus` |
| Entropy | `entropy_avail` 256 | `cat /proc/sys/kernel/random/entropy_avail` |
| LEDs and batteries | `/sys/class/leds` and `/sys/class/power_supply` are empty | `ls /sys/class/leds /sys/class/power_supply` |
| Camera | `tizen.org/feature/camera` is `false`. A `Camera` and a `Mic` entry exist in the resource list. | `grep feature/camera /etc/config/model-config.xml` |

## Libraries on the TV

These libraries are in `/usr/lib` and are signed system files. Command: `ls /usr/lib | grep -E '<name>'`.

- Graphics and windows: `libSDL2-2.0.so.0.14.0` (SDL 2.0.14), `libdrm`, `libwayland-client`, `libevas`, `libecore`, `libelementary`, `libfreetype`, `libharfbuzz`.
- Audio: `libasound.so.2`, `libpulse.so.0.24.0` and `libpulse-simple`, `libopenal.so.1.17.2`, `libopus`, `libvorbis`.
- Input: `libevdev` and `libinput.so.10`.
- Video software codecs: `libavcodec.so.58.134.100` (FFmpeg 4.4), `libavformat`, `libswscale`. Whether `libavcodec` here has software decoders only is not known.
- GStreamer 1.0 with Samsung plug-ins (`libgst-plugins-tvbase`, `libgstdrmelement`), `libgstwebrtc` and `libgstrtsp`.
- Compression and crypto: `libz`, `libbz2`, `liblzma`, `libssl3`, `libcrypto`, `libcurl`, `libsqlite3`, `libpng16`, `libjpeg`.

SDL2 on the TV is a possible target for cores that need it. The game player does not use it.

## Platform and security

| Item | Value | Command |
|------|-------|---------|
| Tizen | 7.0.0 (Tizen7/TV), build `T-PTMCDEUC-REL-202408210126`, build date 2024-08-20, build type `eng` | `cat /etc/os-release` and `cat /etc/info.ini` |
| Kernel command line | `root=/dev/mmcblk0p19`, `rootfstype=vdfs`, `ro`, `vmalloc=400M`, `model=4kbtin`, console `ttyS3,115200` | `cat /proc/cmdline` |
| Physical RAM | Two ranges: `0x20000000` to `0x69ffffff` (1.25 GiB) and `0x87000000` to `0xadffffff` (624 MiB). The sum is 1.85 GiB. The kernel reports 1.74 GiB after the reserved areas. | `grep 'System RAM' /proc/iomem` |
| Clock source | `arch_sys_counter` | `cat /sys/devices/system/clocksource/clocksource0/current_clocksource` |
| Security model | SMACK (`/sys/fs/smackfs`). SELinux does not exist. A root shell from `sdbd` has all capabilities, no `NoNewPrivs` and no seccomp filter. | `ls /sys/fs/smackfs` and `grep -E 'Seccomp\|CapEff\|NoNewPrivs' /proc/self/status` |
| Code signing | UEP (see [What the TV allows](https://github.com/TizenForge/loader/blob/main/docs/uep.md) of loader) | |
| User namespaces | `max_user_namespaces` 11471 | `cat /proc/sys/user/max_user_namespaces` |
| Uptime in the test | 18571 s. A standby does not reboot the TV. | `cat /proc/uptime` |
| Listening TCP ports | 7678, 8001, 8002, 8080, 15500 and 26101 on all or the LAN address. 7100, 8443, 9166, 9013 and 25365 on loopback only. | `netstat -ltn` |
| Largest processes | `DN_function-osd` 66 MB, `HomeLnch01` 64 MB, `DN_spotlight-ss` 53 MB, `DN_ver-launcher` 39 MB, `enlightenment` 26 MB (resident memory) | `ps -eo rss,comm --sort=-rss \| head` |

The model name `4kbtin` is from the kernel command line. The model name S90C does not come from the TV.
