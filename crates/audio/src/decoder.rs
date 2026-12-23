//! Pure-Rust streaming audio decoder backed by `symphonia` (PRD §3.1).
//!
//! Runs completely outside `tokio` and decodes packets incrementally into
//! interleaved `f32` PCM samples ready for the lock-free `PcmRingProducer`.

use std::fs::File;
use std::path::Path;

use rustune_core::error::{CoreError, CoreResult};
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::Time;

/// Stream metadata reported when opening a track with [`SymphoniaDecoder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedTrackInfo {
    pub sample_rate: u32,
    pub channels: usize,
    pub duration_ms: Option<u64>,
}

/// Incremental `symphonia` audio decoder producing interleaved `f32` PCM samples.
pub struct SymphoniaDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    info: DecodedTrackInfo,
    sample_buf: Vec<f32>,
    sample_cursor: usize,
}

impl SymphoniaDecoder {
    /// Opens an audio file from disk, probes its container, and initializes the decoder.
    pub fn open(path: &Path) -> CoreResult<Self> {
        let file = File::open(path).map_err(|e| {
            CoreError::AudioError(format!("failed to open '{}': {e}", path.display()))
        })?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| {
                CoreError::AudioError(format!("unsupported or invalid media format: {e}"))
            })?;

        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| CoreError::AudioError("no audio track found in file".to_string()))?;

        let track_id = track.id;
        let codec_params: &AudioCodecParameters = match &track.codec_params {
            Some(symphonia::core::codecs::CodecParameters::Audio(p)) => p,
            _ => {
                return Err(CoreError::AudioError(
                    "missing audio codec parameters".to_string(),
                ));
            }
        };

        let sample_rate = codec_params
            .sample_rate
            .ok_or_else(|| CoreError::AudioError("unknown sample rate".to_string()))?;
        let channels = codec_params
            .channels
            .as_ref()
            .map(|c| c.count())
            .unwrap_or(2);
        let duration_ms = match (track.duration, track.time_base, track.num_frames) {
            (Some(dur), Some(tb), _) => tb
                .calc_duration(dur)
                .map(|time| (time.as_secs_f64() * 1000.0) as u64),
            (_, _, Some(frames)) => Some(frames.saturating_mul(1000) / u64::from(sample_rate)),
            _ => None,
        };

        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(codec_params, &AudioDecoderOptions::default())
            .map_err(|e| CoreError::AudioError(format!("failed to create audio decoder: {e}")))?;

        Ok(Self {
            format,
            decoder,
            track_id,
            info: DecodedTrackInfo {
                sample_rate,
                channels,
                duration_ms,
            },
            sample_buf: Vec::new(),
            sample_cursor: 0,
        })
    }

    /// Returns static stream metadata for the opened audio track.
    pub fn info(&self) -> DecodedTrackInfo {
        self.info
    }

    /// Seeks to `position_ms` in the stream (flushing buffered samples).
    pub fn seek_ms(&mut self, position_ms: u64) -> CoreResult<()> {
        let secs = (position_ms / 1000) as i64;
        let nanos = ((position_ms % 1000) * 1_000_000) as u32;
        let time = Time::try_new(secs, nanos)
            .ok_or_else(|| CoreError::AudioError(format!("invalid seek time: {position_ms}ms")))?;
        self.format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| CoreError::AudioError(format!("seek to {position_ms}ms failed: {e}")))?;
        self.decoder.reset();
        self.sample_buf.clear();
        self.sample_cursor = 0;
        Ok(())
    }

    /// Decodes and writes up to `out.len()` interleaved `f32` PCM samples.
    ///
    /// Returns `Ok(0)` on clean end-of-stream.
    pub fn read_samples(&mut self, out: &mut [f32]) -> CoreResult<usize> {
        let mut written = 0;
        while written < out.len() {
            if self.sample_cursor < self.sample_buf.len() {
                let avail = self.sample_buf.len() - self.sample_cursor;
                let count = avail.min(out.len() - written);
                out[written..written + count].copy_from_slice(
                    &self.sample_buf[self.sample_cursor..self.sample_cursor + count],
                );
                self.sample_cursor += count;
                written += count;
                continue;
            }

            if !self.decode_next_packet()? {
                break;
            }
        }
        Ok(written)
    }

    fn decode_next_packet(&mut self) -> CoreResult<bool> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(pkt)) => pkt,
                Ok(None) => return Ok(false),
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(false);
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(err) => {
                    return Err(CoreError::AudioError(format!("demux error: {err}")));
                }
            };

            if packet.track_id != self.track_id {
                continue;
            }

            let decoded = match self.decoder.decode(&packet) {
                Ok(buf) => buf,
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(SymphoniaError::IoError(_)) => return Ok(false),
                Err(err) => {
                    return Err(CoreError::AudioError(format!("decode error: {err}")));
                }
            };

            let total_samples = decoded.frames() * decoded.spec().channels().count();
            self.sample_buf.resize(total_samples, 0.0);
            decoded.copy_to_slice_interleaved(&mut self.sample_buf);
            self.sample_cursor = 0;
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::PathBuf;

    use super::*;

    fn write_test_wav(path: &Path, sample_rate: u32, num_samples: usize) {
        let channels: u16 = 1;
        let bits_per_sample: u16 = 16;
        let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample) / 8;
        let block_align = channels * bits_per_sample / 8;
        let data_size = (num_samples * 2) as u32;
        let riff_size = 36 + data_size;

        let mut f = File::create(path).expect("create temp wav");
        f.write_all(b"RIFF").unwrap();
        f.write_all(&riff_size.to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        f.write_all(&channels.to_le_bytes()).unwrap();
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&byte_rate.to_le_bytes()).unwrap();
        f.write_all(&block_align.to_le_bytes()).unwrap();
        f.write_all(&bits_per_sample.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_size.to_le_bytes()).unwrap();
        for i in 0..num_samples {
            let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32 / sample_rate as f32);
            let sample = (phase.sin() * 16_000.0) as i16;
            f.write_all(&sample.to_le_bytes()).unwrap();
        }
    }

    #[test]
    fn open_missing_file_returns_audio_error() {
        let err = SymphoniaDecoder::open(&PathBuf::from("/nonexistent/rustune_missing.flac"));
        assert!(err.is_err());
    }

    #[test]
    fn decodes_and_seeks_pcm_wav_samples() {
        let tmp_path = std::env::temp_dir().join("rustune_test_tone.wav");
        write_test_wav(&tmp_path, 44_100, 4_410);

        let mut decoder = SymphoniaDecoder::open(&tmp_path).expect("wav should decode");
        assert_eq!(decoder.info().sample_rate, 44_100);
        assert_eq!(decoder.info().channels, 1);

        let mut buf = vec![0.0f32; 512];
        let n = decoder.read_samples(&mut buf).expect("read pcm samples");
        assert_eq!(n, 512);
        assert!(buf.iter().any(|&s| s.abs() > 0.01));

        decoder.seek_ms(50).expect("seek should succeed");
        let n2 = decoder.read_samples(&mut buf).expect("read after seek");
        assert!(n2 > 0);

        let _ = std::fs::remove_file(&tmp_path);
    }
}
