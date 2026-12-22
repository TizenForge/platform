use crate::{Check, Error, Outcome, Suite, message};
use std::time::{Duration, Instant};
use tizenforge_app::Event;
use tizenforge_speech::{RecognitionType, SpeechEvent, SttClient, SttEvent, SttState, TtsClient, TtsEvent, TtsState, VoiceType};

pub(crate) const CHECKS: &[Check] = &[("Speech", "tts", tts), ("Speech", "tts again", tts_again), ("Speech", "stt", stt)];

fn tts_ready(suite: &Suite, tts: &TtsClient) -> Result<Duration, Error> {
    let start = Instant::now();
    tts.prepare()?;
    let id = tts.id();
    let ready = |event: &Event| matches!(SpeechEvent::from_event(event), Some(SpeechEvent::Tts(TtsEvent::StateChanged { client, current: TtsState::Ready, .. })) if *client == id);
    suite.wait_for(Duration::from_secs(10), ready)?.ok_or(message("no Ready state in 10 s"))?;
    Ok(start.elapsed())
}

fn speak(suite: &Suite, tts: &TtsClient, language: &str, words: &str) -> Outcome {
    let utterance = tts.add_text(words, Some(language), VoiceType::Auto, 0)?;
    let start = Instant::now();
    tts.play()?;
    let id = tts.id();
    let mut started = None;
    let done = suite.wait_for(Duration::from_secs(15), |event| match SpeechEvent::from_event(event) {
        Some(SpeechEvent::Tts(TtsEvent::UtteranceStarted { client, utterance: u })) if *client == id && *u == utterance => {
            started = Some(start.elapsed());
            false
        }
        Some(SpeechEvent::Tts(TtsEvent::UtteranceCompleted { client, utterance: u })) => *client == id && *u == utterance,
        Some(SpeechEvent::Tts(TtsEvent::Error { client, .. })) => *client == id,
        _ => false,
    })?;
    let spoken = start.elapsed();
    tts.stop()?;
    match done.as_ref().and_then(SpeechEvent::from_event) {
        Some(SpeechEvent::Tts(TtsEvent::UtteranceCompleted { .. })) => Ok(format!(
            "{language}: utterance {utterance} started after {} ms and completed after {} ms",
            started.map_or(0, |time| time.as_millis()),
            spoken.as_millis()
        )),
        other => Err(message(format!("{language}: utterance {utterance} ended with {other:?}"))),
    }
}

fn tts(suite: &Suite) -> Outcome {
    let tts = TtsClient::new(&suite.app)?;
    let prepared = tts_ready(suite, &tts)?;
    let default = tts.default_voice()?;
    let voices = tts.supported_voices()?;
    if !voices.iter().any(|voice| voice.language == "de_DE") {
        return Err(message(format!("no de_DE voice in {voices:?}")));
    }
    let english = speak(suite, &tts, "en_GB", "TizenForge speaks with the voice of the TV.")?;
    let german = speak(suite, &tts, "de_DE", "TizenForge spricht mit der Stimme des Fernsehers.")?;
    let state = tts.state()?;
    tts.unprepare()?;
    Ok(format!(
        "ready after {} ms, default {} {:?}, {} voices, {english}, {german}, state after stop {state:?}",
        prepared.as_millis(),
        default.language,
        default.voice_type,
        voices.len()
    ))
}

// A second client after the drop of the first shows that a destroy leaves the shared main loop usable.
fn tts_again(suite: &Suite) -> Outcome {
    let tts = TtsClient::new(&suite.app)?;
    let prepared = tts_ready(suite, &tts)?;
    Ok(format!("a new client is ready after {} ms", prepared.as_millis()))
}

fn stt_state(suite: &Suite, stt: &SttClient, state: SttState, time: Duration) -> Result<Option<Duration>, Error> {
    let start = Instant::now();
    let id = stt.id();
    let reached = |event: &Event| matches!(SpeechEvent::from_event(event), Some(SpeechEvent::Stt(SttEvent::StateChanged { client, current, .. })) if *client == id && *current == state);
    Ok(suite.wait_for(time, reached)?.map(|_| start.elapsed()))
}

fn stt(suite: &Suite) -> Outcome {
    let stt = SttClient::new(&suite.app)?;
    let engines = stt.supported_engines()?;
    let engine = stt.engine()?;
    stt.prepare()?;
    let prepared = stt_state(suite, &stt, SttState::Ready, Duration::from_secs(10))?.ok_or(message("no Ready state in 10 s"))?;
    let default = stt.default_language()?;
    let languages = stt.supported_languages()?;
    let free = stt.is_recognition_type_supported(RecognitionType::Free)?;
    stt.start(None, RecognitionType::Free)?;
    let recording = stt_state(suite, &stt, SttState::Recording, Duration::from_secs(5))?.ok_or(message("no Recording state in 5 s"))?;
    suite.pause(Duration::from_secs(3))?;
    stt.stop()?;
    let processing = stt_state(suite, &stt, SttState::Processing, Duration::from_secs(5))?.ok_or(message("no Processing state in 5 s"))?;
    let id = stt.id();
    let end = suite.wait_for(
        Duration::from_secs(10),
        |event| matches!(SpeechEvent::from_event(event), Some(SpeechEvent::Stt(SttEvent::RecognitionResult { client, .. } | SttEvent::Error { client, .. })) if *client == id),
    )?;
    let after = stt.state()?;
    let cancelled = if after == SttState::Ready {
        None
    } else {
        stt.cancel()?;
        stt_state(suite, &stt, SttState::Ready, Duration::from_secs(5))?
    };
    Ok(format!(
        "engines {engines:?}, engine {engine}, ready after {} ms, default {default}, {} languages, free {free}, \
         recording after {} ms, processing after {} ms, then {end:?} and {after:?}, Ready after cancel {:?} ms",
        prepared.as_millis(),
        languages.len(),
        recording.as_millis(),
        processing.as_millis(),
        cancelled.map(|time| time.as_millis())
    ))
}
