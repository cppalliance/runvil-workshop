//! Workshop's dictation protocol. The UI asks for full hypotheses and
//! explicitly commits each recording, including its last partial block.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use runvil_speech::{Event, TakeId};
use serde::Deserialize;
use serde_json::{Value, json};

const INCLUDE: &str = "item.input_audio_transcription.hypothesis";

#[derive(Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub(super) enum Request {
    #[serde(rename = "session.update")]
    Update { event_id: String, session: Value },
    #[serde(rename = "input_audio_buffer.append")]
    Append { event_id: String, audio: String },
    #[serde(rename = "input_audio_buffer.commit")]
    Commit { event_id: String },
    #[serde(rename = "input_audio_buffer.clear")]
    Clear { event_id: String },
}

fn configuration(prompt: &str, include: &[&str]) -> Value {
    json!({
        "type": "transcription",
        "audio": { "input": {
            "format": { "type": "audio/pcm", "rate": 24000 },
            "noise_reduction": null,
            "transcription": { "model": "realtime-transcribe", "prompt": prompt },
            "turn_detection": null
        }},
        "include": include
    })
}

pub(super) fn prompt(session: &Value) -> Option<&str> {
    let prompt = session
        .pointer("/audio/input/transcription/prompt")?
        .as_str()?;
    (session == &configuration(prompt, &[INCLUDE])).then_some(prompt)
}

pub(super) fn samples(audio: &str) -> Option<Vec<i16>> {
    let bytes = STANDARD.decode(audio).ok()?;
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if pairs.is_empty() || !remainder.is_empty() {
        return None;
    }
    Some(pairs.iter().copied().map(i16::from_le_bytes).collect())
}

/// Event IDs and committed-item lineage are local to one connection.
#[derive(Default)]
pub(super) struct Frames {
    sequence: u64,
    previous: Option<TakeId>,
}

impl Frames {
    fn next(&mut self) -> String {
        self.sequence += 1;
        format!("dictation_{}", self.sequence)
    }

    pub(super) fn session(&mut self, update: Option<&str>) -> Value {
        let (kind, include) = if update.is_some() {
            ("session.updated", &[INCLUDE][..])
        } else {
            ("session.created", &[][..])
        };
        let mut session = configuration(update.unwrap_or_default(), include);
        session["id"] = json!("dictation");
        session["object"] = json!("realtime.transcription_session");
        json!({ "type": kind, "event_id": self.next(), "session": session })
    }

    pub(super) fn error(&mut self, request: Option<&str>, code: &str, message: &str) -> Value {
        json!({
            "type": "error", "event_id": self.next(),
            "error": { "type": "transcription_error", "code": code,
                       "event_id": request, "message": message }
        })
    }

    pub(super) fn cleared(&mut self) -> Value {
        json!({ "type": "input_audio_buffer.cleared", "event_id": self.next() })
    }

    pub(super) fn committed(&mut self, take: TakeId) -> [Value; 2] {
        let previous = self.previous.take();
        let previous = previous.as_ref().map(TakeId::as_str);
        let frames = [
            json!({
                "type": "input_audio_buffer.committed", "event_id": self.next(),
                "item_id": take.as_str(), "previous_item_id": previous
            }),
            json!({
                "type": "conversation.item.created", "event_id": self.next(),
                "previous_item_id": previous,
                "item": {
                    "id": take.as_str(), "type": "message", "role": "user",
                    "status": "completed", "content": [{"type": "input_audio", "transcript": null}]
                }
            }),
        ];
        self.previous = Some(take);
        frames
    }

    pub(super) fn transcription(&mut self, event: Event) -> Value {
        let id = self.next();
        match event {
            Event::Hypothesis(h) => json!({
                "type": "conversation.item.input_audio_transcription.hypothesis",
                "event_id": id, "item_id": h.take.as_str(), "content_index": 0,
                "revision": h.revision, "transcript": h.transcript,
                "finalized": h.finalized, "agreed": h.agreed, "tentative": h.tentative,
                "audio_start_ms": h.audio_start_ms, "audio_end_ms": h.audio_end_ms
            }),
            Event::Completed {
                take,
                transcript,
                seconds,
            } => json!({
                "type": "conversation.item.input_audio_transcription.completed",
                "event_id": id, "item_id": take.as_str(), "content_index": 0,
                "transcript": transcript, "usage": { "type": "duration", "seconds": seconds }
            }),
            Event::Failed { take, .. } => json!({
                "type": "conversation.item.input_audio_transcription.failed",
                "event_id": id, "item_id": take.as_str(), "content_index": 0,
                "error": { "type": "transcription_error", "code": "transcription_failed",
                           "message": "The local decoder could not finish this recording." }
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_requires_pcm_and_hypotheses() {
        let mut request = configuration("Rust, C++", &[INCLUDE]);
        assert_eq!(prompt(&request), Some("Rust, C++"));
        request["audio"]["input"]["format"]["rate"] = json!(16_000);
        assert!(prompt(&request).is_none());
        assert!(prompt(&configuration("", &[])).is_none());
    }

    #[test]
    fn pcm_is_signed_little_endian_and_whole() {
        assert_eq!(samples("AID/fw=="), Some(vec![i16::MIN, i16::MAX]));
        for input in ["", "AQ==", "not pcm"] {
            assert_eq!(samples(input), None);
        }
    }
}
