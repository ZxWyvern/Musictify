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

/// Maximum channel count accepted by the decoder to guard against corrupt headers.
const MAX_DECODER_CHANNELS: usize = 1024;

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
        if sample_rate == 0 {
            return Err(CoreError::AudioError(
                "invalid zero sample rate in audio stream".to_string(),
            ));
        }
        let channels = codec_params
            .channels
            .as_ref()
            .map(|c| c.count())
            .unwrap_or(2);
        if channels == 0 || channels > MAX_DECODER_CHANNELS {
            return Err(CoreError::AudioError(format!(
                "unsupported channel count: {channels}"
            )));
        }
        let duration_ms = match (track.duration, track.time_base, track.num_frames) {
            (Some(dur), Some(tb), _) => tb.calc_duration(dur).and_then(|time| {
                let ms = time.as_secs_f64() * 1000.0;
                if ms.is_finite() && ms >= 0.0 {
                    Some(ms as u64)
                } else {
                    None
                }
            }),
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
        let secs = i64::try_from(position_ms / 1000)
            .map_err(|_| CoreError::AudioError(format!("seek time overflow: {position_ms}ms")))?;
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

            let decoded_channels = decoded.spec().channels().count();
            let total_samples =
                decoded
                    .frames()
                    .checked_mul(decoded_channels)
                    .ok_or_else(|| {
                        CoreError::AudioError(
                            "decoded audio packet sample count overflow".to_string(),
                        )
                    })?;
            if total_samples == 0 {
                continue;
            }
            self.sample_buf.resize(total_samples, 0.0);
            decoded.copy_to_slice_interleaved(&mut self.sample_buf);
            for sample in &mut self.sample_buf {
                if !sample.is_finite() {
                    *sample = 0.0;
                }
            }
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
    fn open_zero_byte_and_corrupt_files_return_audio_error() {
        let dir = std::env::temp_dir();
        let empty_path = dir.join("rustune_test_empty.wav");
        let corrupt_path = dir.join("rustune_test_corrupt.flac");
        let zero_rate_wav = dir.join("rustune_test_zero_rate.wav");

        File::create(&empty_path).expect("create empty file");
        std::fs::write(&corrupt_path, b"NOT_A_FLAC_FILE_AT_ALL_0000").expect("write corrupt flac");

        // Valid RIFF/WAVE header with 0 Hz sample rate and 0 data bytes.
        {
            let mut f = File::create(&zero_rate_wav).expect("create zero rate wav");
            f.write_all(b"RIFF").unwrap();
            f.write_all(&36u32.to_le_bytes()).unwrap();
            f.write_all(b"WAVE").unwrap();
            f.write_all(b"fmt ").unwrap();
            f.write_all(&16u32.to_le_bytes()).unwrap();
            f.write_all(&1u16.to_le_bytes()).unwrap();
            f.write_all(&1u16.to_le_bytes()).unwrap();
            f.write_all(&0u32.to_le_bytes()).unwrap(); // 0 Hz sample rate
            f.write_all(&0u32.to_le_bytes()).unwrap();
            f.write_all(&2u16.to_le_bytes()).unwrap();
            f.write_all(&16u16.to_le_bytes()).unwrap();
            f.write_all(b"data").unwrap();
            f.write_all(&0u32.to_le_bytes()).unwrap();
        }

        assert!(SymphoniaDecoder::open(&empty_path).is_err());
        assert!(SymphoniaDecoder::open(&corrupt_path).is_err());
        assert!(SymphoniaDecoder::open(&zero_rate_wav).is_err());

        let _ = std::fs::remove_file(&empty_path);
        let _ = std::fs::remove_file(&corrupt_path);
        let _ = std::fs::remove_file(&zero_rate_wav);
    }

    #[test]
    fn decodes_zero_duration_wav_cleanly_without_panicking() {
        let tmp_path = std::env::temp_dir().join("rustune_test_zero_dur.wav");
        write_test_wav(&tmp_path, 44_100, 0);

        let mut decoder = SymphoniaDecoder::open(&tmp_path).expect("0-frame wav should open");
        assert_eq!(decoder.info().duration_ms, Some(0));
        let mut buf = vec![0.0f32; 128];
        assert_eq!(decoder.read_samples(&mut buf).expect("eof read"), 0);
        assert!(decoder.seek_ms(u64::MAX).is_err());

        let _ = std::fs::remove_file(&tmp_path);
    }

    #[test]
    fn sanitizes_non_finite_float_wav_samples() {
        let tmp_path = std::env::temp_dir().join("rustune_test_nan_f32.wav");
        {
            let mut f = File::create(&tmp_path).expect("create float wav");
            let samples = [0.25_f32, f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
            let data_size = (samples.len() * 4) as u32;
            f.write_all(b"RIFF").unwrap();
            f.write_all(&(36 + data_size).to_le_bytes()).unwrap();
            f.write_all(b"WAVE").unwrap();
            f.write_all(b"fmt ").unwrap();
            f.write_all(&16u32.to_le_bytes()).unwrap();
            f.write_all(&3u16.to_le_bytes()).unwrap(); // IEEE float
            f.write_all(&1u16.to_le_bytes()).unwrap();
            f.write_all(&44_100u32.to_le_bytes()).unwrap();
            f.write_all(&(44_100u32 * 4).to_le_bytes()).unwrap();
            f.write_all(&4u16.to_le_bytes()).unwrap();
            f.write_all(&32u16.to_le_bytes()).unwrap();
            f.write_all(b"data").unwrap();
            f.write_all(&data_size.to_le_bytes()).unwrap();
            for s in samples {
                f.write_all(&s.to_le_bytes()).unwrap();
            }
        }

        let mut decoder = SymphoniaDecoder::open(&tmp_path).expect("float wav should open");
        let mut buf = vec![0.0_f32; 8];
        let n = decoder.read_samples(&mut buf).expect("read float samples");
        assert_eq!(n, 4);
        assert!(buf[..n].iter().all(|s| s.is_finite()));
        assert!((buf[0] - 0.25).abs() < 1.0e-6);
        assert_eq!(buf[1], 0.0);
        assert_eq!(buf[2], 0.0);
        assert_eq!(buf[3], 0.0);

        let _ = std::fs::remove_file(&tmp_path);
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
