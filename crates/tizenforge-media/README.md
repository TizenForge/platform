# tizenforge-media

The crate `tizenforge-media` gives sound, video and the volume of a Samsung Tizen TV, as `Tizen.Multimedia`. It uses the app lifecycle and the event queue of the crate `tizenforge-app`. The crate is not a Samsung product.

These are the main types:

- `AudioPlayback` and `AudioCapture` play and record PCM.
- `AudioManager` gives the volume, the sound devices and the output rate.
- `AudioStreamPolicy` gets the audio focus. An app acquires the focus before it plays, and pauses when another app takes it.
- `Player` plays a file or an HTTP stream with the decoders of the TV.
- `EsPlayer` plays elementary streams that the app demuxes itself.
- `MediaSession` and `MediaController` give the media sessions.
- `MetadataExtractor` reads the tags and the frames of a media file.
- `SoundPool` plays short sounds from files.

The video of `Player` and `EsPlayer` shows on the video plane under the window. `set_display` takes the resource ID of a `tizenforge-window` window, and the window must be transparent in the area of the video. Slow calls, for example `Player::prepare`, must not run on the thread of the UI. An app calls `prepare_async` and waits for the event.

## Events

`Application::wait` gives the events of the players, the volume, the sound devices, the audio focus and the media sessions as `tizenforge_app::Event::Extension`. `MediaEvent::from_event` gives the `MediaEvent` in an event:

```rust,ignore
use tizenforge_app::Event;
use tizenforge_media::MediaEvent;

for event in app.wait(timeout)? {
    match MediaEvent::from_event(&event) {
        Some(MediaEvent::PlayerPrepared { player }) => log::info!("player {player:?} is ready"),
        Some(MediaEvent::PlaybackCompleted { .. }) => app.exit(),
        _ => {}
    }
}
```

## More information

[docs/tizenforge-media.md](../../docs/tizenforge-media.md) has the table of the C# names, the steps and packet formats of `EsPlayer`, the low latency and Filmmaker Mode options, and the times on the S90C. [docs/media.md](../../docs/media.md) tells how the TV plays HDR, Dolby audio and two videos.

## License

Copyright (C) 2026 TizenForge contributors.

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE`. An app that links the crate is a combined work with it, so the app must also be under GPL-3.0-only.
