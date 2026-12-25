# Media on the TV

This page records how the S90C with Tizen 7 plays media, and what an app can and cannot control. The facts come from the decompiled libraries of the TV and from read-only calls. [scope.md](scope.md) has the state of each part and its test.

## HDR

The TV selects the HDR mode from the stream. No call of an app selects it. `AvOutput::hdr_type` tells the mode, and `AvOutput::watch` gives `SystemEvent::HdrModeChanged`.

- An HEVC stream has the colors, the mastering display and the HDR10+ message in its packets. The app gives the packets to `EsPlayer::submit_packet` without a change.
- A VP9 stream has only its matrix. The transfer, the primaries and the mastering display are in the Matroska or WebM container. The app gives them with `EsPlayer::submit_video_packet`. The player writes them as text into the caps of its GStreamer source, as `matroska_color_info`, and they stay there until the next call.
- `AvOutput::color_space` gives the color space of the picture settings. With `Auto` the TV selects it from the video.

## Refresh rate

The TV matches the rate of the display output to the video, and no call of an app is necessary. When a video starts, `avocd` writes the rate to the property `output_res` of the display controller. The output gets 50 Hz for a video with 25, 50 or 100 frames each second, and 60 Hz for other videos. The app gives the exact frame rate in `VideoStreamInfo::framerate`, for example 24000 / 1001.

`AvOutput::output_rate` reads the rate of the output. The TV keeps the rate after the video, also behind the Home screen, until the next video needs the other rate. The interrupt counters `sdp_dp_syso` and `FRC_VA` in `/proc/interrupts` confirm the rate: they counted 101 interrupts in 2 s at 50 Hz.

`AvOutput::panel_refresh_rate` reads the vconf key `db/frc_tcon/panel_vfreq`. This is the nominal rate of the panel. It stays at 120 also while the output has 50 Hz. We did not measure the rate of the panel itself.

`GetRefreshRate` of `avocd` reads a setting for gaming monitors, and the S90C refuses it with -6. `scaler_set_window_framerate` of `libsec-video-drm-helper.so.0` sets the rate of the output for the whole TV. `tizenforge-app` does not bind it, because the TV selects the correct rate without it.

## Two videos at the same time

The TV has a main decoder and a sub decoder, and a main scaler and a sub scaler. `EsPlayer::use_sub_decoder` asks the resource manager for a sub decoder and gives the video to the sub scaler with the property `device-scaler` of `directvideosink`.

### A video over an HDMI input

An app can show a small video over an HDMI input. The input uses the main scaler, and the app plays with `EsPlayer::use_sub_decoder`. `Window::set_overlay` keeps the window above the input, and `EsPlayer::set_display_destination` sets the area of the video. On 2026-12-22, `tests/pip` played an H.264 clip of 640 x 360 for 39 s over HDMI 3 on the S90C. The clip dropped no frame, `tv-viewer` kept the focus, and a person saw both pictures. The game mode, VRR, an input with 120 Hz and the sound were not tested.

### A small HDMI picture over a video

`TCVideoControlProxy` of `libtvs-api.so` moves the picture of the live input. `TVServiceAPI::CreateVideoControl(1, 0, &control)` gives the object for the main picture. The methods return 1 when they succeed.

- `SetSize(x, y, height, width)` sets the rectangle on the screen, in 1920 x 1080 coordinates. The height comes before the width.
- `SetXWindow(unsigned long &window)` puts the picture into another window. The number is the resource ID that `Window::resource_id` gives. `GetXWindow` gives the present window, which is the one of `tv-viewer` at the start.
- `SetXWindowSize` does both, but the S90C applied the rectangle only at the next call. Call `SetXWindow`, and then `SetSize` after 500 ms. A shorter time was not tested.

The calls need no root. On 2026-12-22, `tests/pip` called them as an app of the owner (user 5001) with HDMI 3, while it played its clip fullscreen. The HDMI picture moved into the window of the app, on the layer above the clip, and then back to `tv-viewer`. The clip dropped no frame. HDMI kept its scaler, so the clip used the second one.

The picture keeps its window and its rectangle after the caller ends. An app must give the picture back to the first window with `SetSize(0, 0, 1080, 1920)`, also after a crash.

The feature `com.samsung/featureconf/soc.num_of_simultaneous_supported_hdmi_rx` is 1 on the S90C, so the firmware declares only one active HDMI input at a time.

## The next video

The player library of the S90C does not export `player_set_gapless` and `player_set_next_uri`. Its private function `player_set_next_uri_seamless` sets `next-uri`, a property of only the HTTP source of the TV. So `Player` cannot play a next file without a gap. An app that needs this gives the packets of both videos to one `EsPlayer`. The size of the video can change there, up to `max_width` and `max_height`.

## The quality of an HLS stream

`Player::set_bandwidth_range` keeps the player to the variants in a range of bandwidths. It gives the text `|BITRATES=<low>~<high>` to the HLS engine with `player_set_adaptive_streaming_info` and the type 23. `player_set_max_adaptive_variant_limit` has no effect on the S90C: the log of the engine shows a limit of 4096 x 2160 and no bandwidth, also after a call with 320 x 180. The fixed bitrate (type 8) has no effect either. A `|BITRATES=` at the end of the URI gives a connection error.

## Audio output

`AvOutput::audio_format` gives the format that the user selected for the digital output, and `AvOutput::earc` tells if eARC is on. The app gives AC-3 and E-AC-3 packets to `EsPlayer`. The TV then decodes them or gives them to the receiver, as the setting tells. `AvOutput::set_audio_format` changes the setting.

On 2026-12-20, `checks` played 5.1 sound to the output `SoundOutput::RECEIVER` without a receiver. The CEC service writes the best codec that a receiver at HDMI ARC reports into the vconf key `memory/cec-service/receiver_cec_codec_support`, and 1 for a receiver with Atmos into `memory/cec-service/receiver_atmos_support`. The helper of the check wrote these keys instead. The kernel log gave the format that the TV sent:

| Format of the setting | Codec of the receiver | AC-3 from the app | E-AC-3 from the app |
|---|---|---|---|
| `Pcm` | AC-3 (2) | PCM | Not tested |
| `Auto` | PCM (1) | PCM | Not tested |
| `Auto` | AC-3 (2) | AC-3 | AC-3 |
| `Auto` | E-AC-3 (3) | E-AC-3 | E-AC-3 |
| `Auto` | E-AC-3 (3) with Atmos | Not tested | E-AC-3 with Atmos on |
| `PassThrough` | AC-3 (2) | The stream of the app (`PS AC3`) | The stream of the app (`PS EC3`) |

So with `Auto` the TV converts the sound to the best codec of the receiver, and the app does not select the codec. Without an answer the key is 2. `PassThrough` does not ask the receiver. `AvOutput::audio_format_available` gives `false` for it without a receiver, and `AvOutput::audio_format` then gives `Auto`, but the TV still sends the stream without a change. It keeps this only until `avocd` selects the route again. In two of about 60 streams this came 30 to 100 ms after the setting, and the TV then sent AC-3 from its own encoder.

For a receiver with Atmos, `avocd` logs `arc_atmos[1]` and sets the ALSA control `legacy ddplus out` to 0. Without Atmos it is 1. The test stream is silence without objects, so the check shows only that the TV turns Atmos on.

With eARC, `avocd` reads the codecs from the HDMI driver and can also select MAT and multichannel PCM. No vconf key replaces this answer, so only a real receiver can test it. No test had a receiver, so nobody heard the sound of one.

Without a receiver that answers on CEC, `hdmicec-service` selects the speaker of the TV again about 40 ms after an app selects `SoundOutput::RECEIVER`. The helper of the check stops this service for a short time.

The sound DSP of the S90C can crash when short AC-3 and E-AC-3 streams follow each other at the output `SoundOutput::RECEIVER`. On 2026-12-20 this came 13 times in 376 streams. The kernel log then shows `General_Exception_Handler`, `Malloc Size[114688] Error!!` or `Malloc Fail`. The kernel starts the DSP again up to 4 s later, with `DSP[0] Malloc Fail! Reboot!!` or `devAe_WatchDog[2] call lldAeReboot`. The player gives no error. If it opens its stream before the restart, it prepares in about 600 ms instead of 50 ms, and most of these streams gave `EndOfStream` 10 to 20 ms after the start. The crash is in the DSP, and a pause after the change of the sound output did not prevent it. If `EndOfStream` comes long before the time of the last packet, make a new player about 5 s later and continue at the last position. `Digital output` plays a stream again one time if its result is wrong and the kernel log shows a restart.

## HDMI inputs

The kernel reads the EDID of each HDMI input from `/usr/lib/firmware/hdmiedid/<set>/<version>/hdmiN`. The S90C uses the set `4K_1` with the version `1.4`. The stock EDID has no DTS, so a player at an HDMI input sends PCM, AC-3 or E-AC-3. `EdidOverride::install` mounts a tmpfs with changed copies of all sets over this folder and reloads the EDID. The reload lowers the hot plug signal of each port, and the picture of an HDMI input is black for about one second. The mount stays until `EdidOverride::remove`, the drop of the value or a reboot. `EdidOverride::remove_stale` removes the mount of an app that crashed.

The change follows vetro-audio-bridge. If the CTA-861 extension has no room for a format, it replaces the LPCM 2.0 descriptor, which the LPCM 5.1 descriptor also covers. If this is not sufficient, it removes HDMI VICs from the end of the HDMI vendor block. It removes only a VIC whose CTA-861 equivalent is in the video block. The driver of the TV changes only the model name and some flags of E-AC-3 and MAT, and it keeps the added formats.

`HdmiAudio::earc_active` reads the ALSA control `earc out enable`, and `HdmiAudio::input_coding` reads the `InputCoding` of the control `hdmi in codec info`. These show if the sound of an HDMI input goes to an eARC receiver and in which coding.

The static analysis of `sdp_hdmi.ko` and `sdp_alsa.ko` on 2026-12-20 shows that the stock firmware has no path to send DTS from an HDMI input to eARC as a bitstream. The eARC transmitter reads its source from the ALSA sound server, and the format list of the transmitter has no DTS entry. The driver has a loopback that reads the sound directly from the HDMI receiver, and the exported function `tztv_hdmi_stc_earc_arc_loopback_ctrl` of `sdp_hdmi.ko` turns it on. No module in the firmware imports this function, and no ioctl, sysfs file, debugfs file or ALSA control turns the loopback on. So only a kernel action can enable it. For the S/PDIF input path, the driver sets the pass-through mode for AC-3 and E-AC-3 only, and it decodes DTS. For the HBR input path, the driver handles each stream as Dolby MAT, so TrueHD and DTS-HD MA do not pass unchanged. vetro-audio-bridge loads a small kernel module that calls the loopback function for this reason.

A kernel module can enable the loopback. The TV kernel enforces no module signature: the parameter `sig_enforce` does not exist, the taint value 4097 has no unsigned-module bit, and the command line has no `module.sig_enforce`. The stock `sdp_hdmi.ko` has no `__versions` section, so there are no symbol CRCs, and a module needs only the vermagic string `11892759, release SMP preempt mod_unload ARMv7 p2v8`. User Execution Protection blocks the start of an unsigned program, but it does not block the `finit_module` system call. The root context has `CAP_SYS_MODULE`. So a root app can load an unsigned module, as vetro-audio-bridge does with a module that it builds from a donor module and loads with `finit_module`. The add-on HDMI Passthrough of [addons](https://github.com/TizenForge/addons) loads such a module. `EdidOverride` needs no module, because it only changes files that the driver reads.

The S90C cannot decode DTS or TrueHD. `Player` gives the error -26476498 for a Matroska file with one of them. The demuxer logs "Discard DTS codec, Because of license issue, Stop supporting DTS in Tizen4.0" and "TV product cannot support true hd". The decoders of the TV have no FLAC either, so `AudioCodec` has none of these formats. An app decodes these formats to PCM and gives the samples to `EsPlayer`. `checks` played PCM with 16, 24 and 32 bits, with 44.1, 48, 96 and 192 kHz, and with two, six and eight channels.

`AudioDecoder` decodes DTS, TrueHD, FLAC, ALAC and Vorbis on the CPU. The TV has a second FFmpeg, `libavcodec_common.so.55`, which still has these decoders. It is a private library, so another TV can lack it. In the firmware 1510.0 with Tizen 5.0, the library has the same name but lacks seven of the functions that `AudioDecoder` calls, and it has no DTS and no TrueHD decoder. `AudioDecoder::tv_decoders` gives the decoders that the TV really has. An app can bring its own FFmpeg with `AudioDecoder::set_app_library`, and `AudioDecoder` then uses it for each decoder that the TV does not have. The library of the TV has no decoder for Opus and AC-4. On the S90C, 4 s of 5.1 sound took about 400 ms for DTS and 500 ms for TrueHD, which is 10 % and 13 % of one core. 4 s of stereo took about 140 ms for FLAC, ALAC and Vorbis.

The library decodes DTS-HD MA, and the 7.1 sound of DTS:X and of TrueHD Atmos. It does not decode the objects of DTS:X and Atmos. On 2026-12-20 the library ran in an emulator on the PC, and its samples were equal to the samples of the current FFmpeg for DTS-HD MA 7.1, DTS:X, TrueHD Atmos, FLAC and ALAC. `AudioDecoder` mixes 6.1 and 7.1 to 5.1, because the TV has no output with more channels.

On 2026-12-20 the microphone of the TV recorded a 5.1 chord from both decoders and the same chord that the app made itself. In the recordings, at least 99.6 % of the energy was in the tones of the chord, without gaps or clipping. With six channels the speakers of the TV did not play the LFE channel: its tone was 43 dB below the sum of the tones, and 16 dB below it in a stereo mix.

PCM with more than two channels goes through `mmpcmsink` to the sound DSP. `mmpcmsink` opens the DSP with the format of the sound, during the preparation, and this sets the DSP to a PCM mode. It calls `compress_start` only with the first samples that play. Only the close of a stream that ran gives "AE STOP" in the kernel log and ends the mode. So a player that closes between both leaves the DSP in the PCM mode. The next AAC or AC-3 player, also in another app, then needs about 1 s to prepare and drops its sound, and one AAC player did not prepare for 41 s. `libesplusplayer` uses the same sink and does nothing against this. `EsPlayer` therefore plays 20 ms of silence through a new `mmpcmsink` after it closed such a stream. On 2026-12-25 on the S90C, the check "compressed audio after a short use of PCM" closed a 5.1 player in seven states, for example at its start and in a pause. Each close took 33 to 65 ms, and the next player played the full sound. To keep the format back until the start is not sufficient: a close in the first 7 ms after the start, or a pause directly after it, still leaves the mode on. A process that the system kills can also leave the mode on. Stereo PCM does not use this path.

## A USB sound card

A USB DAC such as the Topping DX3 Pro+ takes only stereo PCM and DSD, so a passthrough of Dolby or DTS to it makes no sense. The TV mixes and decodes all sound to PCM first.

The sound server sends one fixed rate to the card, 44.1 kHz for a new card, and resamples all other sounds to it. `AudioDevice::set_sample_rate` changes the rate, up to 192 kHz. The server refuses the change while the card plays, with the log "Cannot update sample spec, SINK_IS_RUNNING". `SoundOutput::USB` starts a loopback of the TV sound that keeps the card busy. So an app must set the rate before it selects the output. `AudioDevice::set_avoid_resampling` has no effect while this loopback runs, for the same reason.

## Media keys

`libcapi-system-media-key.so.0` grabs nine media keys with `ecore_wl2_window_keygrab_set`, so it needs an Ecore window. `tizenforge-window` has no Ecore window. `Window::grab_keys` sends the same request to the key router of the compositor, so the crates do not bind that library.

The window in front gets the media keys and the color keys without a grab. On 2026-12-20, `checks` got play, pause, stop, rewind, fast forward, the key 244 and the four color keys in this way. It then asked for the pause key in each mode and pressed it again behind the Home app:

| Mode | In front | Behind the Home app |
|---|---|---|
| `Topmost` | Yes | No |
| `Shared` and `Exclusive` | Yes | No. The TV refuses the grab with the error 5, because it needs the platform privilege `http://tizen.org/privilege/keygrab` |
| `OverridableExclusive` | Yes | Yes |

The key router permits `OverridableExclusive` for the media keys without a privilege, but it checks the privilege when an app ends the grab. So `unset_keygrab` has no effect there, and gives no error. The grab ends with its surface. `Window` therefore makes a surface for each key of this mode, and `Window::ungrab_keys` destroys it.

An app that plays sound in the background does not need a grab: `MediaSession` gives it the commands of the TV and of other apps. A grab takes the key from the app in front, so use it only while the sound plays.
