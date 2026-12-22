# tizenforge-speech

The crate `tizenforge-speech` gives text to speech and speech to text with the engines of a Samsung Tizen TV, as `Tizen.Uix.Tts` and `Tizen.Uix.Stt`. It uses the app lifecycle and the event queue of the crate `tizenforge-app`. The crate is not a Samsung product.

`TtsClient` and `SttClient` use the TTS and STT engines of the TV, which are apps of their own. `TtsClient` needs the app `org.tizen.tts-engine-neural`, and `SttClient` needs `org.tizen.stt-client` from the package `org.tizen.voice-client`. A TV without the engine gives the error `ENGINE_NOT_FOUND` at `new`. The TTS engine has its voices in its package and needs no network: on the S90C it has 34 voices, and `TtsClient::prepare` took about 600 ms. Each sentence of the test started after about 65 ms and took about 3.3 s. The STT engine sends the audio to the Bixby servers of Samsung. It also needs the privilege `recorder`.

The Ecore main loop drives the timers and file descriptors that `libtts` and `libstt` use to communicate with their engines. Each client queues its calls on the main thread. `prepare` connects in the background, and the state `Ready` comes as `SpeechEvent::Tts` or `SpeechEvent::Stt`. `TtsClient` stays in `Playing` after the last utterance until `stop`. `SttClient::cancel` returns at once, and the state `Ready` comes as an event a few milliseconds later.

## Events

`Application::wait` gives the events of the clients as `tizenforge_app::Event::Extension`. `SpeechEvent::from_event` gives the `SpeechEvent` in an event:

```rust,ignore
use tizenforge_speech::{SpeechEvent, TtsEvent};

for event in app.wait(timeout)? {
    if let Some(SpeechEvent::Tts(TtsEvent::UtteranceCompleted { .. })) = SpeechEvent::from_event(&event) {
        log::info!("spoken");
    }
}
```

| C# | Rust |
|---|---|
| `Tizen.Uix.Tts.TtsClient` with `AddText`, `Play` and `UtteranceCompleted` | `TtsClient` with `add_text`, `play` and `SpeechEvent::Tts` |
| `Tizen.Uix.Stt.SttClient` with `Start`, `Stop` and `RecognitionResult` | `SttClient` with `start`, `stop` and `SpeechEvent::Stt` |

## License

Copyright (C) 2026 TizenForge contributors.

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE`. An app that links the crate is a combined work with it, so the app must also be under GPL-3.0-only.
