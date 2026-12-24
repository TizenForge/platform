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

`EsPlayer` plays elementary streams through `libesplusplayer.so`, as `Tizen.TV.Multimedia.ESPlayer`. The app demuxes the media itself, for example an HLS or DASH stream or a file, and submits the packets of the audio and the video stream. The video shows on the video plane, as with `Player`. The steps:

1. `EsPlayer::new`, `set_display`, `set_video_stream_info` and `set_audio_stream_info`.
2. `prepare_async`. Each stream then gives `EsPlayerEvent::ReadyToPrepare`, and the app submits its packets until `EsPlayerEvent::Prepared`.
3. `start`. The app keeps each stream about 2 s ahead of `playing_time`. `Submit::Full` means that the app gives the same packet again later.
4. `submit_end_of_stream` for each stream. After both, the player gives `EsPlayerEvent::EndOfStream`.

`MetadataExtractor` reads the tags of a local file or of a file in memory, and decodes a frame of its video as RGB888 in the size of the video. It does not read URLs. `frame_at` without `accurate` gives the sync frame before the time. The extractor has no frame count and no frame index.

H.264 and HEVC packets are Annex B with start codes, and a key frame starts with the SPS and the PPS. AAC packets start with an ADTS header, and the codec data of the stream is the `AudioSpecificConfig`. The times have a precision of 1 ms. On the S90C the player was prepared 245 ms after `prepare_async`. `EsPlayer::with_listener` gives the events to a closure on a thread of the library and not to the event queue, for an app whose threads wait for the player while the main thread is busy. A stream that the app sets after `prepare_async` stays inactive until `activate`. `switch_audio_stream` changes between AAC, AC-3 and E-AC-3 during the playback, and `deactivate` stops one stream while the other continues. `libesplusplayer.so` writes GStreamer assertions to stderr for each stream. They are faults of the library, and the player still plays to the end. The player has no DRM.

`PacketPlayer` plays the same packets through the public media player, `libcapi-media-player.so.0`. It is for a TV whose `libesplusplayer.so` does not have the functions of `EsPlayer`, for example Tizen 5.0, and an app must prefer `EsPlayer` on each other TV. `PacketPlayer::is_available` checks the functions. The types, the events and the steps are the ones of `EsPlayer`. The player drops the packets that come before `ReadyToPrepare`. On 2026-12-24, `checks` played these streams to their end on the S90C with Tizen 7.0: H.264 with AAC, and HEVC with HDR10 and AC-3, E-AC-3 or PCM. The video plane showed 15 to 25 different pictures in each run. The player was prepared 200 to 360 ms after `prepare_async`, and a seek took about 450 ms. No run on Tizen 4.0 to 6.0 exists. The player has these limits on the S90C:

- It refuses each speed other than 1. The library compares the position with the duration, and a stream of packets has no duration.
- It refuses a new format after `prepare_async`. A change of the audio codec needs a new player.
- It refuses PCM with more than two channels.
- It takes no HDR colors for VP9 and AV1 packets.
- `set_secure_packets` and `submit_secure_packet` follow the layout in the libraries of Tizen 5.0 and 7.0. No test covers them.

Two calls before `prepare_async` change how the TV shows the video. `set_filmmaker_mode` lets the TV switch to Filmmaker Mode for the video if the user turned on Filmmaker Mode Auto. It gives `false` if that setting is off. `set_low_latency_mode` takes `LowLatency` options, for example `LowLatency::VIDEO | LowLatency::GAME` for cloud gaming. Each call adds to the earlier options. With `LowLatency::GAME | LowLatency::DISABLE_SYNC` the player gives `Prepared` without `ReadyToPrepare`, and the app submits the packets after `Prepared`. Both calls depend on the Home state of `tizenforge_system::AvOutput`.

`EsPlayer::set_buffer_limit` limits the data of a stream by time or by bytes, and `set_unlimited_buffer` removes the limits. `set_catch_up_speed` lets a live stream play faster until its delay is small again. The player accepts it only after `set_low_latency_mode` with `LowLatency::GAME | LowLatency::DISABLE_SYNC`. `latency`, `decoding_time` and `dropped_video_frames` measure the playback.

Slow work must not run on the thread of the UI, because the frames and the keys then stop. For a blocking call, for example `tizenforge_http::send`, the app starts a thread and gives the result back through a channel and a `Waker`, which ends `Application::wait`.

