//! Opus encoding, via the `audiopus` crate — a safe wrapper over the real
//! reference `libopus` C library (`audiopus_sys`, built with the `static`
//! feature: compiled from source and linked into the exe, no DLL to ship).
//!
//! Decoding now happens in the viewer's browser engine (native WebRTC), so
//! only the encoder is part of the app.

use audiopus::coder::Encoder as OpusEncoder;
use audiopus::{Application, Bitrate, Channels, SampleRate};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// 160 kbit/s stereo: transparent for music, game audio and anime/movie
/// soundtracks (Opus' own default for stereo is much lower, tuned for
/// voice calls).
pub const OPUS_BITRATE: i32 = 160_000;

/// Encodes fixed-size PCM chunks (see `audio_capture::FRAME_SAMPLES_PER_CHANNEL`)
/// into Opus packets, one packet per chunk.
pub struct AudioEncoder {
    encoder: OpusEncoder,
}

impl AudioEncoder {
    pub fn new() -> Result<Self, BoxError> {
        let mut encoder = OpusEncoder::new(SampleRate::Hz48000, Channels::Stereo, Application::Audio)?;
        encoder.set_bitrate(Bitrate::BitsPerSecond(OPUS_BITRATE))?;
        // In-band forward error correction: a lost packet can be partially
        // rebuilt from the next one instead of becoming a click/gap.
        encoder.set_inband_fec(true)?;
        encoder.set_packet_loss_perc(5)?;
        Ok(Self { encoder })
    }

    /// Encodes one chunk of interleaved i16 PCM into one Opus packet.
    pub fn encode(&self, pcm: &[i16]) -> Result<Vec<u8>, BoxError> {
        let mut output = [0u8; 4000];
        let len = self.encoder.encode(pcm, &mut output)?;
        Ok(output[..len].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_capture::{CHANNELS, FRAME_SAMPLES_PER_CHANNEL};
    use audiopus::coder::Decoder as OpusDecoder;

    /// Real encode + decode round trip — proves the statically-linked
    /// libopus works, independent of any audio hardware.
    #[test]
    fn encodes_and_decodes_a_real_tone_round_trip() {
        let samples_total = FRAME_SAMPLES_PER_CHANNEL * CHANNELS;
        let pcm: Vec<i16> = (0..samples_total).map(|i| ((i as f32 * 0.05).sin() * 10_000.0) as i16).collect();

        let encoder = AudioEncoder::new().expect("failed to create Opus encoder");
        let packet = encoder.encode(&pcm).expect("encode failed");
        assert!(!packet.is_empty());

        let mut decoder = OpusDecoder::new(SampleRate::Hz48000, Channels::Stereo).unwrap();
        let mut output = vec![0i16; samples_total * 6];
        let n = decoder.decode(Some(&packet[..]), &mut output[..], false).unwrap();
        assert_eq!(n, FRAME_SAMPLES_PER_CHANNEL);
    }
}
