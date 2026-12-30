# The crate tizenforge-media

This page has the details of the crate `tizenforge-media`: the C# names, the sound, the players and the metadata. The [README of the crate](../crates/tizenforge-media/README.md) gives the overview. [media.md](media.md) tells how the TV plays HDR, Dolby audio and two videos.

## C# names

| C# | Rust |
|---|---|
| `Tizen.Multimedia.AudioPlayback` and `State` | `AudioPlayback` and `state` |
| `Tizen.Multimedia.AudioCapture` | `AudioCapture` |
| `AudioManager.VolumeController.Level`, `MaxLevel` and `Changed` | `AudioManager::volume`, `max_volume` and `watch_volume` with `MediaEvent::VolumeChanged` |
| `AudioStreamPolicy.AcquireFocus`, `ReleaseFocus` and `FocusStateChanged` | `AudioStreamPolicy::acquire_focus`, `release_focus` and `MediaEvent::AudioFocusChanged` |
| `Tizen.Multimedia.Player` and `PlaybackCompleted` | `Player` and `MediaEvent::PlaybackCompleted` |
| `Tizen.Multimedia.MetadataExtractor` | `MetadataExtractor` |

## Sound and video

The crate wraps the sound manager, the audio I/O and the player of the TV, because the TV services own the volume, the focus and the hardware decoder. An app that plays sound makes an `AudioStreamPolicy` of the type `Media` and acquires the focus before it plays. Another app that takes the focus gives `MediaEvent::AudioFocusChanged` with the state `Released`, and the app then must pause. `AudioPlayback::apply_stream_policy`, `AudioCapture::apply_stream_policy` and `Player::apply_stream_policy` connect a stream to the policy, so the stream plays with the media volume of the TV.

`AudioPlayback` plays PCM samples in one of two ways. `write` blocks until the stream takes the samples, so the app calls it on its own thread. A `write` to a paused stream waits, and `pause`, `resume`, `flush` and `unprepare` wait at most for 20 ms of samples of a running `write`. The audio library before Tizen 6.0 needs this, because there a `write` that overlaps a pause blocks all calls forever. `set_stream_callback` lets the audio service ask for the samples on its own thread, as `cpal` does. The callback gets a buffer of zeros and must not block. The crate does not mix sounds: an app mixes its sounds in the callback, or with a crate.

`AudioManager::output_sample_rate` gives the rate of the audio output. It reads the default sink of the PulseAudio server, because the rate functions of the sound manager give only the rate of USB devices. An app that plays PCM at this rate avoids a resampler in the server.

`SoundPool` plays short sounds from files through `capi-media-sound-pool`. The C# API has no class for it.

`video_decoder_codecs` lists the codecs of the video decoders of the TV with their largest size and frame rate. It reads the private library `libtv-resource-information`, which has no header; `xtask/headers/tv_resource_information.h` declares its functions.

`Player` plays a file or an HTTP stream with the decoders of the TV. The video shows on the video plane under the UI plane. `Player::set_display` takes the resource ID of a `tizenforge-window` window and the area of the video, and the window must be transparent in that area. `prepare` blocks for about 0.5 s, so an app with a UI calls `prepare_async` and starts the player at `MediaEvent::PlayerPrepared`. On the S90C `prepare_async` returned after 6 to 21 ms, and the event came after 250 to 390 ms. The player gave `MediaEvent::PlaybackCompleted` 6.45 s after the start. A screenshot of tizenforge has only the UI plane, but a person saw the video under a Slint panel.

`EsPlayer` plays elementary streams. The app demuxes the media itself, for example an HLS or DASH stream or a file, and submits the packets of the audio and the video stream. The video shows on the video plane, as with `Player`. The steps:

1. `EsPlayer::new`, `set_display`, `set_video_stream_info` and `set_audio_stream_info`.
2. `prepare_async`. Each stream then gives `EsPlayerEvent::ReadyToPrepare`, and the app submits its packets until `EsPlayerEvent::Prepared`.
3. `start`. The app keeps each stream about 2 s ahead of `playing_time`. `Submit::Full` means that the app gives the same packet again later.
4. `submit_end_of_stream` for each stream. After both, the player gives `EsPlayerEvent::EndOfStream`.

`MetadataExtractor` reads the tags of a local file or of a file in memory, and decodes a frame of its video as RGB888 in the size of the video. It does not read URLs. `frame_at` without `accurate` gives the sync frame before the time. The extractor has no frame count and no frame index.

H.264 and HEVC packets are Annex B with start codes, and a key frame starts with the SPS and the PPS. AAC packets start with an ADTS header. `EsPlayer::with_listener` gives the events to a closure on a thread of the player and not to the event queue, for an app whose threads wait for the player while the main thread is busy. A stream that the app sets after `prepare_async` stays inactive until `activate`. `switch_audio_stream` changes the audio codec during the playback. It drops the audio packets of the player, so the app gives the new audio from the playing time. `deactivate` stops one stream while the other continues. `EsPlayerEvent::Interrupted` tells that another player took a decoder, and the app must then call `stop` and `prepare_async`, or make a new player.

`EsPlayer` makes a GStreamer pipeline in the process of the app. `libesplusplayer.so`, the library of `Tizen.TV.Multimedia.ESPlayer`, makes the same pipeline, but its functions and structures change between the Tizen versions, and Tizen 5.0 lacks many of them. The public media player runs in another process and refuses HDR colors, other speeds and multichannel PCM. The elements stay the same from Tizen 3.0 to 10.0, apart from the compressed sound of Tizen 3.0:

| Stream | Elements |
|---|---|
| Video | `appsrc`, or `tzappsrc` for protected packets, the decoder, `directvideosink` |
| Compressed sound | `appsrc`, or `tzappsrc` for protected packets, the decoder, `mmaudiosink` |
| PCM with one or two channels | `appsrc`, `audioconvert`, `audioresample`, `scaletempo`, `volume`, `pulsesink` |
| PCM with more channels | `appsrc`, `audioconvert`, `audioresample`, `scaletempo`, `volume`, `mmpcmsink` |

- Each video decoder has its own element, for example `omx_uhd_videodec`. The resource manager of the TV, `libtv-resource-manager.so.1`, gives a free decoder to the player and takes it back when another app needs it. The TV has only one hardware decoder for sound, so a new player with compressed sound always takes it from the player before it, also from an app in the background. The manager ends an app that does not give a decoder back in 4 seconds, so the player gives it back on the thread of the manager.
- A player with sound registers at `avocd`, the output service of the TV, with `libavoc-mls.so`, which is a link to `libavoc.so` since Tizen 4.0. Without this, the driver of the S90C does not open PCM with more than two channels until another player registered after the start of the TV. A test of such sound must thus run after a restart.
- On Tizen 3.0 compressed sound uses `omx_mmaudiodec` and `mmaudiosink2`, as `libesmanager.so` of Samsung does with the source 10 of `avocd`. With `omx_audiodec` and `mmaudiosink`, a TV gave no sound, and its kernel logged `sdp_compr_renderer_write: OUT Port is not connected`.
- `mmaudiosink` plays only the output of the hardware decoder. For other PCM, the sound driver refuses each write with `EPERM`, and the element gives no error. The later compressed streams of the same app were then silent too.
- `mmpcmsink` exists since Tizen 7.0. On an earlier TV the player mixes PCM to stereo. The player sets its property `fast-rendering` to 80 ms, as `libtrackrenderer` does. Without this reserve in the driver, 5.1 sound had gaps of 50 to 110 ms or did not start.
- `pulsesink` and `mmpcmsink` play each speed as the normal speed, so `scaletempo` changes it. `mmaudiosink` has its own speed since Tizen 4.0. On Tizen 3.0 `set_playback_rate` gives `NotSupported` for a compressed sound.
- `set_volume` takes an amplitude in percent, as Android does. The sound driver of the S90C has another scale: 90 is the full amplitude, and 50 is 16 %. `device_volume` converts the value for `mmaudiosink`. For PCM, the element `volume` changes the samples.
- Opus goes through `opusdec`, which exists since Tizen 6.0, and then as PCM. `EsPlayer::has_opus` tells if the TV has it. An app must decode Opus itself on an earlier TV.
- The decoder of a protected stream takes only handles of the TrustZone. The start of such a stream often is clear, so the player copies a clear packet into the TrustZone with `libdummydrm.so.0`. This takes 1 to 2 ms for 100 KB and needs no key. The copy happens between the queue and the decoder, because the TrustZone has only about 25 MB for such packets. When they are full, the programs in the TrustZone fail until the TV restarts.
- The source of Tizen 3.0 (GStreamer 1.6) does not count the time of its packets, so the player compares the end of the last packet with the playing time.
- PCM and Opus have no secure decoder, so `submit_secure_packet` gives `NotSupported` for them.

All programs of the TV share the list of the GStreamer plugins in `GST_REGISTRY_1_0`. An app cannot load 13 of the plugins, for example `libgsthls.so`. An app that updates the list saves them as blocked, and the media player of the TV then cannot play HLS until the list is correct again. `EsPlayer` therefore starts GStreamer with `--gst-disable-registry-update`. Before you run `gst-launch-1.0`, `gst-inspect-1.0` or `gst_init` as an app, set `GST_REGISTRY_1_0` to a file of your own. To repair the list, delete the file as root and restart the TV. The S90C then copies the list of the factory from `/usr/share/.gstreamer-1.0` before the first app starts.

`tests/firmware/run` makes each element with the libraries of TVs with Tizen 3.0, 4.0, 5.0, 5.5, 6.0, 6.5, 7.0, 8.0, 9.0 and 10.0. It checks only the names of the decoders, because their plugin needs the hardware. The player ran only on the S90C with Tizen 7.0.

On 2026-12-25, `checks` played H.264 with AAC, VP9 with HDR10 and HDR10+, AC-3, E-AC-3 and PCM on the S90C with `libesplusplayer.so` and with this player. Both played each stream to its end and dropped no frame. The start took 278 ms with the library and 249 to 325 ms with this player. Without preroll it took 112 ms and 18 ms.

A player that gives no sound still has a correct playing time. So the sound checks of `checks` record the capture device `hw:0,5` of the TV, which has the sound after the DSP and before the volume, and they fail if the tone is missing. An app of the owner can open this device. A TV without `arecord` or this device gives "sound not recorded" and no error. On 2026-12-25, the loopback of the USB output, PulseAudio source `alsa_input.hw_3_2`, gave the same result.

Two calls before `prepare_async` change how the TV shows the video. `set_filmmaker_mode` lets the TV switch to Filmmaker Mode for the video if the user turned on Filmmaker Mode Auto. It has no effect before Tizen 5.5. `set_low_latency_mode` takes `LowLatency` options, for example `LowLatency::VIDEO | LowLatency::GAME` for cloud gaming. Each call adds to the earlier options. Both calls depend on the Home state of `tizenforge_system::AvOutput`.

`EsPlayer::set_buffer_limit` limits the data of a stream by time or by bytes. `shown_video_frames` and `dropped_video_frames` count the frames since the last seek. The shown frames have a number since Tizen 5.5, and the dropped frames since Tizen 4.0.

Slow work must not run on the thread of the UI, because the frames and the keys then stop. For a blocking call, for example `tizenforge_http::send`, the app starts a thread and gives the result back through a channel and a `Waker`, which ends `Application::wait`.

